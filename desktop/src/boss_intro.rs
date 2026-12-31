const INTRO_SCRIPT: &str = include_str!("boss_intro.js");

fn intro_eval(w: &WebviewWindow, req: &Value) -> R<Value> {
    let code = format!("(()=>{{{CHAT_READER}\n{INTRO_SCRIPT}\nreturn cmJobIntro({req});}})()");
    evaluate(w, code)
}

fn intro_target(id: i64) -> R<Value> {
    let db = store::open().map_err(|_| "storage")?;
    let raw: String = db
        .query_row(
            "SELECT payload FROM feed WHERE rowid=? AND done=0",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| "missing_job")?;
    let j: Value = serde_json::from_str(&raw).map_err(|_| "invalid_job")?;
    let url = j["url"]
        .as_str()
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
    let key = url
        .strip_prefix("https://www.zhipin.com/job_detail/")
        .and_then(|s| s.strip_suffix(".html"))
        .filter(|s| {
            s.len() >= 8
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_~".contains(&b))
        })
        .ok_or("invalid_url")?;
    let title = j["title"]
        .as_str()
        .filter(|s| s.contains("实习") && s.len() < 300)
        .ok_or("invalid_title")?;
    let company = j["company"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() < 240)
        .ok_or("invalid_company")?;
    if j["kind"] != "job" || j["description"].as_str().unwrap_or("").chars().count() < 30 {
        return Err("insufficient_detail".into());
    }
    let tracking = engine::tracking_index();
    if !tracking["contacts"][key].is_null()
        || tracking["contacts"].as_object().is_some_and(|m| {
            m.values().any(|v| {
                v["title"]
                    .as_str()
                    .is_some_and(|x| x.contains(company) && x.contains(title))
            })
        })
    {
        return Err("already_contacted".into());
    }
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE json_extract(event,'$.expected.url')=?)",[url],|r|r.get(0)).map_err(|_|"history_unknown")?;
    if exists {
        return Err("already_reserved".into());
    }
    Ok(
        json!({"site":"boss","phase":"preview","url":url,"title":title,"company":company,"feed_id":id}),
    )
}

pub fn job_intro(app: &AppHandle, args: &Value, epoch: u64) -> R<Value> {
    let result = job_intro_inner(app, args, epoch);
    Ok(result.unwrap_or_else(|e|json!({"state":match e.as_str(){
        "already_contacted"|"already_reserved"|"rate_limited"|"account_open"|"invalid_title"|"invalid_url"|"insufficient_detail"|"expired"|"changed"|"missing_job"=>e.as_str(),
        _=>"unavailable"} })))
}

fn job_intro_inner(app: &AppHandle, args: &Value, epoch: u64) -> R<Value> {
    let gates = app.state::<engine::PageOperations>();
    let _guard = engine::enter_platform(app, &gates)?;
    let valid = || -> R<()> {
        let shared = app.state::<Shared>();
        let s = shared.lock().unwrap().clone();
        if s.stopping
            || s.epoch != epoch
            || s.enabled.contains(&true)
            || s.source != "desktop"
            || s.ipc_task.is_none_or(crate::local_ipc::interrupted)
        {
            return Err("cancelled".into());
        }
        Ok(())
    };
    valid()?;
    if let Some(id) = args["inspect"].as_i64() {
        if app.get_webview_window("boss-account").is_some() {
            return Err("account_open".into());
        }
        let req = intro_target(id)?;
        let _lease = store::acquire("boss").ok_or("rate_limited")?;
        let w = engine::view(
            app,
            0,
            req["url"].as_str().ok_or("invalid_url")?,
            true,
            "account",
            None,
        )?;
        let mut last = Value::Null;
        for _ in 0..12 {
            std::thread::sleep(Duration::from_millis(650));
            valid()?;
            if let Ok(v) = intro_eval(&w, &req) {
                if v["state"] == "ready" {
                    return Ok(
                        json!({"state":"ready","checks":v["checks"],"binding":v["binding"],"feed_id":id,"at":store::now()}),
                    );
                }
                last = v;
            }
        }
        return Ok(json!({"state":"blocked","checks":last["checks"]}));
    }
    let prior = crate::local_ipc::status(args["authorize_one"].as_i64().ok_or("missing_job")?)
        .map_err(|_| "expired")?;
    let old = &prior["result"];
    if prior["op"] != "job_intro"
        || prior["state"] != "complete"
        || old["state"] != "ready"
        || store::now().saturating_sub(old["at"].as_u64().unwrap_or(0)) > 300
    {
        return Err("expired".into());
    }
    let mut req = intro_target(old["feed_id"].as_i64().ok_or("missing_job")?)?;
    let w = app.get_webview_window("boss-account").ok_or("changed")?;
    let view = intro_eval(&w, &req)?;
    if view["state"] != "ready" || view["binding"] != old["binding"] {
        return Err("changed".into());
    }
    let mut who = view["binding"].clone();
    who["name"] = who["recruiter"].clone();
    who["incoming"] = json!("");
    who["canAuto"] = json!(true);
    who["site"] = json!("boss");
    let event = json!({"expected":who,"kind":"greeting","mode":"limited_greeting","body":"平台默认招呼（正文待核实）","slot":0,"sent":false});
    valid()?;
    let Ok(id) = actions::reserve(&event, store::now()) else {
        return Ok(json!({"state":"history_or_interval"}));
    };
    req["binding"] = view["binding"].clone();
    req["phase"] = json!("open_once");
    req["reservation"] = json!(id);
    req["deadline"] = json!((store::now() + 5) * 1000);
    let pending = json!({"state":"unverified","action_id":id});
    if valid().is_err() || !intro_eval(&w, &req).is_ok_and(|v| v["state"] == "attempted") {
        return Ok(pending);
    }
    // BOSS may post the configured greeting immediately. Never send a second
    // message, including when the dialog is empty or still loading.
    req["phase"]=json!("receipt");
    for _ in 0..7 {
        std::thread::sleep(Duration::from_millis(550));
        if valid().is_err(){break;}
        let Ok(v)=intro_eval(&w,&req) else{break};
        if v["state"]=="observed" {
            if let Some(body)=v["body"].as_str(){
                if let Ok(db)=store::open(){
                    if actions::record_intro_observation(&db,id,body,"platform_label").is_ok(){
                        return Ok(json!({"state":"observed","action_id":id}));
                    }
                }
            }
            break;
        }
    }
    Ok(json!({"state":"check_platform","action_id":id}))
}
