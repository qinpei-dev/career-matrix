use super::ResultCM;
use careermatrix_bridge::{matching, profile, store};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::HashSet;

/// Executes only local work or queues a bounded request for the running WebView2
/// service. Neither path starts outreach or uploads a resume.
pub fn jobs_command(args: &[String]) -> ResultCM {
    match args.first().map(String::as_str) {
        Some("run") => jobs(&args[1..]),
        Some("tasks") if args.len()==1 => {
            let mut v=super::local_ipc::list_recent()?;
            if let Some(tasks)=v["tasks"].as_array_mut(){tasks.retain(|task|task["op"]=="jobs_scan");}
            Ok(v)
        }
        Some(op @ ("status" | "pause" | "resume" | "cancel")) if args.len() == 2 => {
            let id = args[1].parse::<i64>()?;
            if id < 1 { return Err("invalid task id".into()); }
            if op != "status" && super::local_ipc::status(id)?["op"] != "jobs_scan" {
                return Err("not a jobs scan task".into());
            }
            match op {
                "status" => {
                    let mut v = super::local_ipc::status(id)?;
                    if v["op"] != "jobs_scan" { return Err("not a jobs scan task".into()); }
                    let checkpoint=if matches!(v["state"].as_str(),Some("paused"|"partial"|"failed"|"interrupted"|"cancelled")){
                        super::local_ipc::checkpoint(id)
                    }else{Value::Null};
                    let ids = result_ids(&v, &checkpoint);
                    // Full ID list is local plumbing, not a default model payload.
                    if let Some(obj) = v["result"].as_object_mut() { obj.remove("feed_ids"); }
                    if let Some(ids) = ids {
                        let mut p = profile::read()?;
                        for k in ["target","city","keywords"] {
                            if v["args"][k].is_string() {p[k]=v["args"][k].clone();}
                        }
                        v["local_review"] = batch_ids(&mut store::open()?, &p, &ids)?;
                    }
                    Ok(v)
                }
                "pause" | "resume" | "cancel" => {
                    let v=match op {
                        "pause"=>super::local_ipc::pause(id)?,
                        "resume"=>super::local_ipc::resume(id)?,
                        _=>super::local_ipc::cancel(id)?,
                    };
                    Ok(json!({"request_id":id,"state":v["state"],"sent":0}))
                }
                _ => Err("unknown jobs action".into()),
            }
        }
        _ => Err("cm jobs run [--limit N] [--offset N] [--save] [--live --site boss|sxs|all] | tasks | status|pause|resume|cancel ID".into()),
    }
}

