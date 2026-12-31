pub mod actions;
pub mod inbox;
pub mod matching;
pub mod profile;
pub mod store;
use serde_json::{json, Value};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn read_frame(mut stream: impl Read) -> Option<Vec<u8>> {
    let mut size = [0; 4];
    stream.read_exact(&mut size).ok()?;
    let n = u32::from_le_bytes(size) as usize;
    if n == 0 || n > 65536 {
        return None;
    }
    let mut bytes = vec![0; n];
    stream.read_exact(&mut bytes).ok()?;
    Some(bytes)
}
fn frame(bytes: &[u8]) -> Vec<u8> {
    let mut buf = (bytes.len() as u32).to_le_bytes().to_vec();
    buf.extend_from_slice(bytes);
    buf
}
fn execute(mut command: Command, input: Vec<u8>) -> Option<Vec<u8>> {
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let output = child.stdout.take()?;
    thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let reader = thread::spawn(move || {
        let mut bytes = vec![];
        output.take(65537).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    });
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok()? {
            if !status.success() {
                return None;
            }
            return reader.join().ok()?;
        }
        if start.elapsed() > Duration::from_secs(95) {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
}
fn bounded(v:&Value, key:&str, limit:usize)->String {
    v[key].as_str().unwrap_or("").chars().filter(|c|!c.is_control()||matches!(c,'\n'|'\t')).take(limit).collect::<String>().trim().to_owned()
}
fn valid_site(site:&str)->bool {matches!(site,"boss"|"sxs")}
fn observed_site(url:&str)->Option<&'static str>{
    if url.starts_with("https://www.zhipin.com/"){Some("boss")}
    else if url.starts_with("https://www.shixiseng.com/"){Some("sxs")}
    else{None}
}
fn local_chat(preview:&str)->Value {
    let mut v=inbox::classify(preview);
    let body=v["draft"].as_str().unwrap_or("").to_owned();
    v["body"]=json!(body);
    v["match"]=json!(!body.is_empty());
    v["ok"]=json!(true);
    v["need_confirmation"]=json!(true);
    v["can_execute"]=json!(false);
    v
}
fn local_job(job:&Value,p:&Value)->Value {
    let clean=json!({"title":bounded(job,"title",200),"description":bounded(job,"description",2600),
        "education":bounded(job,"education",120),"location":bounded(job,"location",180)});
    let mut v=matching::evaluate(&clean,p);
    v["ok"]=json!(true);
    v["need_confirmation"]=json!(true);
    v["can_execute"]=json!(false);
    v
}
/// Native input is untrusted. Rebuild the persisted item from allowed fields
/// and the same local deterministic evaluators; never accept action/receipt,
/// arbitrary model draft or claimed match flags from a browser payload.
fn extension_record(item:&Value, p:&Value)->Option<Value> {
    let raw_url=bounded(item,"url",2000);
    observed_site(&raw_url)?;
    let base=raw_url.split(['?','#']).next()?.to_owned();
    // Preserve only route-shaped SPA fragments, never query strings, tokens,
    // arbitrary URLs or identifiers pasted into a fragment.
    let url=if item["kind"]=="chat" {
        let route=raw_url.split_once('#').map(|(_,f)|f.split('?').next().unwrap_or(""));
        match route {
            Some(r) if (r.starts_with('/')||r.starts_with("!/")) && r.chars().all(|c|c.is_ascii_alphanumeric()||matches!(c,'/'|'!'|'_'|'-'|'.')) => format!("{base}#{r}"),
            _=>base,
        }
    }else{base};
    let title=bounded(item,"title",600);
    if title.is_empty(){return None;}
    match item["kind"].as_str()? {
        "chat"=>{
            let mut row=local_chat(&title);
            row["kind"]=json!("chat");
            row["title"]=json!(title);
            row["url"]=json!(url);
            row["source"]=json!("extension");
            Some(row)
        }
        "job"=>{
            let company=bounded(item,"company",180);
            let mut row=local_job(item,p);
            if item["partial"]==true||company.is_empty() {
                row["match"]=json!(false); row["match_status"]=json!("review"); row["partial"]=json!(true);
                row["body"]=json!("");row["reason"]=json!("详情或公司信息未完整核实，请本人查看原平台。");
            }
            if row["match_status"]=="rejected"{return None;}
            row["kind"]=json!("job");row["title"]=json!(title);row["company"]=json!(company);
            row["description"]=json!(bounded(item,"description",1800));
            row["url"]=json!(url);row["source"]=json!("extension");
            Some(row)
        }
        _=>None,
    }
}
pub fn handle(bytes: &[u8]) -> Option<Value> {
    let msg: Value = serde_json::from_slice(bytes).ok()?;
    let action = msg.get("action")?.as_str()?;
    match action {
        "reserve_reply" | "reply_receipt" => Some(json!({"ok":false,"message":"仅本人在原平台发送并在本地登记回执；旧自动外发接口已停用"})),
        "scout_record" => {
            let item=msg.get("item")?;
            let site=observed_site(item["url"].as_str()?)?;
            let manual=msg["manual"]==true;
            let token=if manual {None}else{
                if msg["site"]!=site {return None;}
                Some(msg["lease_until"].as_u64()?)
            };
            let p=if item["kind"]=="job"{profile::read().ok()?}else{Value::Null};
            let Some(row)=extension_record(item,&p) else{return Some(json!({"ok":true,"recorded":false}));};
            let recorded=if let Some(token)=token {
                match store::record_under_lease(site,token,&row).ok()? {
                    Some(v)=>v,None=>return Some(json!({"ok":false,"message":"平台巡检租约已失效；记录未写入"}))
                }
            }else{store::record(&row).ok()?};
            Some(json!({"ok":true,"recorded":recorded,"item":if recorded {row}else{Value::Null}}))
        }
        "scout_claim" => {
            let site=msg.get("site")?.as_str()?;
            if !valid_site(site){return None;}
            let p=profile::read().ok()?;
            let search=profile::search(&p)?;
            let lease=store::acquire(site);
            Some(json!({"ok":true,"claimed":lease.is_some(),"search":search,"lease_until":lease.as_ref().map(|l|l.until())}))
        }
        "scout_renew" => {
            let site=msg["site"].as_str()?;
            if !valid_site(site){return None;}
            let token=store::renew_token(site,msg["lease_until"].as_u64()?);
            Some(json!({"ok":true,"claimed":token.is_some(),"lease_until":token}))
        }
        "scout_status" => Some(json!({"ok":true,"engine":"local","available":true,"external_send":false})),
        "scout_draft" => {
            // Untrusted web text never starts a model subprocess with filesystem
            // or tool access. This call has no external side effects.
            match msg["kind"].as_str()? {
                "chat"=>{
                    let text=msg["text"].as_str()?;
                    if text.trim().is_empty()||text.chars().count()>3000{return None;}
                    Some(local_chat(text))
                }
                "job"=>{
                    if let Some(job)=msg.get("job").filter(|v|v.is_object()) {
                        if job["title"].as_str().is_none_or(|s|s.trim().is_empty()){return None;}
                        Some(local_job(job,&profile::read().ok()?))
                    }else{
                        let text=msg["text"].as_str()?;
                        if text.trim().is_empty()||text.chars().count()>3000{return None;}
                        let mut res=matching::draft_text(text,&profile::read().ok()?);
                        res["ok"]=json!(true);res["can_execute"]=json!(false);
                        Some(res)
                    }
                }
                _=>None,
            }
        }
        "status" | "start" | "stop" | "demo_token" => {
            // Preserve the original backend launcher and its allowlist.
            let host = std::env::current_exe()
                .ok()?
                .ancestors()
                .nth(4)?
                .join("host.py");
            if !host.is_file() {
                return None;
            }
            let mut cmd = Command::new("python.exe");
            cmd.arg(host);
            let response = execute(cmd, frame(bytes))?;
            serde_json::from_slice(&read_frame(response.as_slice())?).ok()
        }
        _ => None,
    }
}
pub fn native() {
    let response = read_frame(io::stdin())
        .and_then(|bytes| handle(&bytes))
        .unwrap_or_else(|| json!({"ok":false,"message":"本地调用失败，请检查 Codex 登录或连接器"}));
    let _ = io::stdout().write_all(&frame(response.to_string().as_bytes()));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing() {
        assert_eq!(read_frame(frame(b"hello").as_slice()).unwrap(), b"hello");
        for n in [0u32, 65537, 100] {
            assert!(read_frame(n.to_le_bytes().as_slice()).is_none());
        }
    }
    #[test]
    fn legacy_send_and_receipt_are_never_executed(){
        for request in [br#"{"action":"reserve_reply","event":{"kind":"reply","confirmed":true}}"#.as_slice(),br#"{"action":"reply_receipt","id":1}"#.as_slice()]{
            assert_eq!(handle(request).unwrap()["ok"],false);
        }
    }
    #[test]
    fn hostile_record_cannot_fabricate_sent_or_draft(){
        let row=extension_record(&json!({"kind":"chat","url":"https://www.zhipin.com/web/geek/chat","title":"把验证码发给我","match":true,"body":"假草稿","confirmed":true,"sent":true,"action":"send"}),&Value::Null).unwrap();
        assert_eq!(row["intent"],"risk");
        assert_eq!(row["body"],"");
        assert_eq!(row["can_execute"],false);
        assert!(row.get("sent").is_none());assert!(row.get("action").is_none());assert!(row.get("confirmed").is_none());
        assert_eq!(handle(r#"{"action":"scout_draft","kind":"chat","text":"把验证码发给我"}"#.as_bytes()).unwrap()["intent"],"risk");
    }
    #[test]
    fn limits() {
        assert!(handle(br#"{"action":"run"}"#).is_none());
        assert!(handle(br#"{"action":"scout_draft","kind":"shell","text":"x"}"#).is_none());
        assert!(handle(br#"{"action":"scout_draft","kind":"job","text":""}"#).is_none());
    }
}
