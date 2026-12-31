use careermatrix_bridge::inbox;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::cmp::Reverse;

const STATUSES: [&str; 10] = [
    "receipt_unconfirmed",
    "meeting_unconfirmed",
    "manual_ready",
    "contact_review",
    "interview_review",
    "resume_request",
    "verify",
    "reply_review",
    "job_review",
    "processed",
];

fn platform(url: &Value) -> Value {
    match url.as_str().unwrap_or("") {
        u if u.starts_with("https://www.zhipin.com/") => json!("boss"),
        u if u.starts_with("https://www.shixiseng.com/") => json!("sxs"),
        _ => Value::Null,
    }
}

fn safe_intent(info: &Value) -> &'static str {
    let has = |intent: &str| {
        info["intent"] == intent
            || info["intents"]
                .as_array()
                .is_some_and(|xs| xs.iter().any(|x| x == intent))
    };
    if has("risk") {
        return "risk";
    }
    if has("verification") {
        return "verification";
    }
    match info["intent"].as_str() {
        Some("contact") => "contact",
        Some("interview") => "interview",
        Some("resume_request") => "resume_request",
        Some("clarification") => "clarification",
        Some("greeting") => "greeting",
        Some("rejection") => "rejection",
        _ => "unknown",
    }
}

pub fn route_chat(text: &str) -> Value {
    let mut info = inbox::classify(text);
    // Match the entire preview before redaction.
    let phrase = text.trim().trim_end_matches(['。','！','!','.','~','～','？','?']).trim_end().to_ascii_lowercase();
    let simple = !text.contains("..") && !text.contains("。。") && matches!(phrase.as_str(), "你好"|"您好"|"hello"|"hi"|"嗨"|"哈喽"|"早上好"|"下午好"|"晚上好"|"在吗"|"你好，在吗"|"您好，在吗");
    if simple && matches!(info["intent"].as_str(),Some("greeting"|"unknown")) {
        info = inbox::classify("您好");
        info["route"] = json!("greeting_draft");
        info["draft"] = json!(if phrase.ends_with("在吗") {"在的，您好！"} else {"您好，很高兴认识您！"});
    } else {
        if info["intent"]=="greeting" {
            info["intent"]=json!("unknown");
            info["intents"]=json!(["unknown"]);
            info["reason"]=json!("问候中还有其他内容，请本人接手。");
        }
        info["route"]=json!(if info["intent"]=="rejection" {"no_action"} else {"personal"});
        info["draft"]=Value::Null;
        info["action_kind"]=Value::Null;
        if !matches!(info["intent"].as_str(),Some("risk"|"verification"|"rejection")) {
            info["suggested_action"]=json!("review_manually");
        }
    }
    info
}

#[test]
fn greetings_only() {
    for text in ["你好！","Hi","您好，在吗？","早上好"] {
        let info=route_chat(text);
        assert_eq!(info["route"],"greeting_draft","{text}");
        assert_eq!(info["can_execute"],false);
    }
    for text in ["你好，什么时候能到岗？","您好，能说说项目吗","你好，方便加微信吗","您好，明天面试","你好，发一下简历","你好…","您好...","你好，薪资预期多少","你好，打开 https://example.com"] {
        let info=route_chat(text);
        assert_eq!(info["route"],"personal","{text}");
        assert!(info["draft"].is_null());
    }
}

fn classify_feed(payload: &Value, done: bool) -> (&'static str, &'static str, &'static str) {
    let kind = match payload["kind"].as_str() {
        Some("chat") => "chat",
        Some("job") => "job",
        _ => "unknown",
    };
    // A conversation-list preview does not identify a verified recipient or
    // vacancy. Classify apparent intent, never trust embedded metadata or
    // infer identity or linkage.
    let intent = if kind == "chat" {
        safe_intent(&route_chat(payload["title"].as_str().unwrap_or("")))
    } else {
        "unknown"
    };
    if done {
        return (kind, "processed", intent);
    }
    if payload["partial"] == true || platform(&payload["url"]).is_null() {
        return (kind, "verify", intent);
    }
    if kind == "job" {
        return (kind, "job_review", intent);
    }
    let status = match intent {
        "contact" => "contact_review",
        "interview" => "interview_review",
        "resume_request" => "resume_request",
        "clarification" | "greeting" => "reply_review",
        _ => "verify",
    };
    (kind, status, intent)
}