/// Prefer a completed result; if interrupted, keep all durable checkpoint IDs.
/// Never return the internal arrays or URLs in the public status payload.
fn result_ids(status: &Value, checkpoint: &Value) -> Option<Vec<i64>> {
    let result = status["result"]["feed_ids"].as_array();
    let earlier = checkpoint["feed_ids"].as_array();
    if result.is_none() && earlier.is_none() {
        return None;
    }
    let ids = result
        .into_iter()
        .flatten()
        .chain(earlier.into_iter().flatten())
        .filter_map(Value::as_i64)
        .filter(|x| *x > 0)
        .collect::<std::collections::BTreeSet<_>>();
    Some(ids.into_iter().take(500).collect())
}
pub fn jobs(args: &[String]) -> ResultCM {
    let mut limit = 50;
    let mut save = false;
    let mut offset = 0;
    let mut live = false;
    let mut site = "all";
    let mut overrides = json!({});
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--limit" => limit = it.next().ok_or("missing limit")?.parse::<u32>()?,
            "--offset" => offset = it.next().ok_or("missing offset")?.parse::<u32>()?,
            "--save" => save = true,
            "--live" => live = true,
            "--site" => site = it.next().ok_or("missing site")?.as_str(),
            "--target" | "--city" | "--keywords" => {
                let key = &a[2..];
                let value = it.next().ok_or("missing search preference")?.trim();
                let max = match key {
                    "target" => 60,
                    "city" => 12,
                    _ => 300,
                };
                if value.is_empty() || value.chars().count() > max {
                    return Err("invalid search preference".into());
                }
                overrides[key] = json!(value);
            }
            _ => return Err(
                "cm jobs run [--limit 1..500] [--offset N] [--save] [--live --site boss|sxs|all]"
                    .into(),
            ),
        }
    }
    if !(1..=500).contains(&limit) {
        return Err("limit must be 1..500".into());
    }
    let mut p = profile::read()?;
    if !matches!(site, "boss" | "sxs" | "all") {
        return Err("invalid site".into());
    }
    if live {
        if offset != 0 || save {
            return Err(
                "--live is asynchronous; --offset and --save apply only to local queue".into(),
            );
        }
        let mut request = json!({"site":site,"limit":limit});
        for (k, v) in overrides.as_object().unwrap() {
            p[k] = v.clone();
            request[k] = v.clone();
        }
        if request["target"].is_string() && request["keywords"].is_null() {
            request["keywords"] = request["target"].clone();
            p["keywords"] = p["target"].clone();
        }
        profile::search(&p).ok_or("configure search first")?;
        // Freeze the non-personal criteria at submission; subsequent setup
        // changes must not change the meaning of an existing scan.
        for key in ["city", "target", "keywords"] {
            if p[key].is_string() {
                request[key] = p[key].clone();
            }
        }
        return super::local_ipc::submit("jobs_scan", &request);
    }
    if site != "all" || !overrides.as_object().unwrap().is_empty() {
        return Err("search flags require --live".into());
    }
    profile::search(&p).ok_or("configure search first")?;
    batch(&mut store::open()?, &p, limit, offset, save)
}

fn batch(db: &mut Connection, p: &Value, limit: u32, offset: u32, save: bool) -> ResultCM {
    batch_impl(db, p, limit, offset, save, None)
}

fn batch_ids(db: &mut Connection, p: &Value, ids: &[i64]) -> ResultCM {
    let ids = ids
        .iter()
        .copied()
        .filter(|id| *id > 0)
        .collect::<HashSet<_>>();
    if ids.len() > 500 {
        return Err("too many feed IDs".into());
    }
    batch_impl(db, p, ids.len() as u32, 0, false, Some(&ids))
}

