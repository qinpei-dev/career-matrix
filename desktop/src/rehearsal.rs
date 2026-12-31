use careermatrix_bridge::matching;
use rusqlite::Connection;
use serde_json::{json, Value};

pub fn preview(db: &Connection, profile: &Value) -> super::ResultCM {
    let tx = db.unchecked_transaction()?;
    let queue = crate::queue::snapshot(&tx)?;
    let mut jobs = vec![];
    let mut personal = vec![];
    let mut greetings = vec![];
    let mut interviews = vec![];
    for item in queue["items"].as_array().ok_or("Invalid queue")? {
        if item["source"] != "feed" || item["status"] == "processed" {
            continue;
        }
        if item["kind"] == "chat" {
            if item["status"] == "reply_review" && item["intent"] == "greeting" {
                let row =
                    crate::queue::record(&tx, "feed", item["id"].as_i64().ok_or("Invalid ID")?)?;
                let route = crate::queue::route_chat(row["record"]["title"].as_str().unwrap_or(""));
                greetings.push(json!({"id":item["id"],"draft":route["draft"]}));
            } else if item["intent"] != "rejection" {
                personal.push(json!({"id":item["id"],"intent":item["intent"]}));
            }
            if item["status"] == "interview_review" {
                interviews.push(item["id"].clone());
            }
            continue;
        }
        if item["kind"] != "job" {
            continue;
        }
        let id = item["id"].as_i64().ok_or("Invalid ID")?;
        let job = &crate::queue::record(&tx, "feed", id)?["record"];
        let assessment = matching::evaluate(job, profile);
        let stage = match assessment["match_status"].as_str() {
            Some("rejected") => "skip",
            Some("matched")
                if item["status"] == "job_review" && job["match_status"] != "rejected" =>
            {
                "draft"
            }
            _ => "verify",
        };
        let draft = if stage == "draft" {
            assessment["body"].clone()
        } else {
            Value::Null
        };
        jobs.push(json!({"id":id,"stage":stage,"score":assessment["score"],"draft":draft,"reason":assessment["reason"]}));
    }
    jobs.sort_by_key(|j| {
        (
            match j["stage"].as_str() {
                Some("draft") => 0,
                Some("verify") => 1,
                _ => 2,
            },
            std::cmp::Reverse(j["score"].as_i64()),
        )
    });
    Ok(
        json!({"personal":personal,"greetings":greetings,"dry_run":true,"sent":false,"resume_label_set":profile["resume"].as_str().is_some_and(|s|!s.trim().is_empty()),
        "truncated":queue["truncated"],"counts":queue["counts"],"interview_preview_ids":interviews,"jobs":jobs}),
    )
}

#[test]
fn separates_interviews_and_never_sends() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE feed(k TEXT PRIMARY KEY,payload TEXT,created INTEGER,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0);").unwrap();
    careermatrix_bridge::actions::init(&db).unwrap();
    let job = json!({"kind":"job","url":"https://www.zhipin.com/job_detail/test.html","title":"AI 智能体研发实习","location":"成都市高新区","education":"本科及以上","description":"参与项目中的功能迭代、接口维护、测试与文档编写，协助团队定位问题并进行技术评审。"});
    let mut partial = job.clone();
    partial["partial"] = json!(true);
    for (i,v) in [job,partial,json!({"kind":"chat","title":"明天下午方便面试吗？","url":"https://www.zhipin.com/web/geek/chat"})].iter().enumerate(){
        db.execute("INSERT INTO feed(k,payload,created) VALUES(?,?,0)",rusqlite::params![i,v.to_string()]).unwrap();
    }
    let before = db.total_changes();
    let out=preview(&db,&json!({"city":"成都","target":"AI 研发实习","keywords":"AI Agent","education":"本科 2027届","facts":"参与过软件项目"})).unwrap();
    assert_eq!(out["interview_preview_ids"], json!([3]));
    assert_eq!(out["jobs"][0]["stage"], "draft");
    assert!(out["jobs"][1]["draft"].is_null());
    assert_eq!(out["sent"], false);
    assert_eq!(before, db.total_changes());
}
