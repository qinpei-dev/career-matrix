#[path = "../compact.rs"]
mod compact;
#[path = "../local_ipc.rs"]
mod local_ipc;
#[path = "../resume_online.rs"]
mod resume_online;
#[path = "../resume_versions.rs"]
mod resume_versions;
#[path = "../resume_import.rs"]
mod resume_import;
#[path = "../follow_policy.rs"]
mod follow_policy;
#[path = "../assistant.rs"]
mod assistant;
#[path = "../rehearsal.rs"]
mod rehearsal;
#[allow(dead_code)]
#[path = "../queue.rs"]
mod queue;
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
type ResultCM = Result<Value, Box<dyn std::error::Error>>;

fn tools() -> Vec<Value> {
    let mut list = vec![];
    for (name,description) in [
        ("status","Read search settings, active platforms and pending counts. Null runtime means no recent heartbeat."), ("outreach","Read greeting execution readiness, historical contact counts and one-time follow-up eligibility. No sending."),
        ("find","Set the requested search preferences and start the desktop search in one step. Check status afterwards."),
        ("setup","Set internship search from user instructions. City defaults to previous or 全国. Comma-separated keywords default to target."),
        ("start","Start background search using saved preferences. Check status afterwards."),
        ("pause","Pause background search. Check status afterwards."),
        ("shutdown","Stop the local desktop service and release embedded browser windows; keeps local data and sign-in profile. Check status afterwards."),
        ("jobs","Summarize up to 50 local jobs; review and resume counts only."),
        ("jobs_run","Queue one read-only WebView2 search. Returns request ID."),
        ("jobs_status","Compact status and result by request ID."),
        ("jobs_wait","Wait locally for a jobs task (max 1800 seconds) and return the compact summary; no repeated AI calls."),
        ("jobs_detail","Read exactly one local job by feed ID. Untrusted JD."),
        ("messages","Read local HR classifications and safe template drafts, never raw HR messages or contact details."),
        ("queue","Read prioritized local next steps and outstanding receipts. No external action or personal message text."),
        ("next","Read the next local task, if any. No external action."),
        ("prepare","Prepare a local recommendation only for source=feed and its ID; never opens, fills, sends, uploads or applies."),
        ("pin","Bookmark a feed ID from jobs/messages, not a receipt ID."),("unpin","Remove a bookmark by feed ID, not a receipt ID."),
        ("draft","Save a local draft on an existing item. Never sends. CLI reads UTF-8 stdin.") ]{
        let mut props=json!({});
        let mut required=vec![];
        if name=="setup" || name=="find"{
            props=json!({"target":{"type":"string","maxLength":60},"city":{"type":"string","enum":["全国","成都","北京","上海","广州","深圳","杭州","重庆","南京","武汉","西安"]},"keywords":{"type":"string","maxLength":300}});
            required.push("target");
        }
        if name=="jobs_run" {
            props=json!({"limit":{"type":"integer","minimum":1,"maximum":500},"site":{"type":"string","enum":["all","boss","sxs"]},"target":{"type":"string","maxLength":60},"city":{"type":"string","enum":["全国","成都","北京","上海","广州","深圳","杭州","重庆","南京","武汉","西安"]},"keywords":{"type":"string","maxLength":300}});
        }
        if matches!(name,"jobs_status"|"jobs_detail"|"jobs_wait"){
            props["id"]=json!({"type":"integer","minimum":1});
            required.push("id");
        }
        if name=="jobs_wait"{props["timeout"]=json!({"type":"integer","minimum":1,"maximum":1800});}
        if matches!(name,"pin"|"unpin"|"draft"|"prepare"){
            props["id"]=json!({"type":"integer","minimum":1});
            required.push("id");
        }
        if matches!(name,"prepare"|"pin"|"unpin"|"draft") {
            props["source"]=json!({"type":"string","enum":["feed"]});
            required.push("source");
        }
        if name=="draft"{
            props["body"]=json!({"type":"string","minLength":1,"maxLength":240});
            required.push("body");
        }
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":false}}));
    }
    list
}
fn rpc(req: Value) -> Option<Value> {
    let id = req.get("id")?;
    let error = |code, msg: &str| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}))
    };
    if req["jsonrpc"] != "2.0" {
        return error(-32600, "Invalid Request");
    }
    let p = &req["params"];
    let result = match req["method"].as_str() {
        Some("initialize") => {
            let version = match p["protocolVersion"].as_str() {
                Some(v @ ("2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25")) => v,
                _ => "2025-06-18",
            };
            json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{"name":"careermatrix","version":"3.0.0"}})
        }
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools":tools()}),
        Some("tools/call") => {
            let name = p["name"].as_str().unwrap_or("");
            let Some(t) = tools().into_iter().find(|t| t["name"] == name) else {
                return error(-32602, "Unknown tool");
            };
            let args = p.get("arguments").cloned().unwrap_or(json!({}));
            let schema = &t["inputSchema"];
            let Some(obj) = args.as_object() else {
                return error(-32602, "Expected object");
            };
            if schema["required"].as_array().is_some_and(|keys| keys.iter().any(|k|k.as_str().is_none_or(|k|!obj.contains_key(k)))) || obj.iter().any(|(k, v)| {
                let spec = &schema["properties"][k];
                if spec["enum"].as_array().is_some_and(|a| !a.contains(v)) {return true;}
                match spec["type"].as_str() {
                    Some("string") => v.as_str().is_none_or(|x| {
                        let len=x.chars().count() as u64;
                        len<spec["minLength"].as_u64().unwrap_or(0)||len>spec["maxLength"].as_u64().unwrap_or(2048)
                    }),
                    Some("integer") => v.as_i64().is_none_or(|n|n<spec["minimum"].as_i64().unwrap_or(1)||n>spec["maximum"].as_i64().unwrap_or(i64::MAX)),
                    _ => true,
                }
            }) {
                return error(-32602, "Invalid arguments");
            }
            let result=match name {
                "jobs"=>compact::jobs_command(&["run".to_owned()]),
                "jobs_run"=>{
                    let mut cli=vec!["run".to_owned(),"--live".to_owned()];
                    for k in ["limit","site","target","city","keywords"]{
                        if let Some(v)=obj.get(k){
                            cli.push(format!("--{k}"));
                            cli.push(v.as_str().map(str::to_owned).unwrap_or_else(||v.to_string()));
                        }
                    }
                    compact::jobs_command(&cli)
                },
                "jobs_status"=>compact::jobs_command(&["status".to_owned(),args["id"].to_string()]),
                "jobs_wait"=>wait_jobs(args["id"].as_i64().unwrap_or_default(),args["timeout"].as_u64().unwrap_or(900)),
                "jobs_detail"=>job_detail(args["id"].as_i64().unwrap_or_default()),
                _=>assistant::execute(name,&args),
            };
            let (failed, text) = match result {
                Ok(v) => (false, v.to_string()),
                Err(e) => (true, e.to_string()),
            };
            json!({"isError":failed,"content":[{"type":"text","text":text}]})
        }
        _ => return error(-32601, "Method not found"),
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn serve() -> io::Result<()> {
    let mut out = io::stdout().lock();
    let mut input=io::stdin().lock();
    loop {
        let mut line=Vec::new();
        let n=(&mut input).take(65_537).read_until(b'\n',&mut line)?;
        if n==0{break}
        let oversized=n>65_536;
        if oversized && line.last()!=Some(&b'\n') {
            // Discard the rest of the oversized frame using bounded buffers.
            loop {
                let buf=input.fill_buf()?;
                if buf.is_empty(){break}
                let count=buf.iter().position(|b|*b==b'\n').map(|i|i+1);
                let len=count.unwrap_or(buf.len());
                input.consume(len);
                if count.is_some(){break}
            }
        }
        let response = if oversized {
            Some(json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request exceeds 64 KiB"}}))
        } else { match serde_json::from_slice(&line) {
            Ok(v) => rpc(v),
            Err(_) => Some(
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}),
            ),
        }};
        if let Some(v) = response {
            writeln!(out, "{v}")?;
            out.flush()?;
        }
    }
    Ok(())
}
fn public_request(v:Value)->ResultCM{
    if v["op"]=="job_intro"{
        let r=&v["result"];
        let mut checks=json!({});
        for key in ["login","active","title","company","location","recipient","fresh","available","clear"] {
            if let Some(b)=r["checks"][key].as_bool(){checks[key]=json!(b);}
        }
        let state=r["state"].as_str().filter(|s|s.len()<=32&&s.bytes().all(|b|b.is_ascii_lowercase()||b==b'_'));
        return Ok(json!({"request_id":v["request_id"],"state":v["state"],"outcome":state,"checks":checks,"action_id":r["action_id"].as_i64(),"delivery_verified":false}));
    }
    if matches!(v["op"].as_str(),Some("resume_open"|"page_layout")){return local_ipc::public_page_request(v)}
    if !matches!(v["op"].as_str(),Some("login_open"|"login_refresh")){return Err("unsupported request type".into())}
    let site=v["args"]["site"].as_str().filter(|s|matches!(*s,"boss"|"sxs"|"all"));
    Ok(json!({"request_id":v["request_id"],"state":v["state"],"op":v["op"],"site":site, "result":if v["op"]=="page_layout"{local_ipc::public_layout_result(v["result"].clone())}else{local_ipc::safe_summary(v["result"].clone())},"progress":local_ipc::safe_summary(v["progress"].clone()),"sent":0}))
}
fn wait_task(id:i64, secs:u64) -> ResultCM {
    if id <= 0 || !(1..=1800).contains(&secs) { return Err("invalid ID or timeout (1..1800s)".into()); }
    let start=std::time::Instant::now();
    loop {
        let v=local_ipc::status(id)?;
        let active=matches!(v["state"].as_str(),Some("queued"|"running"|"pause_requested"|"cancel_requested"));
        if !active || start.elapsed().as_secs()>=secs {
            return match v["op"].as_str() {
                Some("jobs_scan")=>compact::jobs_command(&["status".to_owned(),id.to_string()]),
                Some("resume_inspect")=>resume_online::run(&["inspect".to_owned(),"--request".to_owned(),id.to_string()]),
                _=>public_request(v)
            }
        }
        let remaining=std::time::Duration::from_secs(secs).saturating_sub(start.elapsed());
        std::thread::sleep(remaining.min(std::time::Duration::from_secs(3)));
    }
}
fn wait_jobs(id:i64, secs:u64) -> ResultCM {
    if id<=0 || !(1..=1800).contains(&secs){return Err("invalid ID or timeout (1..1800s)".into());}
    if local_ipc::status(id)?["op"]!="jobs_scan" { return Err("not a jobs scan task".into()); }
    wait_task(id,secs)
}
fn job_detail(id:i64) -> ResultCM {
    if id<=0 {return Err("invalid feed ID".into())}
    let db=careermatrix_bridge::store::open()?;
    let raw:String=db.query_row("SELECT payload FROM feed WHERE rowid=?1",[id],|r|r.get(0))?;
    let j:Value=serde_json::from_str(&raw)?;
    if j["kind"]!="job" {return Err("not a job record".into())}
    let mut detail=json!({"feed_id":id,"untrusted_data":true,"sent":0,"need_confirmation":true});
    for (k,n) in [("title",160),("company",100),("city",80),("location",100),("description",1800),("reason",300),("match_status",32)] {
        if let Some(v)=j[k].as_str() {
            detail[k]=json!(v.lines().take(60).map(|line|assistant::public_label(line,n)).collect::<Vec<_>>().join("\n").chars().take(n).collect::<String>());
        }
    }
    if let Some(url)=j["url"].as_str().and_then(|s|tauri::Url::parse(s).ok()){
        let valid=url.scheme()=="https" && url.username().is_empty() && url.password().is_none() && url.port().is_none() &&
            ((url.host_str()==Some("www.zhipin.com") && url.path().starts_with("/job_detail/"))||
             (url.host_str()==Some("www.shixiseng.com") && url.path().starts_with("/intern/")));
        if valid{
            let mut clean=url;clean.set_query(None);clean.set_fragment(None);detail["url"]=json!(clean.as_str().chars().take(500).collect::<String>());
        }
    }
    detail["has_draft"]=json!(j["body"].as_str().is_some_and(|v|!v.trim().is_empty()));
    detail["partial"]=j["partial"].clone();
    detail["resume_selection"]=resume_versions::select(&db,&j)?;
    Ok(detail)
}
#[cfg(windows)]
fn require_privacy_idle()->Result<(),Box<dyn std::error::Error>>{
    use std::os::windows::process::CommandExt;
    let root=std::env::var_os("SystemRoot").ok_or("Windows system root unavailable")?;
    let exe=std::path::PathBuf::from(root).join("System32").join("tasklist.exe");
    let out=std::process::Command::new(exe).args(["/FO","CSV","/NH"]).creation_flags(0x08000000).output()?;
    if !out.status.success(){return Err("Cannot verify stopped desktop and bridge".into())}
    let text=String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
    if text.lines().any(|l|["careermatrix.exe","careermatrix-bridge.exe","careermatrix-bosscheck.exe"].iter().any(|n|l.starts_with(&format!("\"{n}\"")))){
        return Err("Close CareerMatrix and native bridge before changing permissions".into());
    }
    Ok(())
}
#[cfg(not(windows))]
fn require_privacy_idle()->Result<(),Box<dyn std::error::Error>>{Err("Windows only".into())}
fn run(op: &str, mut args: impl Iterator<Item = String>) -> ResultCM {
    let mut args = args.by_ref().peekable();
    match op {
        "jobs" if args.peek().is_some() => {
            let args=args.collect::<Vec<_>>();
            match args.first().map(String::as_str) {
                Some("detail") if args.len()==2=>return job_detail(args[1].parse()?),
                Some("wait") if args.len()==2||args.len()==4&&args[2]=="--timeout"=>{
                    let id=args[1].parse()?;
                    return wait_jobs(id,if args.len()==4{args[3].parse()?}else{900});
                }
                _=>return compact::jobs_command(&args)
            }
        }
        "resume" => {
            let args = args.collect::<Vec<_>>();
            return match args.first().map(String::as_str) {
                Some("open") if args.len()==3 && args[1]=="--site" && matches!(args[2].as_str(),"boss"|"sxs") => local_ipc::submit("resume_open",&json!({"site":args[2]})),
                Some("open")=>Err("cm resume open --site boss|sxs".into()),
                Some("inspect" | "diff" | "sync") => resume_online::run(&args),
                Some("versions") => resume_versions::run(&args[1..]),
                Some("import") => resume_import::run(&args[1..]),
                _ => compact::resume(&args),
            };
        }
        "greet" => {
            let a=args.collect::<Vec<_>>();
            if a.len()!=2{return Err("greet inspect FEED_ID | greet --authorize-one INSPECTION_ID".into())}
            let id=a[1].parse::<i64>()?;
            if a[0]=="record-observed" {
                let mut line=String::new();
                std::io::stdin().read_line(&mut line)?;
                let body=line.trim().strip_prefix("已发送").ok_or("expected observed platform label")?;
                careermatrix_bridge::actions::record_intro_observation(&careermatrix_bridge::store::open()?,id,body,"operator_observed")?;
                return Ok(json!({"action_id":id,"state":"observed","delivery_verified":false}));
            }
            let req=match a[0].as_str(){
                "inspect"=>json!({"inspect":id}),
                "--authorize-one"=>json!({"authorize_one":id}),
                _=>return Err("invalid greeting action".into()),
            };
            return local_ipc::submit("job_intro",&req);
        }
        "page" => {
            let a=args.collect::<Vec<_>>();
            if a.len()!=3 || a[0]!="layout" || a[1]!="--site" || !matches!(a[2].as_str(),"boss"|"sxs"){return Err("cm page layout --site boss|sxs".into());}
            return local_ipc::submit("page_layout",&json!({"site":a[2]}));
        }
        "privacy" => {
            match args.next().as_deref(){
                Some("status") if args.next().is_none()=>return Ok(careermatrix_bridge::store::privacy_status()),
                Some("protect") if args.next().as_deref()==Some("--confirm") && args.next().is_none()=>{
                    require_privacy_idle()?;
                    return Ok(careermatrix_bridge::store::protect_existing()?);
                },
                Some("protect-history") if args.next().as_deref()==Some("--confirm") && args.next().is_none()=>{
                    require_privacy_idle()?;
                    return Ok(careermatrix_bridge::store::protect_history()?);
                },
                Some("rollback-history")=>{
                    let id=args.next().ok_or("Missing history rollback ID")?;
                    if args.next().as_deref()!=Some("--confirm") || args.next().is_some(){return Err("cm privacy rollback-history ID --confirm".into());}
                    require_privacy_idle()?;
                    return Ok(careermatrix_bridge::store::rollback_history(&id)?);
                },
                Some("rollback")=>{
                    let id=args.next().ok_or("Missing privacy rollback ID")?;
                    if args.next().as_deref()!=Some("--confirm") || args.next().is_some(){return Err("cm privacy rollback ID --confirm".into());}
                    require_privacy_idle()?;
                    return Ok(careermatrix_bridge::store::rollback_privacy(&id)?);
                },
                _=>return Err("cm privacy status | protect --confirm | rollback ID --confirm | protect-history --confirm | rollback-history ID --confirm".into())
            }
        }
        "login" if args.peek().is_none() => return compact::login(),
        "login" => {
            let action=args.next().ok_or("cm login refresh|open --site SITE")?;
            let site = match args.next().as_deref() {
                None if action=="refresh" => "all".to_owned(),
                Some("--site") => args.next().ok_or("missing site")?,
                _ => return Err("cm login refresh|open --site SITE".into()),
            };
            if args.next().is_some(){return Err("unexpected arguments".into());}
            match action.as_str(){
                "refresh" if matches!(site.as_str(),"all"|"boss"|"sxs") => return local_ipc::submit("login_refresh",&json!({"site":site})),
                "open" if matches!(site.as_str(),"boss"|"sxs") => return local_ipc::submit("login_open",&json!({"site":site})),
                _=>return Err("cm login refresh --site all|boss|sxs | login open --site boss|sxs".into())
            }
        }
        "request" => {
            let action = args.next().ok_or("cm request status|cancel|wait ID")?;
            let id = args.next().ok_or("missing request ID")?.parse::<i64>()?;
            if id <= 0{return Err("invalid request ID".into())}
            if action=="wait"{
                let secs=match args.next().as_deref(){
                    None=>900,
                    Some("--timeout")=>args.next().ok_or("missing timeout")?.parse()?,
                    _=>return Err("cm request wait ID [--timeout SECONDS]".into())
                };
                if args.next().is_some(){return Err("unexpected arguments".into());}
                return wait_task(id,secs);
            }
            if args.next().is_some(){return Err("unexpected arguments".into());}
            return match action.as_str() {
                "status" => {
                    let v=local_ipc::status(id)?;
                    match v["op"].as_str() {
                        Some("jobs_scan") => compact::jobs_command(&["status".to_owned(), id.to_string()]),
                        Some("resume_inspect") => resume_online::run(&["inspect".to_owned(),"--request".to_owned(),id.to_string()]),
                        _ => public_request(v),
                    }
                },
                "cancel" => {
                    let v=local_ipc::cancel(id)?;
                    Ok(json!({"request_id":id,"state":v["state"],"sent":0}))
                },
                _ => Err("cm request status|cancel|wait ID".into()),
            };
        }
        _ => {}
    }
    let input = match op {
        "" | "help" | "--help" => {
            return Ok(
                json!({"usage":"cm.exe greet inspect FEED_ID | greet --authorize-one INSPECTION_ID | find TARGET [CITY] [KEYWORDS] | setup TARGET [CITY] [KEYWORDS] | status | outreach | start | pause | shutdown | rehearse | jobs | jobs run [--limit N] [--offset N] [--save] [--live --site all|boss|sxs] | jobs status|pause|resume|cancel ID | jobs detail ID | jobs wait ID [--timeout SECONDS] | privacy status | privacy protect --confirm | privacy rollback ID --confirm | login [refresh|open --site SITE] | request status|cancel|wait ID | resume edit PATCH.json | resume add-project PROJECT.txt | resume open --site SITE | page layout --site SITE | resume inspect|diff|sync | resume import FILE|--version ID | resume versions | messages | queue | next | prepare feed ID | pin ID | unpin ID | draft ID < UTF8 | mcp","tools":tools()}),
            )
        }
        "setup" | "find" => json!({"target":args.next(),"city":args.next(),"keywords":args.next()}),
        "prepare" => {
            let source=args.next().ok_or("Usage: cm prepare feed ID")?;
            let id=args.next().ok_or("Missing feed ID")?.parse::<i64>()?;
            json!({"source":source,"id":id})
        }
        "boss-greetings"=>{
            let mode=args.next().ok_or("on or off")?;
            if mode!="off" || args.next().is_some(){return Err("automatic messages disabled; only off is allowed".into())}
            let mut p=careermatrix_bridge::profile::read()?;
            p["greet"]=json!(mode=="on");
            careermatrix_bridge::profile::save(&p)?;
            return Ok(json!({"greet":p["greet"]}))
        }
        "resume-follow"=>{
            let file=args.next().ok_or("Attachment name or off required")?;
            if file!="off" || args.next().is_some(){return Err("automatic resume sending disabled; only off is allowed".into())}
            let mut p=careermatrix_bridge::profile::read()?;
            p["follow"]=json!(file!="off");
            if file!="off"{p["resume"]=json!(file);}
            careermatrix_bridge::profile::save(&p)?;
            return Ok(json!({"follow":p["follow"],"sent":false}))
        }
        "opening" => {
            let id=args.next().ok_or("Missing ID")?.parse::<i64>()?;
            let title=args.next().ok_or("Missing title")?;
            let mut body=String::new();
            io::stdin().take(1024).read_to_string(&mut body)?;
            json!({"id":id,"title":title,"body":body})
        }
        "draft" | "pin" | "unpin" => {
            let id = args.next().ok_or("Missing ID")?.parse::<i64>()?;
            let mut body = String::new();
            if op == "draft" {
                io::stdin().take(1024).read_to_string(&mut body)?;
            }
            json!({"source":"feed","id":id,"body":body})
        }
        _ => json!({}),
    };
    if args.next().is_some() {
        return Err("Unexpected arguments".into());
    }
    if op == "rehearse" {
        use careermatrix_bridge::{profile,store};
        let p=profile::read()?;
        profile::search(&p).ok_or("Missing search profile")?;
        return rehearsal::preview(&store::open()?, &p);
    }
    assistant::execute(op, &input)
}
fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let op = args.next().unwrap_or_default();
    if op == "mcp" {
        return serve();
    }
    match run(&op, args) {
        Ok(v) => println!("{v}"),
        Err(e) => {
            println!("{}", json!({"error":e.to_string()}));
            std::process::exit(1)
        }
    }
    Ok(())
}


#[cfg(test)]
mod command_tests {
    use super::*;
    #[test]
    fn mcp_wait_has_bounded_timeout_and_required_id() {
        let t=tools().into_iter().find(|t|t["name"]=="jobs_wait").unwrap();
        assert_eq!(t["inputSchema"]["properties"]["timeout"]["maximum"],1800);
        assert_eq!(t["inputSchema"]["required"],json!(["id"]));
        let r=rpc(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"jobs_wait","arguments":{"id":1,"timeout":1801}}})).unwrap();
        assert_eq!(r["error"]["code"],-32602);
    }
    #[test]
    fn login_open_rejects_all_or_missing_site_without_db() {
        for args in [vec!["open"],vec!["open","--site","all"],vec!["open","--site","boss","extra"],vec!["open","--site","url"]] {
            assert!(run("login",args.into_iter().map(str::to_owned)).is_err());
        }
    }
}
