use careermatrix_bridge::{profile, store};
use serde_json::{json, Value};
use rusqlite::OptionalExtension;

pub(crate) fn public_label(raw:&str, max:usize)->String {
    // No links, email addresses, or suspicious long digit-bearing tokens.
    // Titles are data, not instructions; never return raw descriptions.
    if ["微信号","微信：","微信:","加微信","联系方式","联系电话","手机号","qq号","vx:","vx："].iter().any(|mark|raw.to_lowercase().contains(mark)){
        return "[含联系方式，查看本地工作台]".into();
    }
    let text=raw.split_whitespace().map(|part|{
        if part.contains(['@','＠'])||part.to_ascii_lowercase().contains("http")||part.to_ascii_lowercase().contains("www.")
            ||part.chars().filter(|x|x.is_numeric()).count()>=7 {"[已隐藏]"} else {part}
    }).collect::<Vec<_>>().join(" ");
    if text.chars().filter(|c|c.is_numeric()).count()>=7{
        return "[含疑似联系方式，查看本地工作台]".into();
    }
    text.chars().filter(|c|!c.is_control()).take(max).collect()
}
fn heartbeat_ttl(runtime:&Value)->u64 {
    runtime["heartbeat_interval_s"].as_u64().map(|n|n.saturating_mul(2).clamp(8,120)).unwrap_or(8)
}
#[cfg(windows)]
fn runtime_process_is_current(pid:u64)->bool {
    use std::ffi::c_void;
    #[link(name="kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access:u32, inherit:i32, pid:u32)->*mut c_void;
        fn GetExitCodeProcess(process:*mut c_void, exit_code:*mut u32)->i32;
        fn QueryFullProcessImageNameW(process:*mut c_void, flags:u32, out:*mut u16, len:*mut u32)->i32;
        fn CloseHandle(handle:*mut c_void)->i32;
    }
    let Ok(pid)=u32::try_from(pid) else{return false};
    let Ok(exe)=std::env::current_exe() else{return false};
    let expected=exe.with_file_name(if exe.file_stem().is_some_and(|x|x=="cm-boss-check") {"CareerMatrix-BossCheck.exe"} else {"CareerMatrix.exe"}).to_string_lossy().into_owned();
    unsafe {
        let h=OpenProcess(0x1000,0,pid);
        if h.is_null(){return false;}
        let mut code=0u32;
        let mut buf=vec![0u16;32768];
        let mut len=buf.len() as u32;
        let alive=GetExitCodeProcess(h,&mut code)!=0 && code==259
            && QueryFullProcessImageNameW(h,0,buf.as_mut_ptr(),&mut len)!=0
            && String::from_utf16_lossy(&buf[..len as usize]).eq_ignore_ascii_case(&expected);
        CloseHandle(h);
        alive
    }
}
#[cfg(not(windows))]
fn runtime_process_is_current(_pid:u64)->bool {true}
pub(crate) fn safe_login_state(v:&Value,now:u64)->Value{
    let age=v["at"].as_u64().and_then(|t|now.checked_sub(t));
    let state=match (v["state"].as_str(),age){
        (Some("authenticated"),Some(n)) if n<=180=>"authenticated",
        (Some(s @ ("guest"|"verification"|"verification_possible")),Some(_))=>s,
        _=>"unknown"
    };
    json!({"state":state,"age_s":age,"blocked":matches!(state,"guest"|"verification"|"verification_possible")})
}
fn cache_login(site:&str)->Value{
    use std::io::Read;
    let v=std::fs::File::open(store::root().join(format!("{site}-login-state.json"))).ok().and_then(|f|{
        let mut b=Vec::new();f.take(4097).read_to_end(&mut b).ok()?;if b.len()>4096{return None;}serde_json::from_slice(&b).ok()
    }).unwrap_or(Value::Null);
    safe_login_state(&v,store::now())
}
fn fresh_runtime(db:&rusqlite::Connection, now:u64)->rusqlite::Result<Value> {
    let row:Option<(u64,String)>=db.query_row("SELECT updated,value FROM cm_runtime WHERE id=1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((updated,raw))=row else{return Ok(Value::Null)};
    if raw.len()>16384{return Ok(Value::Null)}
    let Ok(state)=serde_json::from_str::<Value>(&raw) else{return Ok(Value::Null)};
    let Some(age)=now.checked_sub(updated) else{return Ok(Value::Null)};
    if !state.is_object()||age>heartbeat_ttl(&state)||state["ipc_version"]!=crate::local_ipc::VERSION||
        !state["pid"].as_u64().is_some_and(|pid|pid>0&&runtime_process_is_current(pid)) {return Ok(Value::Null);}
    let mut out=json!({"heartbeat_age_s":age});
    for k in ["pid","ipc_version","next","round","heartbeat_interval_s","webview_count","account_windows","background_windows"]{
        if let Some(n)=state[k].as_u64(){out[k]=json!(n);}
    }
    for k in ["busy","stopping","main_open"]{if let Some(b)=state[k].as_bool(){out[k]=json!(b);}}
    if let Some(a)=state["enabled"].as_array().filter(|a|a.len()==2&&a.iter().all(Value::is_boolean)){out["enabled"]=json!(a);}
    if let Some(source)=state["source"].as_str().filter(|s|matches!(*s,"desktop"|"ego"|"edge"|"chrome"|"manual")){out["source"]=json!(source);}
    // Notes, internal instance identifiers and arbitrary fields are not
    // necessary for model status. The local GUI retains its own display.
    Ok(out)
}
pub(crate) fn outreach_summary(index: &Value, now:u64)->Value {
    let mut legacy=0usize;
    let mut eligible=0usize;
    if let Some(contacts)=index["contacts"].as_object(){
        for record in contacts.values(){
            if record["greeted"]==true {
                legacy+=1;
                // An old greeted flag has no platform receipt or fresh thread evidence.
                // Do not silently promote these records to authorized follow-up.
                if crate::follow_policy::evaluate(&json!({"legacy":true}),now)["eligible"]==true {eligible+=1;}
            }
        }
    }
    json!({"automatic_send":false,"desktop_limited_greetings":"opt_in_current_chat","state":"manual_or_limited_greeting","first_contact":"direct_click_may_send_default_message","legacy_contact_records":legacy,"verified_send_receipts":0,"followup":{"min_wait_hours":24,"max_per_recipient":1,"eligible":eligible,"state":"requires_verified_receipt_and_fresh_no_reply"},"sent":0})
}
fn read_outreach_summary()->Value{
    use std::io::Read;
    let v=std::fs::File::open(store::root().join("outreach-index.json")).ok().and_then(|f|{
        let mut b=Vec::new();f.take(2*1024*1024+1).read_to_end(&mut b).ok()?;if b.len()>2*1024*1024{return None;}serde_json::from_slice(&b).ok()
    }).unwrap_or(Value::Null);
    let mut result=outreach_summary(&v,store::now());
    if let Some((observed,pending))=store::open().ok().and_then(|db|
        db.query_row("SELECT count(*) FILTER(WHERE state='observed'),count(*) FILTER(WHERE state='pending')
            FROM contact_actions WHERE json_extract(event,'$.mode')='limited_greeting'",[],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?))).ok()){
        result["observed_on_page"]=json!(observed);
        result["unverified_attempts"]=json!(pending);
    }
    if !v["contacts"].is_object(){result["legacy_contact_records"]=Value::Null;}
    result
}
pub fn execute(op: &str, input: &Value) -> Result<Value, Box<dyn std::error::Error>> {
    if matches!(op,"prepare"|"pin"|"unpin"|"draft") && input["source"]!="feed" {
        return Err("请明确使用 feed 记录编号；回执编号属于独立命名空间".into());
    }
    if op=="outreach" { return Ok(read_outreach_summary()); }
    let db = store::open()?;
    match op {
        "start" | "pause" | "shutdown" => {
            if op == "start" && profile::search(&profile::read()?).is_none() {
                return Err("请先填写意向岗位或运行 cm.exe setup TARGET CITY".into());
            }
            let exe = std::env::current_exe()?.with_file_name("CareerMatrix.exe");
            std::process::Command::new(exe)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .arg(format!("--{op}"))
                .spawn()?;
            Ok(json!({"requested":op,"check":"status"}))
        }
        "find" => {
            let settings = execute("setup", input)?;
            let mut result = execute("start", &json!({}))?;
            result["search"] = settings["search"].clone();
            Ok(result)
        }
        "setup" => {
            let mut p = profile::read()?;
            p["target"] = input["target"].as_str().ok_or("Missing target")?.into();
            p["city"] = input["city"]
                .as_str()
                .or(p["city"].as_str())
                .unwrap_or("全国")
                .into();
            p["keywords"] = input["keywords"].as_str().unwrap_or("").into();
            profile::save(&p)?;
            Ok(json!({"configured":true,"search":profile::search(&profile::read()?)}))
        }
        "status" => {
            let counts:(i64,i64)=db.query_row("SELECT count(*) FILTER(WHERE json_extract(payload,'$.kind')='job'),count(*) FILTER(WHERE json_extract(payload,'$.kind')='chat') FROM feed WHERE done=0",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
            let runtime=fresh_runtime(&db,store::now())?;
            let auth:Option<String>=db.query_row("SELECT note FROM log WHERE site='boss' AND note IN ('BOSS 登录状态：已登录','BOSS 登录状态：访客','BOSS 登录状态：未确认') AND created>=? ORDER BY rowid DESC LIMIT 1",[store::now().saturating_sub(180)],|r|r.get(0)).optional()?;
            let search=profile::search(&profile::read()?);
            Ok(json!({ "sxs_login":cache_login("sxs"),"boss_login":cache_login("boss"),"auto_greet":false,"outreach":read_outreach_summary(),"external_actions":"manual_confirmation_only","recent_boss_check":auth,"runtime":runtime,"scope":"desktop","search":search,"configured":search.is_some(),"jobs":counts.0,"messages":counts.1}))
        }
        "queue" | "next" => {
            let snapshot=crate::queue::snapshot(&db)?;
            if op=="next" {Ok(json!({"next":snapshot["next"],"read_only":true}))} else {Ok(snapshot)}
        }
        "prepare" => {
            let id=input["id"].as_i64().filter(|n|*n>0).ok_or("Missing positive ID")?;
            let raw:String=db.query_row("SELECT payload FROM feed WHERE rowid=?1 AND done=0",[id],|r|r.get(0))
                .map_err(|_|"未找到待处理记录")?;
            let item:Value=serde_json::from_str(&raw)?;
            let p=profile::read()?;
            if item["kind"]=="chat" {
                let mut result=crate::queue::route_chat(item["title"].as_str().unwrap_or(""));
                result["id"]=json!(id);
                result["bound"]=json!(false);
                result["resume_configured"]=json!(p["resume"].as_str().is_some_and(|s|!s.trim().is_empty()));
                result["sent"]=json!(false);
                result["note"]=json!("只读本地预览；未绑定真实收件人/岗位。请本人在原平台核对并发送。");
                Ok(result)
            } else if item["kind"]=="job" {
                let partial=item["partial"]==true;
                Ok(json!({"id":id,"kind":"job","intent":if partial {"verify"}else{"manual_apply_review"},"need_confirmation":true,"can_execute":false,"bound":false,"sent":false,"resume_configured":p["resume"].as_str().is_some_and(|s|!s.trim().is_empty()),"draft":null,"reason":if partial {"岗位详情或资格尚待核实。"}else{"请在原平台核对岗位、公司与选中的简历后，由本人确认投递。"}}))
            }else{Err("不支持的记录类型".into())}
        }
        "jobs" | "messages" => {
            let kind = if op == "jobs" { "job" } else { "chat" };
            let mut sql=db.prepare("SELECT rowid,payload,pinned FROM feed WHERE done=0 AND json_extract(payload,'$.kind')=? ORDER BY pinned DESC,created DESC,rowid DESC LIMIT 50")?;
            let mut rows = sql.query([kind])?;
            let mut items = vec![];
            while let Some(r) = rows.next()? {
                let v: Value = serde_json::from_str(&r.get::<_, String>(1)?)?;
                let id=r.get::<_,i64>(0)?;
                let pinned=r.get::<_,bool>(2)?;
                if kind=="chat" {
                    // Do not export old HR previews or old model-generated
                    // drafts to an assistant by default; safe local analysis.
                    let mut safe=crate::queue::route_chat(v["title"].as_str().unwrap_or(""));
                    safe["id"]=json!(id);safe["source"]=json!("feed");safe["pinned"]=json!(pinned);
                    safe["bound"]=json!(false);
                    items.push(safe);
                } else {
                    // Only the public listing label and stable local status.
                    // Raw description, old draft and model prose stay on-device.
                    let status=match v["match_status"].as_str(){
                        Some(x @ ("matched"|"review"|"rejected"))=>x,
                        _=>if v["partial"]==true{"review"}else{"legacy_review"},
                    };
                    items.push(json!({"source":"feed","id":id,"pinned":pinned,
                        "title":public_label(v["title"].as_str().unwrap_or(""),160),
                        "company":public_label(v["company"].as_str().unwrap_or(""),100),
                        "partial":v["partial"]==true,"match_status":status,
                        "has_draft":v["body"].as_str().is_some_and(|s|!s.is_empty()),"detail":v["url"].as_str().is_some_and(|s|s.starts_with("https://www.zhipin.com/job_detail/")),"score":v["score"].as_i64(),"need_confirmation":true}));
                }
            }
            Ok(json!({"untrusted_items":items,"read_only":true,"note":"仅本地安全摘要；不包含HR原文、旧草稿或可执行动作。完整内容请本人查看本地工作台。"}))
        }
        "opening" => {
            let id=input["id"].as_i64().filter(|v|*v>0).ok_or("Missing ID")?;
            let body=input["body"].as_str().unwrap_or("").trim().trim_start_matches('\u{feff}').trim();
            if body.is_empty() || body.chars().count()>240 || body.chars().any(char::is_control) {return Err("Invalid greeting".into());}
            let n=db.execute("UPDATE feed SET payload=json_set(payload,'$.body',?1) WHERE rowid=?2 AND done=0 AND json_extract(payload,'$.kind')='job' AND json_extract(payload,'$.url') LIKE 'https://www.zhipin.com/job_detail/%' AND coalesce(json_extract(payload,'$.body'),'')='' AND coalesce(json_extract(payload,'$.partial'),0)=0 AND json_extract(payload,'$.title')=?3",rusqlite::params![body,id,input["title"].as_str().ok_or("Missing title")?])?;
            Ok(json!({"id":id,"created":n==1,"sent":false}))
        }
        "pin" | "unpin" | "draft" => {
            let id = input["id"]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or("Missing positive ID")?;
            let n = if op == "draft" {
                let body = input["body"].as_str().ok_or("Missing body")?;
                let body = body.trim().trim_start_matches('\u{feff}').trim();
                if body.is_empty() || body.chars().count() > 240 || body.contains('\0') {
                    return Err("Draft must be 1-240 characters".into());
                }
                db.execute("UPDATE feed SET payload=json_set(payload,'$.body',?1) WHERE rowid=?2 AND done=0 AND coalesce(json_extract(payload,'$.partial'),0)=0",rusqlite::params![body,id])?
            } else {
                db.execute(
                    "UPDATE feed SET pinned=?1 WHERE rowid=?2 AND done=0",
                    rusqlite::params![op == "pin", id],
                )?
            };
            if n != 1 {
                return Err("Item unavailable".into());
            }
            Ok(json!({"updated":id,"sent":false}))
        }
        _ => Err("Unknown command. Run cm help".into()),
    }
}


#[cfg(test)]
mod heartbeat_tests {
    use super::*;
    #[test]
    fn legacy_greetings_never_become_verified_receipts() {
        let r=outreach_summary(&json!({"contacts":{"x":{"greeted":true,"hr":"NotPrinted","title":"Sensitive"},"y":{"greeted":false}}}),100000);
        assert_eq!(r["legacy_contact_records"],1);
        assert_eq!(r["verified_send_receipts"],0);
        assert_eq!(r["followup"]["eligible"],0);
        assert_eq!(r["automatic_send"],false);
        assert!(!r.to_string().contains("NotPrinted"));
    }
    #[test]
    fn unsafe_queue_namespace_and_public_contacts_are_refused(){
        assert!(execute("prepare",&json!({"source":"contact_action","id":1})).is_err());
        assert!(execute("prepare",&json!({"id":1})).is_err());
        assert!(execute("draft",&json!({"source":"contact_action","id":1,"body":"test"})).is_err());
        assert!(!public_label("微信号：abcXYZ",160).contains("abcXYZ"));
        assert!(!public_label("招聘 138 0013 8000",160).contains("138"));
        assert!(!public_label("职位 １３８００１３８０００",160).contains("１３８"));
        assert!(!public_label("测试 https://example.invalid/contact",160).contains("example.invalid"));
    }
    #[test]
    fn ttl_is_bounded_and_legacy_compatible(){
        assert_eq!(heartbeat_ttl(&json!({})),8);
        assert_eq!(heartbeat_ttl(&json!({"heartbeat_interval_s":60})),120);
        assert_eq!(heartbeat_ttl(&json!({"heartbeat_interval_s":10})),20);
        assert_eq!(heartbeat_ttl(&json!({"heartbeat_interval_s":1})),8);
        let db=rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE cm_runtime(id INTEGER PRIMARY KEY,updated INTEGER,value TEXT); INSERT INTO cm_runtime VALUES(1,100,'{\"heartbeat_interval_s\":60}');").unwrap();
        assert!(fresh_runtime(&db,219).unwrap().is_null()); // no trusted PID
        assert!(fresh_runtime(&db,221).unwrap().is_null());
        assert!(fresh_runtime(&db,99).unwrap().is_null());
        assert_eq!(safe_login_state(&json!({"state":"authenticated","at":1,"secret":"x"}),1000)["state"],"unknown");
        assert_eq!(safe_login_state(&json!({"state":"verification_possible","at":1}),1000)["blocked"],true);
        db.execute("UPDATE cm_runtime SET value=?1",[json!({"pid":0,"heartbeat_interval_s":60}).to_string()]).unwrap();
        #[cfg(windows)] assert!(fresh_runtime(&db,101).unwrap().is_null());
    }
}
