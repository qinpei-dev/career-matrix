use crate::store;
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

fn read_db(db:&rusqlite::Connection)->Result<Value,String>{
    let row:Option<String>=db.query_row("SELECT value FROM local_profile WHERE id=1",[],|r|r.get(0)).optional().map_err(|_|"读取本地资料失败")?;
    match row{Some(s)=>serde_json::from_str(&s).map_err(|_|"个人资料格式错误".to_string()),None=>Ok(json!({}))}
}
pub fn read() -> Result<Value, String> {
    read_db(&store::open().map_err(|_|"读取本地资料失败")?)
}
pub fn search(p: &Value) -> Option<Value> {
    let city = p["city"].as_str()?;
    let code = match city {
        "成都" => "101270100",
        "北京" => "101010100",
        "上海" => "101020100",
        "广州" => "101280100",
        "深圳" => "101280600",
        "杭州" => "101210100",
        "重庆" => "101040100",
        "南京" => "101190100",
        "武汉" => "101200100",
        "西安" => "101110100",
        "全国" => "100010000",
        _ => return None,
    };
    let terms: Vec<_> = p["keywords"]
        .as_str()?
        .split([',', '，', '、', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .take(12)
        .collect();
    if terms.is_empty() || terms.iter().any(|s| s.chars().count() > 32) {
        return None;
    }
    Some(json!({"city":city,"code":code,"terms":terms}))
}
// Legacy rows and imported facts may predate today's input validation.
// This removes explicit identity strings and obvious e-mail/telephone-like
// tokens before the optional model-backed evidence path is used. It is not
// a formal anonymization guarantee; local facts remain untouched.
fn safe_facts(p:&Value)->Option<String>{
    let mut facts=p["facts"].as_str()?.trim().to_owned();
    for key in ["name","resume"]{
        if let Some(s)=p[key].as_str().map(str::trim).filter(|s|s.chars().count()>=2){facts=facts.replace(s,"[隐私已隐藏]");}
    }
    let mut out=String::new();let mut token=String::new();
    let flush=|token:&mut String,out:&mut String|{
        if token.chars().any(|c|c=='@'||c=='＠')||token.split(|c:char|!c.is_ascii_digit()).any(|v|v.len()>=7){
            out.push_str("[隐私已隐藏]");
        }else{out.push_str(token);}
        token.clear();
    };
    for c in facts.chars(){
        if c.is_whitespace()||matches!(c,'，'|'。'|'；'|'、'|'！'|'？'|'：'|'（'|'）'|'【'|'】'){
            flush(&mut token,&mut out);out.push(c);
        }else{token.push(c);}
    }
    flush(&mut token,&mut out);
    Some(out)
}
pub fn evidence(p: &Value) -> Option<Value> {
    let facts=safe_facts(p)?;
    let target = p["target"].as_str()?.trim();
    if target.is_empty() || facts.trim().is_empty() {
        return None;
    }
    Some(json!({"target":target,"facts":facts,"city":p["city"]}))
}
fn sanitize(p:&Value)->Result<Value,String>{
    let mut safe = json!({});
    for (key, max) in [
        ("name", 32),
        ("education", 80),
        ("target", 60),
        ("city", 12),
        ("facts", 1500),
        ("keywords", 300),
        ("resume", 180),
    ] {
        let s = p[key].as_str().unwrap_or("").trim();
        if s.chars().count() > max {
            return Err(format!("字段超长 {key}"));
        }
        if key == "resume" && s.contains(['/', '\\']) {
            return Err("只填写平台上的简历名称，不填路径".into());
        }
        if key == "facts"
            && (s.contains('@') || s.split(|c: char| !c.is_ascii_digit()).any(|v| v.len() > 6))
        {
            return Err("请移除经历摘要里的邮箱、电话和长号码".into());
        }
        safe[key] = json!(s);
    }
    safe["greet"]=json!(p["greet"]==true||p["greet"]=="yes");
    safe["follow"]=json!(p["follow"]==true||p["follow"]=="yes");
    if safe["follow"]==true && safe["resume"]=="" {return Err("启用自动投递前请指定附件简历名称".into());}
    safe["engine"] = json!(if p["engine"] == "codex" {
        "codex"
    } else {
        "local"
    });
    if safe["keywords"] == "" {
        safe["keywords"] = safe["target"].clone();
    }
    if safe["target"] == ""
        || search(&safe).is_none()
    {
        return Err("请检查目标与关键词（每项最多 32 字）".into());
    }
    Ok(safe)
}
fn save_db(db:&rusqlite::Connection,safe:&Value)->Result<(),String>{
    db.execute("INSERT INTO local_profile VALUES(1,?) ON CONFLICT(id) DO UPDATE SET value=excluded.value",[safe.to_string()]).map_err(|_|"保存本地资料失败")?;
    Ok(())
}
pub fn save(p:&Value)->Result<(),String>{
    let safe=sanitize(p)?;
    save_db(&store::open().map_err(|_|"保存本地资料失败")?,&safe)
}
fn cas_db(db:&mut rusqlite::Connection,expected:&Value,new:&Value)->Result<(),String>{
    let safe=sanitize(new)?;
    let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|_|"保存本地资料失败")?;
    if read_db(&tx)?!=*expected{return Err("本地资料已被另一任务更新，请重新读取后重试".into())}
    save_db(&tx,&safe)?;
    tx.commit().map_err(|_|"保存本地资料失败".into())
}
/// Compare and save in one local SQLite write transaction; no lost update.
pub fn save_if_unchanged(expected:&Value,new:&Value)->Result<(),String>{
    cas_db(&mut store::open().map_err(|_|"保存本地资料失败")?,expected,new)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_profile_edit_is_rejected_and_old_data_kept(){
        let mut db=rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE local_profile(id INTEGER PRIMARY KEY,value TEXT NOT NULL)").unwrap();
        let empty=json!({});let first=json!({"city":"成都","target":"Python","keywords":"Python","facts":"demo first"});
        cas_db(&mut db,&empty,&first).unwrap();let snapshot=read_db(&db).unwrap();
        let mut second=snapshot.clone();second["facts"]=json!("new value");cas_db(&mut db,&snapshot,&second).unwrap();
        assert!(cas_db(&mut db,&snapshot,&first).is_err());assert_eq!(read_db(&db).unwrap()["facts"],"new value");
    }
    #[test]
    fn legacy_facts_hide_identity_but_keep_short_issue_number(){
        let p=json!({"name":"PRIVATE NAME","resume":"secret.pdf","target":"dev","city":"成都","facts":"PRIVATE NAME secret.pdf mail@example.invalid 13812345678 PR #28776 Python"});
        let e=evidence(&p).unwrap().to_string();
        for token in ["PRIVATE NAME","secret.pdf","mail@example.invalid","13812345678"]{assert!(!e.contains(token));}
        assert!(e.contains("28776"));assert!(e.contains("Python"));
    }
    #[test]
    fn no_identity_in_prompt() {
        let p = json!({"name":"PRIVATE","resume":"PRIVATE.pdf","education":"PRIVATE","target":"dev","facts":"Python","keywords":" Python，Rust ","city":"上海"});
        assert!(!evidence(&p).unwrap().to_string().contains("PRIVATE"));
        assert_eq!(search(&p).unwrap()["terms"][1], "Rust");
        assert!(evidence(&json!({})).is_none());
    }
}