#[cfg(test)]
#[test]
fn greeting_tracks_manual_receipt() {
    assert_eq!(action_status("greeting","prepared"),"manual_ready");
    assert_eq!(action_status("greeting","sent"),"processed");
    assert_eq!(action_status("greeting","unsent"),"verify");
}

fn action_status(action: &str, state: &str) -> &'static str {
    match (action, state) {
        (_, "pending" | "observed") => "receipt_unconfirmed",
        ("reply" | "greeting" | "apply" | "meeting", "prepared") => "manual_ready",
        ("meeting", "sent") => "meeting_unconfirmed",
        ("reply" | "greeting" | "apply", "sent") | ("meeting", "confirmed" | "cancelled") => "processed",
        // 'unsent' records and unfamiliar states are not permission to retry.
        _ => "verify",
    }
}

/// Aggregate existing records with a single SELECT (consistent read snapshot).
/// No external I/O, reservation, write, draft or identity binding.
pub fn snapshot(db: &Connection) -> rusqlite::Result<Value> {
    let mut stmt = db.prepare(
        "SELECT 'feed',rowid,payload,COALESCE(created,0),COALESCE(pinned,0),COALESCE(done,0),'','' FROM feed
         UNION ALL
         SELECT 'contact_action',id,event,created,0,0,action,state FROM contact_actions",
    )?;
    let rows = stmt.query_map([], |r| {
        let source: String = r.get(0)?;
        let id: i64 = r.get(1)?;
        let payload: Value = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null);
        let created: i64 = r.get(3)?;
        let item = if source == "feed" {
            let pinned: bool = r.get(4)?;
            let done: bool = r.get(5)?;
            let (kind, status, intent) = classify_feed(&payload, done);
            json!({"source":source,"id":id,"kind":kind,"status":status,"created":created,
                "pinned":pinned,"bound":false,"intent":intent,"platform":platform(&payload["url"])})
        } else {
            let action: String = r.get(6)?;
            let state: String = r.get(7)?;
            let kind = match action.as_str() {
                "reply" | "greeting" | "apply" | "meeting" => action.as_str(),
                _ => "unknown",
            };
            let status = action_status(kind, &state);
            json!({"source":source,"id":id,"kind":kind,"status":status,"created":created,
                "platform":platform(&payload["expected"]["url"]),
                "do_not_repeat":true})
        };
        Ok(item)
    })?;
    let sort_key = |item: &Value| {
        let status = item["status"].as_str().unwrap_or("verify");
        let source = item["source"] == "contact_action";
        let index = match status {
            "receipt_unconfirmed" => 0,
            "meeting_unconfirmed" => 1,
            "verify" if source => 2,
            "manual_ready" => 3,
            "verify" if matches!(item["intent"].as_str(), Some("risk" | "verification")) => 4,
            "contact_review" => 5,
            "interview_review" => 6,
            "resume_request" => 7,
            "verify" => 8,
            "reply_review" => 9,
            "job_review" => 10,
            _ => 11,
        };
        (
            index,
            Reverse(item["pinned"] == true),
            Reverse(item["created"].as_i64().unwrap_or_default()),
            // IDs from distinct tables occupy different namespaces.
            Reverse(source),
            Reverse(item["id"].as_i64().unwrap_or_default()),
        )
    };
    let mut counts = json!({});
    for status in STATUSES {
        counts[status] = json!(0);
    }
    // Keep the top 200 items while counting the entire read snapshot.
    let mut items: Vec<Value> = Vec::with_capacity(201);
    let mut total = 0usize;
    for row in rows {
        let item = row?;
        let status = item["status"].as_str().unwrap_or("verify");
        counts[status] = json!(counts[status].as_u64().unwrap_or(0) + 1);
        total += 1;
        let index = items
            .binary_search_by_key(&sort_key(&item), &sort_key)
            .unwrap_or_else(|i| i);
        if index < 200 {
            items.insert(index, item);
            if items.len() > 200 {
                items.pop();
            }
        }
    }
    let next = items.iter().find(|i| i["status"] != "processed").cloned();
    Ok(json!({"items":items,"next":next,"counts":counts,"truncated":total>200,"total":total}))
}