fn batch_impl(
    db: &mut Connection,
    p: &Value,
    limit: u32,
    offset: u32,
    save: bool,
    ids: Option<&HashSet<i64>>,
) -> ResultCM {
    let tx = db.transaction()?;
    let mut counts = std::collections::BTreeMap::new();
    let mut reasons = std::collections::BTreeMap::new();
    let mut with_draft = 0;
    let mut seen = HashSet::new();
    let mut processed = 0;
    let mut more = false;
    let mut review = Vec::new();
    let mut ready = Vec::new();
    let mut existing_draft_review = 0;
    let mut resume_ready = 0;
    let mut resume_review = 0;
    let mut resume_sample = Vec::new();
    {
        let mut q=tx.prepare("SELECT rowid,payload FROM feed WHERE done=0 AND CASE WHEN json_valid(payload) THEN json_extract(payload,'$.kind')='job' ELSE 1 END AND (?1 IS NULL OR rowid IN (SELECT value FROM json_each(?1))) ORDER BY pinned DESC,created DESC,rowid DESC LIMIT ?2 OFFSET ?3")?;
        let mut rows = q.query(params![
            ids.map(|v| json!(v).to_string()),
            limit + 1,
            offset
        ])?;
        while let Some(r) = rows.next()? {
            if processed == limit {
                more = true;
                break;
            }
            processed += 1;
            let id: i64 = r.get(0)?;
            let raw: String = r.get(1)?;
            let outcome = match serde_json::from_str::<Value>(&raw) {
                Err(_) => "invalid",
                Ok(j) => {
                    if j["body"].as_str().is_some_and(|x| !x.trim().is_empty()) {
                        with_draft += 1;
                    }
                    let url = j["url"]
                        .as_str()
                        .unwrap_or("")
                        .split(['?', '#'])
                        .next()
                        .unwrap_or("");
                    if ![
                        "https://www.zhipin.com/job_detail/",
                        "https://www.shixiseng.com/intern/inn_",
                    ]
                    .iter()
                    .any(|prefix| {
                        url.strip_prefix(prefix)
                            .is_some_and(|x| !x.is_empty() && !x.contains('/'))
                    }) {
                        "invalid_link"
                    } else if !seen.insert(url.to_owned()) {
                        "duplicate"
                    } else if j["source_detail_verified"] != true
                        && (j["partial"] == true || j["match_status"] == "review")
                    {
                        "incomplete"
                    } else if j["source_detail_verified"] != true && j["match_status"] == "rejected"
                    {
                        "rejected"
                    } else {
                        let result = matching::evaluate(&j, p);
                        match result["match_status"].as_str() {
                            Some("matched") => {
                                let mut reevaluated = j.clone();
                                reevaluated["partial"] = json!(false);
                                reevaluated["match_status"] = json!("matched");
                                let selected = super::resume_versions::select(&tx, &reevaluated)
                                    .unwrap_or_else(|_| json!({"status":"review"}));
                                if selected["status"] == "matched" {
                                    resume_ready += 1;
                                } else {
                                    resume_review += 1;
                                }
                                if resume_sample.len() < 5 {
                                    resume_sample.push(json!({"feed_id":id,"status":if selected["status"] == "matched" {"matched"} else {"review"},"version_id":selected["version_id"]}));
                                }
                                if ready.len() < 5 {
                                    ready.push(id)
                                }
                                if j["body"].as_str().is_some_and(|x| !x.trim().is_empty()) {
                                    if j["body"] != result["body"] {
                                        existing_draft_review += 1;
                                    }
                                    "existing"
                                } else if save {
                                    let body = result["body"]
                                        .as_str()
                                        .filter(|s| !s.is_empty())
                                        .ok_or("empty draft")?;
                                    tx.execute("UPDATE feed SET payload=json_set(payload,'$.body',?) WHERE rowid=? AND done=0",params![body,id])?;
                                    "saved"
                                } else {
                                    "would_create"
                                }
                            }
                            Some("rejected") => "rejected",
                            _ => {
                                let note = result["reason"].as_str().unwrap_or("");
                                for (key, markers) in [
                                    ("location", &["工作地点待核实"][..]),
                                    ("education", &["学历偏好", "学历及任职条件"]),
                                    ("graduation", &["毕业届别待核实"]),
                                    ("description", &["岗位正文不足", "正文不完整"]),
                                    ("role", &["具体方向待核实", "正文关联须人工确认"]),
                                ] {
                                    if markers.iter().any(|m| note.contains(m)) {
                                        *reasons.entry(key).or_insert(0u32) += 1;
                                    }
                                }
                                "verify"
                            }
                        }
                    }
                }
            };
            if matches!(
                outcome,
                "invalid" | "invalid_link" | "incomplete" | "verify"
            ) && review.len() < 5
            {
                review.push(id)
            }
            *counts.entry(outcome).or_insert(0u32) += 1;
        }
    }
    tx.commit()?;
    Ok(
        json!({"scope":if ids.is_some() {"live_scan_feed"} else {"local_feed"},"resume_ready":resume_ready,"attachment_verified":0,"resume_review":resume_review,"existing_draft_review":existing_draft_review,"requested_feed_ids":ids.map(|v|v.len()),"unavailable_feed_ids":ids.map(|v|v.len().saturating_sub(processed as usize)),"resume_sample":resume_sample,"review_reasons":reasons,"already_had_draft":with_draft,"processed":processed,"counts":counts,"review_sample":review,"matched_sample":ready,"next_offset":more.then_some(u64::from(offset)+u64::from(processed)),"sent":0,"dry_run":!save}),
    )
}

