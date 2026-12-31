use careermatrix_bridge::store;
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};

type R<T> = Result<T, Box<dyn std::error::Error>>;

fn init(db: &Connection) -> R<()> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS cm_resume_versions(id TEXT PRIMARY KEY, meta TEXT NOT NULL, created INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS cm_resume_profile_facts(kind TEXT NOT NULL,id TEXT NOT NULL,name TEXT NOT NULL,evidence TEXT NOT NULL,created INTEGER NOT NULL,PRIMARY KEY(kind,id));
    CREATE TABLE IF NOT EXISTS cm_resume_preview_ledger(id INTEGER PRIMARY KEY AUTOINCREMENT, feed_id INTEGER NOT NULL, version_id TEXT NOT NULL,
    identity TEXT NOT NULL CHECK(json_valid(identity)), hash TEXT NOT NULL, created INTEGER NOT NULL, state TEXT NOT NULL CHECK(state IN ('preview','reviewed','expired','cancelled')), closed_at INTEGER);
    CREATE UNIQUE INDEX IF NOT EXISTS cm_resume_ledger_job ON cm_resume_preview_ledger(feed_id) WHERE state IN ('preview','reviewed');
    CREATE UNIQUE INDEX IF NOT EXISTS cm_resume_ledger_url ON cm_resume_preview_ledger(json_extract(identity,'$[0]')) WHERE state IN ('preview','reviewed');
    CREATE UNIQUE INDEX IF NOT EXISTS cm_resume_ledger_recipient ON cm_resume_preview_ledger(json_extract(identity,'$[1]'),json_extract(identity,'$[3]')) WHERE state IN ('preview','reviewed');
    CREATE TABLE IF NOT EXISTS cm_resume_schema(key TEXT PRIMARY KEY);")?;
    let migrated: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM cm_resume_schema WHERE key='preview-ledger-v2')",
        [],
        |r| r.get(0),
    )?;
    if !migrated {
        let old:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cm_resume_previews')",[],|r|r.get(0))?;
        if old {
            // Preserve every historical ID and confirmation status. Never silently skip conflicts.
            // Legacy table stays untouched for recovery; migration happens once, atomically.
            tx.execute("INSERT INTO cm_resume_preview_ledger(id,feed_id,version_id,identity,hash,created,state) SELECT id,feed_id,version_id,identity,hash,created,state FROM cm_resume_previews",[])?;
        }
        tx.execute(
            "INSERT INTO cm_resume_schema VALUES('preview-ledger-v2')",
            [],
        )?;
    }
    tx.commit()?;
    Ok(())
}
fn val<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("").trim()
}
fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || b"_-.".contains(&x))
}
fn digest(path: &Path) -> R<(String, u64, u64)> {
    let path = super::resume_online::local_regular_file(path)?;
    let mut f = fs::File::open(path)?;
    let meta = f.metadata()?;
    let len = meta.len();
    if !meta.is_file() || len == 0 || len > 20 * 1024 * 1024 {
        return Err("attachment must be a regular file <=20 MiB".into());
    }
    let mut buf = [0u8; 8192];
    let mut hash = Sha256::new();
    let mut size = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > len {
            return Err("attachment changed during read".into());
        }
        hash.update(&buf[..n]);
    }
    let modified = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    if size != len || f.metadata()?.modified()? != meta.modified()? {
        return Err("attachment changed during read".into());
    }
    Ok((
        hash.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        len,
        modified,
    ))
}
const PROFILE_KINDS: [(&str, &str); 3] = [
    ("projects", "project_ids"),
    ("skills", "skill_ids"),
    ("education", "education_ids"),
];

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn evidence_strings(v: &Value) -> R<Vec<String>> {
    let a = v.as_array().ok_or("evidence must be an array")?;
    if a.is_empty() || a.len() > 50 {
        return Err("evidence requires 1..50 entries".into());
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in a {
        let fact = clean(item.as_str().ok_or("evidence must be text")?);
        if fact.is_empty() || fact.chars().count() > 1000 {
            return Err("evidence fact empty or too long".into());
        }
        if seen.insert(fact.clone()) {
            out.push(fact);
        }
    }
    Ok(out)
}
fn profile_summary(db: &Connection) -> R<Value> {
    let mut counts = json!({});
    for (k, _) in PROFILE_KINDS {
        let n: i64 = db.query_row(
            "SELECT COUNT(*) FROM cm_resume_profile_facts WHERE kind=?",
            params![k],
            |r| r.get(0),
        )?;
        counts[k] = json!(n);
    }
    Ok(json!({"counts":counts,"source":"user_declared","sent":false}))
}
fn profile_import(db: &Connection, input: &Value) -> R<Value> {
    if input["confirmed_facts"] != true
        || input.as_object().is_none_or(|o| {
            o.keys()
                .any(|k| k != "confirmed_facts" && !PROFILE_KINDS.iter().any(|(kind, _)| kind == k))
        })
    {
        return Err("explicit confirmed_facts:true and known categories required".into());
    }
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (kind, _) in PROFILE_KINDS {
        if input[kind].is_null() {
            continue;
        }
        let rows = input[kind]
            .as_array()
            .ok_or("profile category must be array")?;
        if rows.len() > 100 {
            return Err("too many profile facts".into());
        }
        for v in rows {
            let id = val(v, "id").to_ascii_lowercase();
            let name = clean(val(v, "name"));
            if !identifier(&id)
                || name.is_empty()
                || name.chars().count() > 180
                || !seen.insert((kind, id.clone()))
            {
                return Err("invalid or duplicate profile fact identifier".into());
            }
            let evidence = evidence_strings(&v["evidence"])?;
            entries.push((kind, id, name, json!(evidence).to_string()));
        }
    }
    if entries.is_empty() {
        return Err("no profile facts".into());
    }
    let tx = db.unchecked_transaction()?;
    let mut added = 0;
    let mut unchanged = 0;
    for (kind, id, name, evidence) in entries {
        let prev = tx.query_row(
            "SELECT name,evidence FROM cm_resume_profile_facts WHERE kind=? AND id=?",
            params![kind, id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        );
        match prev {
            Ok((n, e)) if n == name && e == evidence => unchanged += 1,
            Ok(_) => {
                return Err(
                    "existing profile fact differs; use a new id, old versions preserved".into(),
                )
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                tx.execute(
                    "INSERT INTO cm_resume_profile_facts VALUES(?,?,?,?,?)",
                    params![kind, id, name, evidence, store::now()],
                )?;
                added += 1;
            }
            Err(e) => return Err(e.into()),
        }
    }
    tx.commit()?;
    let mut result = profile_summary(db)?;
    result["added"] = json!(added);
    result["unchanged"] = json!(unchanged);
    Ok(result)
}
fn version_evidence(db: &Connection, meta: &Value) -> R<Vec<String>> {
    let mut out = if meta["evidence"].is_null() {
        vec![]
    } else {
        evidence_strings(&meta["evidence"])?
    };
    for (kind, key) in PROFILE_KINDS {
        if meta[key].is_null() {
            continue;
        }
        let ids = meta[key].as_array().ok_or("fact IDs must be array")?;
        if ids.len() > 50 {
            return Err("too many referenced facts".into());
        }
        let mut seen = std::collections::HashSet::new();
        for v in ids {
            let id = v
                .as_str()
                .ok_or("invalid fact id")?
                .trim()
                .to_ascii_lowercase();
            if !identifier(&id) || !seen.insert(id.clone()) {
                return Err("invalid or duplicate referenced fact id".into());
            }
            let raw: String = db
                .query_row(
                    "SELECT evidence FROM cm_resume_profile_facts WHERE kind=? AND id=?",
                    params![kind, id],
                    |r| r.get(0),
                )
                .map_err(|_| "referenced fact missing; import profile first")?;
            let evidence: Value = serde_json::from_str(&raw)?;
            out.extend(evidence_strings(&evidence)?);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|value| seen.insert(value.clone()));
    if out.is_empty() || out.len() > 200 {
        return Err("version needs 1..200 evidence facts".into());
    }
    Ok(out)
}
fn add(db: &Connection, id: &str, path: &Path, metadata: &Value) -> R<Value> {
    if !identifier(id) {
        return Err("invalid version id".into());
    }
    let label = val(metadata, "label");
    let tags = metadata["tags"].as_array().ok_or("tags must be array")?;
    let evidence = version_evidence(db, metadata)?;
    if label.is_empty()
        || label.chars().count() > 100
        || tags.is_empty()
        || tags.len() > 30
        || tags.iter().any(|v| {
            v.as_str()
                .is_none_or(|s| s.trim().chars().count() < 2 || s.chars().count() > 60)
        })
        || metadata["confirmed_facts"] != true
    {
        return Err(
            "label/tags/evidence and confirmed_facts:true required; use only actual resume facts"
                .into(),
        );
    }
    let path = super::resume_online::local_regular_file(path)?;
    if !matches!(
        path.extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "pdf" | "doc" | "docx"
    ) {
        return Err("PDF or Word only".into());
    }
    let (hash, bytes, modified) = digest(&path)?;
    // The user declaration does not imply we independently verified the contents.
    let record = json!({"id":id,"label":label,"tags":tags,"evidence":evidence,"path":path.to_string_lossy(),"filename":path.file_name().unwrap_or_default().to_string_lossy(),"sha256":hash,"bytes":bytes,"modified":modified,"evidence_source":"user_declared","project_ids":metadata["project_ids"],"skill_ids":metadata["skill_ids"],"education_ids":metadata["education_ids"]});
    db.execute(
        "INSERT INTO cm_resume_versions(id,meta,created) VALUES(?,?,?)",
        params![id, record.to_string(), store::now()],
    )?;
    Ok(summary(&record))
}
fn summary(v: &Value) -> Value {
    json!({"version_id":v["id"],"label":v["label"],"filename":v["filename"],"sha256":v["sha256"],"bytes":v["bytes"],"modified":v["modified"],"evidence_source":v["evidence_source"]})
}
fn all(db: &Connection) -> R<Vec<Value>> {
    // Missing table on existing read-only DB means no catalog. CLI add initializes it.
    let has:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cm_resume_versions')",[],|r|r.get(0))?;
    if !has {
        return Ok(vec![]);
    }
    let mut q = db.prepare("SELECT meta FROM cm_resume_versions ORDER BY id")?;
    let rows = q.query_map([], |r| r.get::<_, String>(0))?;
    rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
}
fn hit(text: &str, tag: &str) -> bool {
    let tag = tag.trim().to_lowercase();
    if tag.chars().all(|c| c.is_ascii_alphanumeric()) {
        return text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|x| x == tag);
    }
    text.contains(&tag)
}
fn rank(versions: &[Value], job: &Value) -> Value {
    if val(job, "title").is_empty()
        || val(job, "description").chars().count() < 30
        || job["partial"] == true
        || job["match_status"] == "rejected"
        || job["match_status"] == "review"
    {
        return json!({"status":"review","reason":"job_evidence_incomplete"});
    }
    let title = val(job, "title").to_lowercase();
    let desc = val(job, "description").to_lowercase();
    let mut scores = Vec::new();
    for v in versions {
        let text = v["evidence"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase()
            })
            .unwrap_or_default();
        let mut matched = vec![];
        let mut seen = std::collections::HashSet::new();
        let mut score = 0;
        for t in v["tags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !seen.insert(t.to_lowercase()) || !hit(&text, t) {
                continue;
            }
            let n = if hit(&title, t) {
                3
            } else if hit(&desc, t) {
                1
            } else {
                0
            };
            if n > 0 {
                score += n;
                matched.push(t)
            }
        }
        scores.push((score, v, matched));
    }
    scores.sort_by(|a, b| b.0.cmp(&a.0));
    let Some((score, v, hits)) = scores.first() else {
        return json!({"status":"review","reason":"no_resume_versions"});
    };
    if *score < 3 || scores.get(1).is_some_and(|next| next.0 == *score) {
        return json!({"status":"review","reason":"insufficient_or_tied_evidence","top_score":score});
    }
    json!({"status":"matched","version_id":v["id"],"score":score,"matched_tags":hits,"source":"user_declared_evidence","attachment_verified":false})
}
pub fn select(db: &Connection, job: &Value) -> R<Value> {
    let versions = match all(db) {
        Ok(v) => v,
        Err(_) => return Ok(json!({"status":"review","reason":"resume_catalog_unavailable"})),
    };
    let result = rank(&versions, job);
    if result["status"] == "matched" {
        let Some(v) = versions.iter().find(|v| v["id"] == result["version_id"]) else {
            return Ok(json!({"status":"review","reason":"version_metadata_missing"}));
        };
        if val(v, "sha256").len() != 64 || val(v, "path").is_empty() {
            return Ok(json!({"status":"review","reason":"version_metadata_missing"}));
        }
        let meta = super::resume_online::local_regular_file(Path::new(val(v, "path")))
            .and_then(|p| Ok(fs::metadata(p)?));
        match meta {
            Ok(m)
                if m.is_file()
                    && v["bytes"] == m.len()
                    && m.modified()
                        .ok()
                        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                        .is_some_and(|t| v["modified"] == t.as_secs()) => {}
            _ => {
                return Ok(
                    json!({"status":"review","reason":"attachment_missing_or_changed","version_id":v["id"]}),
                )
            }
        }
    }
    Ok(result)
}
fn version(db: &Connection, id: &str) -> R<Value> {
    all(db)?
        .into_iter()
        .find(|v| v["id"] == id)
        .ok_or_else(|| "version not found".into())
}
fn check(v: &Value) -> R<()> {
    let (d, n, m) = digest(Path::new(val(v, "path")))?;
    if v["sha256"] != d || v["bytes"] != n || v["modified"] != m {
        return Err("registered attachment changed; register a new version".into());
    }
    Ok(())
}
fn feed(db: &Connection, id: i64) -> R<Value> {
    let raw: String = db.query_row(
        "SELECT payload FROM feed WHERE rowid=? AND done=0",
        params![id],
        |r| r.get(0),
    )?;
    let v: Value = serde_json::from_str(&raw)?;
    if v["kind"] != "job"
        || v["partial"] == true
        || v["match_status"] != "matched"
        || val(&v, "company").is_empty()
    {
        return Err("eligible verified job required".into());
    }
    Ok(v)
}
fn identity(job: &Value, who: &Value) -> R<String> {
    let allowed = [
        ("url", 512),
        ("company", 180),
        ("title", 180),
        ("recipient", 120),
    ];
    if who.as_object().is_none_or(|obj| {
        obj.len() != allowed.len() || obj.keys().any(|k| !allowed.iter().any(|(key, _)| key == k))
    }) || allowed.iter().any(|(key, max)| {
        who[*key].as_str().is_none_or(|v| {
            v.trim().is_empty() || v.chars().count() > *max || v.chars().any(char::is_control)
        })
    }) {
        return Err(
            "identity requires exactly url/company/title/recipient, within length limits".into(),
        );
    }
    let url = val(job, "url");
    if ![
        "https://www.zhipin.com/job_detail/",
        "https://www.shixiseng.com/intern/inn_",
    ]
    .iter()
    .any(|p| {
        url.strip_prefix(p)
            .is_some_and(|x| !x.is_empty() && !x.contains(['/', '?', '#']))
    }) || ["url", "company", "title"]
        .iter()
        .any(|&k| val(job, k).is_empty() || val(job, k) != val(who, k))
        || val(who, "recipient").is_empty()
        || val(who, "recipient").chars().count() > 120
    {
        return Err("job/company/recipient identity mismatch or missing".into());
    }
    Ok(json!([
        url,
        val(who, "company").to_lowercase(),
        val(who, "title"),
        val(who, "recipient").to_lowercase()
    ])
    .to_string())
}
const PREVIEW_TTL_SECS: u64 = 900;
fn expire(db: &Connection, at: u64) -> R<usize> {
    let Some(cutoff) = at.checked_sub(PREVIEW_TTL_SECS) else {
        return Ok(0);
    };
    // Expiration only affects untouched previews. A reviewed identity remains
    // blocked permanently; no old record is deleted.
    Ok(db.execute("UPDATE cm_resume_preview_ledger SET state='expired',closed_at=? WHERE state='preview' AND created<?",params![at,cutoff])?)
}
fn prepare(db: &Connection, feed_id: i64, version_id: &str, who: &Value) -> R<Value> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let now = store::now();
    expire(&tx, now)?;
    let job = feed(&tx, feed_id)?;
    let ident = identity(&job, who)?;
    let v = version(&tx, version_id)?;
    check(&v)?;
    let chosen = select(&tx, &job)?;
    if chosen["status"] != "matched" || chosen["version_id"] != version_id {
        return Err("version selection needs manual review".into());
    }
    let idv: Value = serde_json::from_str(&ident)?;
    let duplicate:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM cm_resume_preview_ledger WHERE state IN ('preview','reviewed') AND (feed_id=? OR json_extract(identity,'$[0]')=? OR (json_extract(identity,'$[1]')=? AND json_extract(identity,'$[3]')=?)))",params![feed_id,idv[0].as_str(),idv[1].as_str(),idv[3].as_str()],|r|r.get(0))?;
    if duplicate {
        return Err(
            "active preview/review already exists; only unreviewed previews can be cancelled or expire".into(),
        );
    }
    tx.execute("INSERT INTO cm_resume_preview_ledger(feed_id,version_id,identity,hash,created,state) VALUES(?,?,?,?,?,'preview')",params![feed_id,version_id,ident,val(&v,"sha256"),store::now()])?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(
        json!({"preview_id":id,"feed_id":feed_id,"version":summary(&v),"identity":{"url":val(who,"url"),"company":val(who,"company"),"title":val(who,"title"),"recipient":val(who,"recipient")},"sent":false,"requires_user_confirmation":true,"platform_attachment_verified":false,"expires_in_s":PREVIEW_TTL_SECS}),
    )
}
fn verify(db: &Connection, id: i64, who: &Value, confirmation: &str) -> R<Value> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    expire(&tx, store::now())?;
    let (feed_id, version_id, ident, hash, created, state): (i64,String,String,String,u64,String) = tx.query_row(
        "SELECT feed_id,version_id,identity,hash,created,state FROM cm_resume_preview_ledger WHERE id=?",
        params![id], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    if state != "preview"
        || store::now()
            .checked_sub(created)
            .is_none_or(|age| age > PREVIEW_TTL_SECS)
        || confirmation != format!("review-{id}-{hash}")
    {
        tx.commit()?; // Persist expiry; never consume a live preview on a wrong token.
        return Err("preview expired/used or confirmation mismatch".into());
    }
    let v = version(&tx, &version_id)?;
    check(&v)?;
    let job = feed(&tx, feed_id)?;
    if val(&v, "sha256") != hash || identity(&job, who)? != ident {
        return Err("attachment or recipient changed".into());
    }
    // Rank may have changed since creation, independent of the file checksum.
    let current = select(&tx, &job)?;
    if current["status"] != "matched" || current["version_id"] != version_id {
        return Err("version selection changed; review again".into());
    }
    let now = store::now();
    if now
        .checked_sub(created)
        .is_none_or(|age| age > PREVIEW_TTL_SECS)
    {
        expire(&tx, now)?;
        tx.commit()?;
        return Err("preview expired during attachment verification".into());
    }
    if tx.execute("UPDATE cm_resume_preview_ledger SET state='reviewed',closed_at=? WHERE id=? AND state='preview' AND created=?",params![now,id,created])? != 1 {
        return Err("review already recorded".into());
    }
    tx.commit()?;
    Ok(
        json!({"preview_id":id,"status":"local_review_only","sent":false,"platform_attachment_verified":false,"requires_live_platform_check":true}),
    )
}
fn cancel_preview(db: &Connection, id: i64) -> R<Value> {
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)?;
    let now = store::now();
    expire(&tx, now)?;
    if tx.execute("UPDATE cm_resume_preview_ledger SET state='cancelled',closed_at=? WHERE id=? AND state='preview'",params![now,id])?!=1{
        tx.commit()?;return Err("preview missing or already inactive".into())
    }
    tx.commit()?;
    Ok(json!({"preview_id":id,"status":"cancelled","sent":false,"history_preserved":true}))
}
fn read_json(path: &str) -> R<Value> {
    let mut bytes = Vec::new();
    fs::File::open(super::resume_online::local_regular_file(Path::new(path))?)?
        .take(256 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 256 * 1024 {
        return Err("metadata exceeds limit".into());
    }
    Ok(serde_json::from_str(
        std::str::from_utf8(&bytes)?.trim_start_matches('\u{feff}'),
    )?)
}
pub fn run(args: &[String]) -> R<Value> {
    let db = store::open()?;
    init(&db)?;
    let a: Vec<_> = args.iter().map(String::as_str).collect();
    match a.as_slice(){
        ["profile-import",path]=>profile_import(&db,&read_json(path)?),
        ["profile-summary"]=>profile_summary(&db),
        ["list"]=>Ok(json!({"versions":all(&db)?.iter().map(summary).collect::<Vec<_>>(),"sent":false})),
        ["add",id,path,meta]=>add(&db,id,Path::new(path),&read_json(meta)?),
        ["match",id]=>select(&db,&feed(&db,id.parse()?)?),
        ["prepare",id,version_id,who]=>prepare(&db,id.parse()?,version_id,&read_json(who)?),
        ["cancel-preview",id]=>cancel_preview(&db,id.parse()?),
        ["verify",id,who,"--confirm",token]=>verify(&db,id.parse()?,&read_json(who)?,token),
        _=>Err("cm resume versions profile-import FILE | profile-summary | list | add ID PDF_OR_DOC META.json | match FEED_ID | prepare FEED_ID VERSION_ID IDENTITY.json | cancel-preview PREVIEW_ID | verify PREVIEW_ID IDENTITY.json --confirm review-ID-SHA256".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_rank_ties_incomplete_and_ascii_boundaries() {
        let v = json!({"id":"agent","tags":["Agent","RAG"],"evidence":["Agent RAG project"]});
        let j = json!({"title":"Agent 开发实习","description":"负责真实 Agent 系统的代码维护、接口设计、数据清洗和文档编写"});
        assert_eq!(rank(&[v.clone()], &j)["status"], "matched");
        assert_eq!(
            rank(&[v.clone(), v.clone()], &j)["reason"],
            "insufficient_or_tied_evidence"
        );
        assert_eq!(
            rank(
                &[v],
                &json!({"title":"management","description":"very long management administration job description"})
            )["status"],
            "review"
        );
    }
    #[test]
    fn profile_import_idempotent_atomic_and_version_references() {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let input = json!({"confirmed_facts":true,
            "projects":[{"id":"P1","name":"Demo  Agent","evidence":["Agent  coding","Agent coding"]}],
            "skills":[{"id":"s1","name":"Python","evidence":["Python fixture"]}],
            "education":[{"id":"e1","name":"Demo degree","evidence":["Sample education"]}]});
        assert_eq!(profile_import(&db, &input).unwrap()["added"], 3);
        assert_eq!(profile_import(&db, &input).unwrap()["unchanged"], 3);
        assert!(profile_import(&db,&json!({"confirmed_facts":true,"projects":[{"id":"new","name":"New","evidence":["new fact"]},{"id":"p1","name":"Different","evidence":["different fact"]}]})).is_err());
        assert_eq!(profile_summary(&db).unwrap()["counts"]["projects"], 1);
        assert!(profile_import(&db, &json!({"confirmed_facts":false,"projects":[]})).is_err());
        assert!(version_evidence(&db, &json!({"project_ids":["missing"]})).is_err());
        let evidence =
            version_evidence(&db, &json!({"project_ids":["P1"],"skill_ids":["s1"]})).unwrap();
        assert_eq!(evidence, vec!["Agent coding", "Python fixture"]);
        let path =
            std::env::temp_dir().join(format!("cm-profile-ref-test-{}.pdf", std::process::id()));
        fs::write(&path, b"demo").unwrap();
        add(
            &db,
            "profile_v",
            &path,
            &json!({"confirmed_facts":true,"label":"demo","tags":["Agent"],"project_ids":["P1"]}),
        )
        .unwrap();
        let job = json!({"title":"Agent 开发实习","description":"负责真实 Agent 系统的代码维护、接口开发、数据清洗与文档编写"});
        assert_eq!(select(&db, &job).unwrap()["version_id"], "profile_v");
        fs::remove_file(&path).unwrap();
        assert_eq!(
            select(&db, &job).unwrap()["reason"],
            "attachment_missing_or_changed"
        );
    }
    #[test]
    fn expiry_migration_concurrent_prepare_and_review() {
        use std::sync::{Arc, Barrier};
        let folder = std::env::temp_dir().join(format!("cm-expiry-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let dbfile = folder.join("test.sqlite");
        let file = folder.join("sample.pdf");
        fs::write(&file, b"sample").unwrap();
        let job = json!({"kind":"job","match_status":"matched","title":"Agent 开发实习","company":"test","url":"https://www.zhipin.com/job_detail/example.html","description":"负责真实 Agent 系统的代码维护、接口设计、数据清洗与文档编写"});
        let who =
            json!({"url":job["url"],"company":"test","title":job["title"],"recipient":"test HR"});
        let db = Connection::open(&dbfile).unwrap();
        // Original schema is migrated once without destroying historical rows.
        db.execute_batch("CREATE TABLE feed(payload TEXT,done INTEGER); CREATE TABLE cm_resume_previews(id INTEGER PRIMARY KEY,feed_id INTEGER,version_id TEXT,identity TEXT,hash TEXT,created INTEGER,state TEXT);").unwrap();
        db.execute("INSERT INTO feed VALUES(?,0)", params![job.to_string()])
            .unwrap();
        db.execute(
            "INSERT INTO cm_resume_previews VALUES(7,1,'old',?,'oldhash',?,'preview')",
            params![
                identity(&job, &who).unwrap(),
                store::now() - PREVIEW_TTL_SECS - 1
            ],
        )
        .unwrap();
        init(&db).unwrap();
        let v=add(&db,"v",&file,&json!({"label":"demo","tags":["Agent"],"evidence":["Agent demo"],"confirmed_facts":true})).unwrap();
        assert!(verify(&db, 7, &who, "review-7-oldhash").is_err());
        assert_eq!(
            db.query_row(
                "SELECT state FROM cm_resume_preview_ledger WHERE id=7",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "expired"
        );
        assert_eq!(
            db.query_row("SELECT state FROM cm_resume_previews WHERE id=7", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "preview"
        );
        init(&db).unwrap(); // no duplicate or reimport
        let barrier = Arc::new(Barrier::new(2));
        let race = (0..2)
            .map(|_| {
                let f = dbfile.clone();
                let w = who.clone();
                let b = barrier.clone();
                std::thread::spawn(move || {
                    let db = Connection::open(f).unwrap();
                    db.busy_timeout(std::time::Duration::from_secs(3)).unwrap();
                    b.wait();
                    prepare(&db, 1, "v", &w).ok()
                })
            })
            .collect::<Vec<_>>();
        let results = race
            .into_iter()
            .filter_map(|t| t.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(results.len(), 1);
        let id = results[0]["preview_id"].as_i64().unwrap();
        assert!(id > 7);
        cancel_preview(&db, id).unwrap();
        let next = prepare(&db, 1, "v", &who).unwrap()["preview_id"]
            .as_i64()
            .unwrap();
        assert!(next > id);
        let token = format!("review-{next}-{}", v["sha256"].as_str().unwrap());
        let barrier = Arc::new(Barrier::new(2));
        let race = (0..2)
            .map(|_| {
                let f = dbfile.clone();
                let w = who.clone();
                let b = barrier.clone();
                let token = token.clone();
                std::thread::spawn(move || {
                    let db = Connection::open(f).unwrap();
                    db.busy_timeout(std::time::Duration::from_secs(3)).unwrap();
                    b.wait();
                    verify(&db, next, &w, &token).is_ok()
                })
            })
            .collect::<Vec<_>>();
        assert_eq!(
            race.into_iter()
                .map(|t| t.join().unwrap())
                .filter(|yes| *yes)
                .count(),
            1
        );
        assert!(cancel_preview(&db, next).is_err());
        assert!(prepare(&db, 1, "v", &who).is_err());
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM cm_resume_preview_ledger", [], |r| r
                .get::<_, i64>(
                0
            ))
            .unwrap(),
            3
        );
        drop(db);
        fs::remove_file(file).unwrap();
        fs::remove_file(dbfile).unwrap();
        fs::remove_dir(folder).unwrap();
    }
    #[test]
    fn identity_rejects_unknown_fields_and_oversized_json() {
        let j = json!({"url":"https://www.zhipin.com/job_detail/test.html","company":"Demo","title":"Engineer"});
        let mut who =
            json!({"url":j["url"],"company":j["company"],"title":j["title"],"recipient":"Test"});
        assert!(identity(&j, &who).is_ok());
        who["notes"] = json!("x".repeat(2048));
        assert!(identity(&j, &who).is_err());
        who.as_object_mut().unwrap().remove("notes");
        who["recipient"] = json!("a".repeat(121));
        assert!(identity(&j, &who).is_err());
        let path =
            std::env::temp_dir().join(format!("cm-bounded-meta-test-{}.json", std::process::id()));
        fs::write(&path, b"{}".repeat(256 * 1024)).unwrap();
        assert!(read_json(path.to_str().unwrap()).is_err());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn file_hash_and_duplicate_preview() {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        db.execute_batch("CREATE TABLE feed(payload TEXT,done INTEGER);")
            .unwrap();
        let job = json!({"kind":"job","match_status":"matched","title":"Agent 开发实习","company":"test","url":"https://www.zhipin.com/job_detail/test.html","description":"负责真实 Agent 系统的代码维护、接口设计、数据清洗与文档编写"});
        db.execute("INSERT INTO feed VALUES(?,0)", params![job.to_string()])
            .unwrap();
        let path =
            std::env::temp_dir().join(format!("cm-resume-version-test-{}.pdf", std::process::id()));
        fs::write(&path, b"abc").unwrap();
        let v=add(&db,"v1",&path,&json!({"label":"demo","tags":["Agent"],"evidence":["Agent demo"],"confirmed_facts":true})).unwrap();
        assert_eq!(
            v["sha256"],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let who =
            json!({"url":job["url"],"company":"test","title":job["title"],"recipient":"test HR"});
        let p = prepare(&db, 1, "v1", &who).unwrap();
        let id = p["preview_id"].as_i64().unwrap();
        assert!(prepare(&db, 1, "v1", &who).is_err());
        assert!(verify(&db, id, &who, "wrong").is_err());
        let token = format!("review-{id}-{}", v["sha256"].as_str().unwrap());
        assert_eq!(verify(&db, id, &who, &token).unwrap()["sent"], false);
        assert!(verify(&db, id, &who, &token).is_err());
        fs::write(&path, b"changed").unwrap();
        assert!(check(&version(&db, "v1").unwrap()).is_err());
        fs::remove_file(&path).unwrap();
    }
}
