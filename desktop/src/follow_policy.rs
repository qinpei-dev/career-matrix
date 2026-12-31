// Local follow-up candidate policy. No WebView commands, external actions,
// contact text, or account writes. Caller supplies normalized trusted local
// evidence obtained from an independently verified platform conversation.
// Legacy greeted=true and user-reported receipts are deliberately ineligible.
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

const DAY: u64 = 24 * 60 * 60;
const FRESH: u64 = 10 * 60;
type R<T> = Result<T, Box<dyn std::error::Error>>;
const BINDING: &[&str] = &[
    "site",
    "account_id",
    "company_id",
    "recruiter_id",
    "conversation_id",
    "job_id",
];

fn opaque(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 160
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_~.:".contains(&b))
    })
}
fn digest(domain: &str, value: Value) -> String {
    let mut h = Sha256::new();
    h.update(b"CareerMatrix/follow-policy/v1\0");
    h.update(domain.as_bytes());
    h.update(b"\0");
    h.update(value.to_string().as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
// Must match the private greet_approval::digest protocol exactly. Distinct
// scopes bind every platform ID; no raw identity leaves the query.
fn greeting_digest(scope: &str, text: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"CareerMatrix greeting approval v1");
    h.update((scope.len() as u64).to_le_bytes());
    h.update(scope.as_bytes());
    h.update((text.len() as u64).to_le_bytes());
    h.update(text.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
fn ledger_verified(db: &Connection, record: &Value) -> R<bool> {
    let b = &record["binding"];
    let r = &record["receipt"];
    let fields = [
        ("account", "account_id"),
        ("company", "company_id"),
        ("job", "job_id"),
        ("recipient", "recruiter_id"),
        ("thread", "conversation_id"),
    ];
    let hashes = fields
        .iter()
        .map(|(scope, key)| opaque(&b[*key]).map(|s| greeting_digest(scope, s)))
        .collect::<Option<Vec<_>>>();
    let Some(h) = hashes else { return Ok(false) };
    let Some(receipt) = opaque(&r["id"]) else {
        return Ok(false);
    };
    let Some(sent_at) = r["sent_at"].as_u64().and_then(|v| i64::try_from(v).ok()) else {
        return Ok(false);
    };
    let count:i64=db.query_row("SELECT count(*) FROM cm_greet_approvals WHERE platform=?1 AND account_digest=?2 AND company_digest=?3 AND job_digest=?4 AND recipient_digest=?5 AND receipt_thread_digest=?6 AND receipt_digest=?7 AND receipt_sent_at=?8 AND state='confirmed'",params![b["site"].as_str(),h[0],h[1],h[2],h[3],h[4],greeting_digest("receipt",receipt),sent_at],|row|row.get(0))?;
    Ok(count == 1)
}
fn recipient(v: &Value) -> Option<String> {
    if !matches!(v["site"].as_str(), Some("boss" | "sxs")) {
        return None;
    }
    // Stable recruiter ID is scoped by platform and account. Company remains
    // mandatory in exact_binding, but cannot reset the one-follow limit.
    Some(digest(
        "recipient",
        json!([
            v["site"].as_str()?,
            opaque(&v["account_id"])?,
            opaque(&v["recruiter_id"])?
        ]),
    ))
}
fn exact_binding(a: &Value, b: &Value) -> bool {
    BINDING
        .iter()
        .all(|k| opaque(&a[*k]).is_some_and(|s| b[*k].as_str() == Some(s)))
        && recipient(a).is_some()
}
fn reason(record: &Value, now: u64) -> &'static str {
    let r = &record["receipt"];
    let o = &record["observation"];
    let b = &record["binding"];
    if r["platform_verified"] != true
        || r["source"] != "platform_observed"
        || r["state"] != "sent"
        || r["kind"] != "first_contact"
        || opaque(&r["id"]).is_none()
    {
        return "unverified_platform_receipt";
    }
    if o["identity_verified"] != true
        || !exact_binding(b, &r["binding"])
        || !exact_binding(b, &o["binding"])
    {
        return "recipient_unverified";
    }
    let Some(sent) = r["sent_at"].as_u64().filter(|t| *t > 0) else {
        return "receipt_time_unknown";
    };
    let Some(age) = now.checked_sub(sent) else {
        return "clock_invalid";
    };
    if age < DAY {
        return "under_24h";
    }
    let Some(observed) = o["observed_at"].as_u64().filter(|t| *t >= sent) else {
        return "observation_missing";
    };
    if !now.checked_sub(observed).is_some_and(|a| a <= FRESH)
        || !observed.checked_sub(sent).is_some_and(|a| a >= DAY)
    {
        return "observation_stale";
    }
    if o["account_status"] != "authenticated" || o["platform_blocked"] != false {
        return "account_blocked_or_unknown";
    }
    if o["closed"] != false || o["rejected"] != false || o["read_rejected"] != false {
        return "rejected_closed_or_unknown";
    }
    if o["history_complete"] != true
        || o["last_outgoing_receipt_id"] != r["id"]
        || o["incoming_count_since_receipt"].as_u64() != Some(0)
        || o["reply_state"] != "no_reply"
    {
        return "reply_or_history_uncertain";
    }
    if o["followed"] != false {
        return "already_followed_or_unknown";
    }
    "eligible"
}
/// Pure preview; no persisted candidate is created and no action performed.
/// Output intentionally omits recipient names/IDs, receipt ID, raw chat.
pub fn evaluate(record: &Value, now: u64) -> Value {
    let r = reason(record, now);
    json!({"eligible":r=="eligible","reason":r,"requires_confirmation":true,"sent":false,"preview_only":true})
}

/// Create at most one local candidate per site+account+recruiter and one
/// per receipt ID per account. The transaction can be called by the owner
/// only when preparing local candidates; it never sends any message.
/// Repeated calls report already_prepared instead of returning a new candidate.
/// All rows from an ambiguous duplicated recipient or receipt are rejected.
pub fn prepare_once(db: &mut Connection, records: &[Value], now: u64, limit: usize) -> R<Value> {
    if !(1..=20).contains(&limit) {
        return Err("follow candidate limit must be 1..20".into());
    }
    if records.len() > 5000 {
        return Err("too many follow records; narrow batch".into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let has_ledger:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cm_greet_approvals')",[],|row|row.get(0))?;
    if !has_ledger {
        return Ok(
            json!({"counts":{"greeting_ledger_missing":records.len()},"candidates":[],"prepared":0,"sent":0,"online_updated":false}),
        );
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS follow_policy_candidates(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        recipient_key TEXT NOT NULL UNIQUE, receipt_key TEXT NOT NULL UNIQUE,
        site TEXT NOT NULL,created INTEGER NOT NULL,state TEXT NOT NULL CHECK(state='candidate')
    );",
    )?;
    let mut recipients: HashMap<String, usize> = HashMap::new();
    let mut receipts: HashMap<String, usize> = HashMap::new();
    let receipt_key = |v: &Value| -> Option<String> {
        Some(digest(
            "receipt",
            json!([
                v["binding"]["site"].as_str()?,
                opaque(&v["binding"]["account_id"])?,
                opaque(&v["receipt"]["id"])?
            ]),
        ))
    };
    for r in records {
        if let Some(k) = recipient(&r["binding"]) {
            *recipients.entry(k).or_insert(0) += 1
        }
        if let Some(k) = receipt_key(r) {
            *receipts.entry(k).or_insert(0) += 1
        }
    }
    let mut counts = BTreeMap::new();
    let mut items = Vec::new();
    let mut sorted: Vec<_> = records.iter().collect();
    sorted.sort_by_key(|r| r["receipt"]["sent_at"].as_u64().unwrap_or(u64::MAX));

    // Refuse a stale prototype ledger rather than ignore its dedup records.
    // No migrations or deletion of existing user data in this policy module.
    let incompatible:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM follow_policy_candidates WHERE length(recipient_key)!=64 OR length(receipt_key)!=64 OR recipient_key GLOB '*[^0-9a-f]*' OR receipt_key GLOB '*[^0-9a-f]*')",[],|r|r.get(0))?;
    if incompatible {
        return Err("legacy follow ledger requires explicit review; no candidates prepared".into());
    }
    for r in sorted {
        let mut status = reason(r, now);
        if status == "eligible" {
            let key = recipient(&r["binding"]).expect("eligibility has binding");
            let rk = receipt_key(r).expect("eligibility has receipt");
            if !ledger_verified(&tx, r)? {
                status = "unverified_greeting_ledger";
            } else if recipients.get(&key) != Some(&1) || receipts.get(&rk) != Some(&1) {
                status = "ambiguous_duplicate"
            } else if items.len() >= limit {
                status = "batch_limit"
            } else {
                let n=tx.execute("INSERT INTO follow_policy_candidates(recipient_key,receipt_key,site,created,state) VALUES(?1,?2,?3,?4,'candidate') ON CONFLICT DO NOTHING",params![key,rk,r["binding"]["site"].as_str().unwrap(),now])?;
                if n == 1 {
                    items.push(json!({"candidate_id":tx.last_insert_rowid(),"site":r["binding"]["site"],"requires_confirmation":true,"sent":false}));
                    status = "prepared";
                } else {
                    status = "already_prepared";
                }
            }
        }
        *counts.entry(status).or_insert(0usize) += 1;
    }
    tx.commit()?;
    Ok(
        json!({"counts":counts,"candidates":items,"prepared":items.len(),"sent":0,"online_updated":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Value {
        let b = json!({"site":"boss","account_id":"account1","company_id":"company1","recruiter_id":"recruiter1","conversation_id":"conversation1","job_id":"job1"});
        json!({"binding":b,"receipt":{"platform_verified":true,"source":"platform_observed","state":"sent","kind":"first_contact","id":"receipt1","sent_at":1000,"binding":b},"observation":{"identity_verified":true,"binding":b,"observed_at":87400,"account_status":"authenticated","platform_blocked":false,"closed":false,"rejected":false,"read_rejected":false,"history_complete":true,"last_outgoing_receipt_id":"receipt1","incoming_count_since_receipt":0,"reply_state":"no_reply","followed":false}})
    }
    fn fixture_ledger(db: &Connection) {
        db.execute_batch("CREATE TABLE cm_greet_approvals(platform TEXT,account_digest TEXT,company_digest TEXT,job_digest TEXT,recipient_digest TEXT,receipt_thread_digest TEXT,receipt_digest TEXT,receipt_sent_at INTEGER,state TEXT)").unwrap();
    }
    fn fixture_confirm(db: &Connection, r: &Value) {
        let b = &r["binding"];
        let get = |scope, key: &str| greeting_digest(scope, b[key].as_str().unwrap());
        db.execute(
            "INSERT INTO cm_greet_approvals VALUES(?,?,?,?,?,?,?,?,'confirmed')",
            params![
                b["site"].as_str().unwrap(),
                get("account", "account_id"),
                get("company", "company_id"),
                get("job", "job_id"),
                get("recipient", "recruiter_id"),
                get("thread", "conversation_id"),
                greeting_digest("receipt", r["receipt"]["id"].as_str().unwrap()),
                r["receipt"]["sent_at"].as_u64().unwrap()
            ],
        )
        .unwrap();
    }
    #[test]
    fn strict_age_and_receipt() {
        let x = sample();
        assert_eq!(evaluate(&x, 87400)["eligible"], true);
        assert_eq!(evaluate(&x, 87399)["reason"], "under_24h");
        assert_eq!(evaluate(&x, 88001)["reason"], "observation_stale");
        let mut y = x.clone();
        y["receipt"]["source"] = json!("user_reported");
        assert_eq!(evaluate(&y, 87400)["eligible"], false);
        assert_eq!(
            evaluate(&json!({"greeted":true,"at":1000}), 87400)["reason"],
            "unverified_platform_receipt"
        );
        let mut y = x.clone();
        y["observation"]["binding"]["job_id"] = json!("other");
        assert_eq!(evaluate(&y, 87400)["reason"], "recipient_unverified");
    }
    #[test]
    fn blocks_any_unknown_or_negative_signal() {
        for (key, v) in [
            ("rejected", json!(true)),
            ("read_rejected", Value::Null),
            ("platform_blocked", json!(true)),
            ("followed", Value::Null),
            ("closed", json!(true)),
            ("history_complete", json!(false)),
            ("incoming_count_since_receipt", json!(1)),
            ("last_outgoing_receipt_id", json!("other")),
            ("reply_state", json!("unknown")),
        ] {
            let mut x = sample();
            x["observation"][key] = v;
            assert_eq!(evaluate(&x, 87400)["eligible"], false, "{key}");
        }
    }
    #[test]
    fn persisted_at_most_once_and_ambiguous_input_refused() {
        let mut db = Connection::open_in_memory().unwrap();
        let x = sample();
        fixture_ledger(&db);
        fixture_confirm(&db, &x);
        let dup = prepare_once(&mut db, &[x.clone(), x.clone()], 87400, 5).unwrap();
        assert_eq!(dup["counts"]["ambiguous_duplicate"], 2);
        let first = prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap();
        assert_eq!(first["prepared"], 1);
        assert_eq!(first["sent"], 0);
        let again = prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap();
        assert_eq!(again["counts"]["already_prepared"], 1);
        // A later job/receipt cannot create a second candidate for the same recruiter.
        let mut y = x.clone();
        y["binding"]["job_id"] = json!("job2");
        y["receipt"]["binding"]["job_id"] = json!("job2");
        y["observation"]["binding"]["job_id"] = json!("job2");
        y["receipt"]["id"] = json!("receipt2");
        y["observation"]["last_outgoing_receipt_id"] = json!("receipt2");
        fixture_confirm(&db, &y);
        assert_eq!(
            prepare_once(&mut db, &[y], 87400, 5).unwrap()["counts"]["already_prepared"],
            1
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM follow_policy_candidates", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            1
        );
    }
    #[test]
    fn cross_company_same_recruiter_blocked_and_ledger_opaque() {
        let mut db = Connection::open_in_memory().unwrap();
        let x = sample();
        fixture_ledger(&db);
        fixture_confirm(&db, &x);
        assert_eq!(
            prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap()["prepared"],
            1
        );
        let mut y = x.clone();
        for path in ["binding"] {
            y[path]["company_id"] = json!("company2")
        }
        y["receipt"]["binding"]["company_id"] = json!("company2");
        y["observation"]["binding"]["company_id"] = json!("company2");
        y["receipt"]["id"] = json!("differentReceipt");
        y["observation"]["last_outgoing_receipt_id"] = json!("differentReceipt");
        fixture_confirm(&db, &y);
        assert_eq!(evaluate(&y, 87400)["eligible"], true);
        assert_eq!(
            prepare_once(&mut db, &[y], 87400, 5).unwrap()["counts"]["already_prepared"],
            1
        );
        let (r, k): (String, String) = db
            .query_row(
                "SELECT recipient_key,receipt_key FROM follow_policy_candidates",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(r.len(), 64);
        assert_eq!(k.len(), 64);
        assert_ne!(r, k);
        for secret in ["account1", "company1", "recruiter1", "receipt1"] {
            assert!(!r.contains(secret));
            assert!(!k.contains(secret));
        }
        // Different purposes hash differently even with equal input.
        assert_ne!(
            digest("recipient", json!(["x"])),
            digest("receipt", json!(["x"]))
        );
        db.execute(
            "UPDATE follow_policy_candidates SET recipient_key='legacy plaintext'",
            [],
        )
        .unwrap();
        assert!(prepare_once(&mut db, &[x], 87400, 5).is_err());
    }
    #[test]
    fn forged_receipt_refused_missing_empty_mismatched_ledger() {
        let mut db = Connection::open_in_memory().unwrap();
        let x = sample();
        assert_eq!(
            prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap()["prepared"],
            0
        );
        fixture_ledger(&db);
        assert_eq!(
            prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap()["counts"]
                ["unverified_greeting_ledger"],
            1
        );
        fixture_confirm(&db, &x);
        for field in [
            "account_id",
            "company_id",
            "job_id",
            "recruiter_id",
            "conversation_id",
        ] {
            let mut y = x.clone();
            y["binding"][field] = json!("different");
            y["receipt"]["binding"][field] = json!("different");
            y["observation"]["binding"][field] = json!("different");
            assert_eq!(
                prepare_once(&mut db, &[y], 87400, 5).unwrap()["prepared"],
                0
            );
        }
        let mut y = x.clone();
        y["receipt"]["sent_at"] = json!(999);
        assert_eq!(
            prepare_once(&mut db, &[y], 87400, 5).unwrap()["prepared"],
            0
        );
        db.execute("UPDATE cm_greet_approvals SET state='uncertain'", [])
            .unwrap();
        assert_eq!(
            prepare_once(&mut db, &[x.clone()], 87400, 5).unwrap()["prepared"],
            0
        );
        db.execute("UPDATE cm_greet_approvals SET state='confirmed'", [])
            .unwrap();
        assert_eq!(
            prepare_once(&mut db, &[x], 87400, 5).unwrap()["prepared"],
            1
        );
    }
}