fn login_state(v: &Value, now: u64) -> Value {
    super::assistant::safe_login_state(v, now)
}
pub fn login() -> ResultCM {
    let mut out = json!({"source":"desktop_cache","ttl_s":180});
    for site in ["boss", "sxs"] {
        let v = std::fs::read(store::root().join(format!("{site}-login-state.json")))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or(Value::Null);
        out[site] = login_state(&v, store::now());
    }
    Ok(out)
}

fn patch(p: &mut Value, op: &str, input: &str) -> ResultCM {
    if !p.is_object() || !matches!(op, "edit" | "add-project") {
        return Err("unsupported profile patch".into());
    }
    let mut next = p.clone();
    let mut out = patch_checked(&mut next, op, input)?;
    let changed_fields = ["name", "education", "target", "city", "keywords", "facts"]
        .into_iter()
        .filter(|k| p[*k] != next[*k])
        .collect::<Vec<_>>();
    out["changed_fields"] = json!(changed_fields);
    out["changed"] = json!(!changed_fields.is_empty());
    if out["changed"] == true {
        *p = next;
    }
    Ok(out)
}

fn patch_checked(p: &mut Value, op: &str, input: &str) -> ResultCM {
    let mut changed = false;
    let mut facts = p["facts"].as_str().unwrap_or("").to_owned();
    let input = input.trim_start_matches('\u{feff}').trim();
    if input.is_empty() {
        return Err("empty input".into());
    }
    if op == "edit" {
        let v: Value = serde_json::from_str(input)?;
        let fields = v
            .as_object()
            .filter(|o| !o.is_empty())
            .ok_or("expected JSON object")?;
        for (k, v) in fields {
            if !matches!(
                k.as_str(),
                "name" | "education" | "target" | "city" | "keywords" | "facts"
            ) || !v.is_string()
            {
                return Err("unsupported field or value".into());
            }
            if k == "facts" {
                facts = v.as_str().unwrap().trim().to_owned()
            } else if p[k] != *v {
                p[k] = v.clone();
                changed = true
            }
        }
    } else {
        let line = input.split_whitespace().collect::<Vec<_>>().join(" ");
        if !facts.lines().any(|s| s.trim() == line) {
            if !facts.is_empty() {
                facts.push('\n')
            }
            facts.push_str(&line);
        }
    }
    if facts.chars().count() > 1500 {
        return Err("facts exceeds 1500 characters".into());
    }
    changed |= facts != p["facts"].as_str().unwrap_or("");
    p["facts"] = json!(facts);
    Ok(
        json!({"scope":"local_profile","changed":changed,"facts_chars":facts.chars().count(),"online_updated":false}),
    )
}
pub fn resume(args: &[String]) -> ResultCM {
    if args.len() != 2 || !matches!(args[0].as_str(), "edit" | "add-project") {
        return Err("cm resume edit PATCH.json | add-project PROJECT.txt".into());
    }
    let mut p = profile::read()?;
    if !p.is_object() {
        return Err("invalid profile".into());
    }
    // Read only a bounded UTF-8 document; never dump its contents in errors.
    const MAX_PATCH_BYTES: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    use std::io::Read;
    std::fs::File::open(super::resume_online::local_regular_file(std::path::Path::new(&args[1]))?)?
        .take(MAX_PATCH_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PATCH_BYTES {
        return Err("profile patch exceeds 64 KiB".into());
    }
    let input = String::from_utf8(bytes).map_err(|_| "profile patch must be UTF-8")?;
    let expected = p.clone();
    let out = patch(&mut p, &args[0], &input)?;
    if out["changed"] == true {
        profile::save_if_unchanged(&expected, &p)?
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_limits_preserves_and_repeats() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE feed(payload TEXT,created INTEGER DEFAULT 0,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0)").unwrap();
        let p = json!({"city":"成都","target":"AI 研发实习","keywords":"AI Agent","education":"本科 2027届","facts":"参与过软件项目"});
        let job = json!({"kind":"job","url":"https://www.zhipin.com/job_detail/test.html","title":"AI 智能体研发实习","location":"成都市高新区","education":"本科及以上","description":"参与项目中的功能迭代、接口维护、测试与文档编写，协助团队定位问题并进行技术评审。"});
        let mut old = job.clone();
        old["url"] = json!("https://www.zhipin.com/job_detail/b.html");
        old["body"] = json!("private");
        for v in [
            job.clone(),
            job,
            old,
            json!({"kind":"chat"}),
            json!({"kind":"job","partial":true,"url":"https://www.shixiseng.com/intern/inn_a"}),
        ] {
            db.execute("insert into feed(payload) values(?)", [v.to_string()])
                .unwrap();
        }
        db.execute("insert into feed(payload) values('bad')", [])
            .unwrap();
        let n = db.total_changes();
        let v = batch(&mut db, &p, 2, 0, false).unwrap();
        assert_eq!(v["next_offset"], 2);
        assert_eq!(v["counts"], json!({"invalid":1,"incomplete":1}));
        let v = batch(&mut db, &p, 50, 2, false).unwrap();
        assert_eq!(
            v["counts"],
            json!({"existing":1,"would_create":1,"duplicate":1})
        );
        assert!(!v.to_string().contains("private"));
        assert_eq!(db.total_changes(), n);
        assert_eq!(
            batch(&mut db, &p, 50, 0, true).unwrap()["counts"]["saved"],
            1
        );
        assert_eq!(
            batch(&mut db, &p, 50, 0, true).unwrap()["counts"]["existing"],
            2
        );
        assert_eq!(db.total_changes(), n + 1);
    }
    #[test]
    fn live_summary_is_scoped_to_exact_feed_ids() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE feed(payload TEXT,created INTEGER DEFAULT 0,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0)").unwrap();
        for n in 0..60 {
            let j = json!({"kind":"job","url":format!("https://www.zhipin.com/job_detail/test{n}.html"),"partial":true, "description":"PRIVATE".repeat(1000)});
            db.execute("INSERT INTO feed(payload) VALUES(?)", [j.to_string()])
                .unwrap();
        }
        let ids = (1..=50).collect::<Vec<i64>>();
        let changes = db.total_changes();
        let v = batch_ids(&mut db, &json!({}), &ids).unwrap();
        assert_eq!(v["scope"], "live_scan_feed");
        assert_eq!(v["processed"], 50);
        assert_eq!(v["counts"]["incomplete"], 50);
        assert!(v.to_string().len() < 1000);
        assert!(!v.to_string().contains("PRIVATE"));
        assert_eq!(v["review_sample"], json!([50, 49, 48, 47, 46]));
        assert_eq!(db.total_changes(), changes);
        assert_eq!(batch_ids(&mut db, &json!({}), &[]).unwrap()["processed"], 0);
    }
    #[test]
    fn profile_update_rechecks_only_verified_detail() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE feed(payload TEXT,created INTEGER DEFAULT 0,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0)").unwrap();
        let p = json!({"city":"成都","target":"AI 研发实习","keywords":"AI Agent","education":"本科 2028届","facts":"参与软件项目"});
        let mut j = json!({"kind":"job","url":"https://www.zhipin.com/job_detail/verified.html","title":"AI 智能体研发实习","location":"成都","education":"本科及以上","description":"参与项目功能迭代、接口维护、测试与文档编写，协助团队定位问题并进行技术评审。","source_detail_verified":true,"partial":true,"match_status":"review"});
        db.execute("insert into feed(payload) values(?)", [j.to_string()])
            .unwrap();
        j["url"] = json!("https://www.zhipin.com/job_detail/legacy.html");
        j["source_detail_verified"] = json!(false);
        db.execute("insert into feed(payload) values(?)", [j.to_string()])
            .unwrap();
        let changes = db.total_changes();
        let out = batch(&mut db, &p, 50, 0, false).unwrap();
        assert_eq!(out["counts"], json!({"incomplete":1,"would_create":1}));
        assert_eq!(db.total_changes(), changes);
    }
    #[test]
    fn checkpoint_partial_results_union_and_bound() {
        let s = json!({"state":"interrupted","result":{"feed_ids":[3,4,null]}});
        let c = json!({"feed_ids":[1,2,3,-1,0],"seen_urls":["PRIVATE"]});
        assert_eq!(result_ids(&s, &c), Some(vec![1, 2, 3, 4]));
        assert_eq!(result_ids(&json!({}), &Value::Null), None);
    }
    #[test]
    fn removed_or_done_feed_is_not_counted_as_processed() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE feed(payload TEXT,created INTEGER DEFAULT 0,pinned INTEGER DEFAULT 0,done INTEGER DEFAULT 0)").unwrap();
        let row = json!({"kind":"job","partial":true,"url":"https://www.zhipin.com/job_detail/demo.html"});
        db.execute("insert into feed(payload) values(?)", [row.to_string()])
            .unwrap();
        db.execute(
            "insert into feed(payload,done) values(?,1)",
            [row.to_string()],
        )
        .unwrap();
        let v = batch_ids(&mut db, &json!({}), &[1, 2, 3]).unwrap();
        assert_eq!(v["requested_feed_ids"], 3);
        assert_eq!(v["processed"], 1);
        assert_eq!(v["unavailable_feed_ids"], 2);
        assert_eq!(v["attachment_verified"], 0);
    }
    #[test]
    fn stale_is_unknown() {
        let v = json!({"state":"authenticated","at":10});
        assert_eq!(login_state(&v, 11)["state"], "authenticated");
        for t in [0, 191] {
            assert_eq!(login_state(&v, t)["state"], "unknown")
        }
    }
    #[test]
    fn blocking_login_state_persists_and_future_is_unknown() {
        for st in ["guest", "verification", "verification_possible"] {
            let v = json!({"state":st,"at":10});
            assert_eq!(login_state(&v, 10000)["state"], st);
            assert_eq!(login_state(&v, 1)["state"], "unknown");
        }
    }
    #[test]
    fn invalid_patch_does_not_mutate_profile_and_only_reports_field_names() {
        let mut v = json!({"education":"本科","facts":"PRIVATE ORIGINAL"});
        let old = v.clone();
        assert!(patch(
            &mut v,
            "edit",
            r#"{"education":"硕士","unsupported":"PRIVATE"}"#
        )
        .is_err());
        assert_eq!(v, old);
        let changed = patch(
            &mut v,
            "edit",
            r#"{"education":"硕士","facts":"PRIVATE NEW"}"#,
        )
        .unwrap();
        assert_eq!(changed["changed_fields"], json!(["education", "facts"]));
        assert!(!changed.to_string().contains("PRIVATE"));
    }
    #[test]
    fn local_patch_only() {
        let mut p = json!({"greet":false,"facts":"A"});
        assert!(patch(&mut p, "edit", r#"{"greet":true}"#).is_err());
        patch(&mut p, "edit", r#"{"education":"本科"}"#).unwrap();
        patch(&mut p, "add-project", "B\nC").unwrap();
        assert_eq!(
            patch(&mut p, "add-project", "B C").unwrap()["changed"],
            false
        );
        assert_eq!(
            p,
            json!({"greet":false,"facts":"A\nB C","education":"本科"})
        );
    }
}


#[cfg(test)]
#[test]
fn name_patch_is_not_silently_lost(){
    let mut p=serde_json::json!({"name":"","education":"example","target":"Agent","city":"成都","keywords":"Agent","facts":""});
    let r=patch(&mut p,"edit",r#"{"name":"合成姓名"}"#).unwrap();
    assert_eq!(r["changed_fields"],serde_json::json!(["name"]));
    assert_eq!(p["name"],"合成姓名");
    assert_eq!(p["target"],"Agent");
}