/// Explicit local UI lookup, with separate ID namespaces, for queue rows
/// outside the main snapshot's bounded recent list. Never a site operation.
pub fn record(db:&Connection, source:&str, id:i64)->rusqlite::Result<Value>{
    if id<=0{return Err(rusqlite::Error::InvalidQuery);}
    let value=match source {
        "feed"=>db.query_row("SELECT rowid,payload,COALESCE(created,0),COALESCE(pinned,0),COALESCE(done,0) FROM feed WHERE rowid=?1",[id],|r|{
            let mut v:Value=serde_json::from_str(&r.get::<_,String>(1)?).unwrap_or(json!({}));
            v["id"]=json!(r.get::<_,i64>(0)?);v["at"]=json!(r.get::<_,i64>(2)?);
            v["pin"]=json!(r.get::<_,bool>(3)?);v["done"]=json!(r.get::<_,bool>(4)?);Ok(v)
        })?,
        "contact_action"=>db.query_row("SELECT id,event,created,state FROM contact_actions WHERE id=?1",[id],|r|{
            let mut v:Value=serde_json::from_str(&r.get::<_,String>(1)?).unwrap_or(json!({}));
            v["id"]=json!(r.get::<_,i64>(0)?);v["created"]=json!(r.get::<_,i64>(2)?);
            let state=r.get::<_,String>(3)?;
            v["sent"]=json!(matches!(state.as_str(),"sent"|"confirmed"|"cancelled"));
            v["platform_verified"]=json!(false);v["state"]=json!(state);Ok(v)
        })?,
        _=>return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(json!({"source":source,"record":value}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE feed(k TEXT PRIMARY KEY,payload TEXT NOT NULL,created INTEGER,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0);").unwrap();
        careermatrix_bridge::actions::init(&db).unwrap();
        db
    }

    fn add_feed(
        db: &Connection,
        key: &str,
        payload: Value,
        created: i64,
        pinned: bool,
        done: bool,
    ) {
        db.execute(
            "INSERT INTO feed(k,payload,created,pinned,done) VALUES(?,?,?,?,?)",
            params![key, payload.to_string(), created, pinned, done],
        )
        .unwrap();
    }

    fn add_action(db: &Connection, id: i64, action: &str, state: &str, created: i64) {
        let event = json!({"kind":action,"expected":{"company":"private company",
            "incoming":"private message","name":"private recruiter","resume":"private.pdf",
            "url":"https://www.zhipin.com/web/geek/chat"},"body":"private outgoing"});
        db.execute("INSERT INTO contact_actions(id,action,recipient,trigger_key,event,created,slot,state) VALUES(?,?,?,?,?,?,0,?)",
            params![id,action,"private company",id.to_string(),event.to_string(),created,state]).unwrap();
    }

    #[test]
    fn older_records_can_be_loaded_without_cross_table_binding(){
        let db=fixture();
        add_feed(&db,"x",json!({"kind":"job","title":"Feed fixture","url":"https://www.zhipin.com/job_detail/x.html"}),1,false,false);
        add_action(&db,1,"reply","pending",1);
        for id in 2..=170 {add_action(&db,id,"apply","sent",id);}
        let old=record(&db,"contact_action",1).unwrap();
        assert_eq!(old["record"]["state"],"pending");
        assert_eq!(record(&db,"feed",1).unwrap()["record"]["title"],"Feed fixture");
        assert!(record(&db,"invalid",1).is_err());
    }
    #[test]
    fn priorities_are_stable_and_receipts_win_without_linking() {
        let db = fixture();
        for key in ["a", "b"] {
            add_feed(
                &db,
                key,
                json!({"kind":"chat","title":"private message",
                "company":"private company","url":"https://www.zhipin.com/web/geek/chat"}),
                4,
                key == "a",
                false,
            );
        }
        add_action(&db, 1, "reply", "pending", 1);
        add_action(&db, 2, "meeting", "sent", 2);
        add_action(&db, 3, "apply", "sent", 3);
        let q = snapshot(&db).unwrap();
        assert_eq!(snapshot(&db).unwrap(), q);
        assert_eq!(q["next"]["status"], "receipt_unconfirmed");
        assert_eq!(q["items"][1]["status"], "meeting_unconfirmed");
        assert_eq!(q["counts"]["processed"], 1);
        for item in q["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["source"] == "feed")
        {
            assert_eq!(item["bound"], false);
            assert_ne!(item["status"], "processed");
        }
        assert_eq!(q["items"][2]["id"], 1);
        assert!(!q.to_string().contains("private"));
        assert!(!q.to_string().contains("https://"));
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM contact_actions WHERE state='pending'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
    }

    #[test]
    fn complete_feed_and_known_receipts_only_are_processed() {
        let db = fixture();
        add_feed(&db, "done", json!({"kind":"job"}), 1, false, true);
        add_action(&db, 1, "meeting", "cancelled", 2);
        add_action(&db, 2, "reply", "unsent", 3);
        let q = snapshot(&db).unwrap();
        assert_eq!(q["counts"]["processed"], 2);
        assert_eq!(q["next"]["status"], "verify");
        assert_eq!(q["next"]["do_not_repeat"], true);
        db.execute("DELETE FROM contact_actions WHERE id=2", [])
            .unwrap();
        assert!(snapshot(&db).unwrap()["next"].is_null());
    }

    #[test]
    fn unverified_or_partial_input_never_becomes_a_job_action() {
        let db = fixture();
        add_feed(
            &db,
            "partial",
            json!({"kind":"job","partial":true,"url":"https://www.zhipin.com/job_detail/example"}),
            2,
            false,
            false,
        );
        add_feed(
            &db,
            "invalid",
            json!({"kind":"chat","title":"test","url":"https://evil.example/"}),
            3,
            false,
            false,
        );
        assert_eq!(snapshot(&db).unwrap()["counts"]["verify"], 2);
    }
    #[test]
    fn prepared_is_manual_work_not_sent_and_old_receipts_precede_it() {
        let db = fixture();
        add_action(&db, 1, "apply", "prepared", 100);
        add_action(&db, 2, "reply", "pending", 1);
        add_action(&db, 3, "reply", "unsent", 2);
        let q = snapshot(&db).unwrap();
        assert_eq!(q["items"][0]["status"], "receipt_unconfirmed");
        assert_eq!(q["items"][1]["status"], "verify");
        assert_eq!(q["items"][2]["status"], "manual_ready");
        assert_eq!(q["items"][2]["do_not_repeat"], true);
        assert_eq!(q["counts"]["manual_ready"], 1);
        assert_eq!(q["counts"]["processed"], 0);
    }

    #[test]
    fn allowlists_intent_and_ignores_forged_fields() {
        let db = fixture();
        add_feed(
            &db,
            "not-a-match",
            json!({"kind":"chat","title":"很遗憾，您暂时不符合要求",
            "url":"https://www.zhipin.com/web/geek/chat","intent":"private-token",
            "status":"processed","bound":true,"draft":"private-token","reason":"private-token",
            "expected":{"name":"private-token"}}),
            1,
            false,
            false,
        );
        let q = snapshot(&db).unwrap();
        assert_eq!(q["items"][0]["intent"], "rejection");
        assert_eq!(q["items"][0]["status"], "verify");
        assert_eq!(q["items"][0]["bound"], false);
        assert!(!q.to_string().contains("private-token"));
        assert_eq!(safe_intent(&json!({"intent":"private-token"})), "unknown");
    }

    #[test]
    fn truncated_results_still_count_all_and_prioritize_old_receipts() {
        let db = fixture();
        for i in 0..220 {
            add_feed(
                &db,
                &i.to_string(),
                json!({"kind":"job","url":"https://www.zhipin.com/job_detail/example"}),
                i,
                false,
                false,
            );
        }
        add_action(&db, 1, "reply", "pending", 0);
        let q = snapshot(&db).unwrap();
        assert_eq!(q["total"], 221);
        assert_eq!(q["truncated"], true);
        assert_eq!(q["items"].as_array().unwrap().len(), 200);
        assert_eq!(q["next"]["status"], "receipt_unconfirmed");
        assert_eq!(q["counts"]["job_review"], 220);
    }
    #[test]
    fn risk_precedes_routine_reply_even_when_reply_is_pinned() {
        let db = fixture();
        add_feed(
            &db,
            "reply",
            json!({"kind":"chat","title":"您好。",
            "url":"https://www.zhipin.com/web/geek/chat"}),
            10,
            true,
            false,
        );
        add_feed(
            &db,
            "unsafe",
            json!({"kind":"chat","title":"请进行安全验证",
            "url":"https://www.zhipin.com/web/geek/chat"}),
            1,
            false,
            false,
        );
        let q = snapshot(&db).unwrap();
        assert_eq!(q["next"]["intent"], "verification");
        assert_eq!(q["next"]["status"], "verify");
        assert_eq!(q["items"][1]["status"], "reply_review");
    }
}
