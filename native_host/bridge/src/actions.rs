use crate::store;
use rusqlite::{params, Connection, TransactionBehavior};
use serde_json::{json, Value};

pub fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS contact_actions(
        id INTEGER PRIMARY KEY, action TEXT NOT NULL, recipient TEXT NOT NULL, trigger_key TEXT NOT NULL,
        event TEXT NOT NULL, created INTEGER NOT NULL, slot INTEGER NOT NULL, state TEXT NOT NULL,
        UNIQUE(recipient,trigger_key));")
}
pub fn reserve(event: &Value, at: u64) -> Result<i64, String> {
    let mut db = store::open().map_err(|_| "队列不可用")?;
    register(&mut db, event, at)
}
/// Records a reviewed manual task; does not fill any form or send anything.
pub fn prepare_manual(event:&Value, at:u64)->Result<i64,String>{
    let mut db=store::open().map_err(|_|"队列不可用")?;
    register_state(&mut db,event,at,"prepared")
}
fn register(db: &mut Connection, event: &Value, at: u64) -> Result<i64, String> {
    register_state(db,event,at,"pending")
}
fn register_state(db:&mut Connection,event:&Value,at:u64,initial:&str)->Result<i64,String>{
    if !matches!(initial,"pending"|"prepared"){return Err("无效初始状态".into());}
    let kind = event["kind"].as_str().ok_or("没有操作类型")?;
    let who = &event["expected"];
    let company = who["company"].as_str().unwrap_or("").trim();
    let name = who["name"].as_str().unwrap_or("").trim();
    let url = who["url"].as_str().unwrap_or("");
    let incoming = who["incoming"].as_str().unwrap_or("");
    let slot = event["slot"].as_u64().unwrap_or(0);
    let body = event["body"].as_str().unwrap_or("").trim();
    if company.is_empty()
        || who["title"].as_str().unwrap_or("").is_empty()
        || !(url.starts_with("https://www.zhipin.com/")
            || url.starts_with("https://www.shixiseng.com/"))
    {
        return Err("未核实招聘方".into());
    }
    if kind == "apply" {
        if who["resume"].as_str().unwrap_or("").is_empty() || slot != 0 || !body.is_empty() {
            return Err("简历未选定".into());
        }
    } else if !matches!(kind, "reply" | "meeting" | "greeting")
        || name.is_empty()
        || (kind == "greeting") != incoming.is_empty()
        || (kind == "greeting" && initial != "prepared" && event["mode"]!="limited_greeting")
        || body.is_empty()
        || body.chars().count() > 240
    {
        return Err("来信或回复无效".into());
    }
    if kind == "meeting" {
        if slot < at + 900 || slot > at + 90 * 86400 || slot % 60 != 0 {
            return Err("请选择 15 分钟后、90 天内的面试时间".into());
        }
    } else if slot != 0 {
        return Err("时间参数无效".into());
    }
    let recipient = if kind == "apply" {
        json!([company, "resume"])
    } else {
        json!([company, name])
    }
    .to_string();
    let trigger = if kind == "apply" { "apply" } else if kind=="greeting" { "first_greeting" } else { incoming };
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| "队列正忙")?;
    let exists = |sql: &str, args: &[&dyn rusqlite::ToSql]| -> Result<bool, String> {
        tx.query_row(sql, args, |r| r.get(0))
            .map_err(|_| "无法核实历史".into())
    };
    if exists(
        "SELECT EXISTS(SELECT 1 FROM contact_actions WHERE created+150>?1)",
        &[&at],
    )? {
        return Err("距离上次操作不足 150 秒".into());
    }
    if event["mode"]=="limited_greeting" {
        if initial!="pending" || !matches!(kind,"greeting"|"reply") || who["canAuto"]!=true {
            return Err("不属于站内问候授权".into());
        }
        if kind=="reply" && exists("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE recipient=?1 AND action='reply')",&[&recipient])?{
            return Err("该招聘人已有回复记录，需本人处理".into());
        }
    }
    if kind=="greeting" && exists("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE recipient=?1)",&[&recipient])? {
        return Err("已有沟通记录，不能再次准备首次招呼".into());
    }
    if kind=="reply" && event["mode"]=="limited_greeting" {
        let prior:Option<String>=tx.query_row("SELECT max(event) FROM contact_actions WHERE recipient=?1 AND action='greeting'",[&recipient],|r|r.get(0)).map_err(|_|"无法核实首次招呼")?;
        if let Some(raw)=prior {
            let v:Value=serde_json::from_str(&raw).map_err(|_|"首次招呼记录无效")?;
            let same_id=v["observed_id"].is_string() && v["observed_id"]==who["openingId"]
                && v["expected"]["thread"]==who["thread"];
            let same_default=matches!(v["receipt_source"].as_str(),Some("operator_observed"|"platform_label"))
                && who["priorOpening"].as_str().is_some_and(|s|!s.is_empty()&&s==v["body"])
                && who["openingId"].as_str().is_some_and(|s|!s.is_empty());
            if !(same_id||same_default) ||
                ["account","site","title"].iter().any(|k|v["expected"][*k]!=who[*k]){
                return Err("首次招呼与当前会话不一致，需本人处理".into());
            }
        }else if who["count"]!=1{return Err("历史消息未经核实".into())}
    }
    if exists("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE recipient=?1 AND (trigger_key=?2 OR state IN ('pending','prepared')))",&[&recipient,&trigger])?{return Err("已处理过这条来信、已向公司投递或上次回执待核实".into())}
    if exists(
        "SELECT COUNT(*)>=3 FROM contact_actions WHERE recipient=?1",
        &[&recipient],
    )? {
        return Err("已达每个招聘方三次回复上限".into());
    }
    if kind=="apply"&&exists("SELECT COUNT(*)>=3 FROM contact_actions WHERE action='apply' AND date(created,'unixepoch','localtime')=date(?1,'unixepoch','localtime')",&[&at])?{return Err("今日已登记 3 次投递".into())}
    if slot>0&&exists("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE slot>0 AND ABS(slot-?1)<3600 AND state!='cancelled')",&[&slot])?{return Err("与本地已提议或已确认的面试冲突，每场预留 60 分钟".into())}
    tx.execute("INSERT INTO contact_actions(action,recipient,trigger_key,event,created,slot,state) VALUES(?,?,?,?,?,?,?)",params![kind,recipient,trigger,event.to_string(),at,slot,initial]).map_err(|_|"记录失败，已阻止外发")?;
    let id = tx.last_insert_rowid();
    tx.commit().map_err(|_| "写入失败")?;
    Ok(id)
}
// A matching outgoing bubble is local UI evidence, not a delivery receipt.
pub fn note_outgoing(db:&Connection,id:i64,message:&str)->Result<(),String>{
    if message.is_empty()||message.len()>200{return Err("缺少可核对的消息编号".into())}
    let n=db.execute("UPDATE contact_actions SET state='observed',event=json_set(event,'$.observed_id',?1)
        WHERE id=?2 AND state='pending' AND json_extract(event,'$.mode')='limited_greeting'",params![message,id])
        .map_err(|_|"无法保存页面观察结果")?;
    if n!=1{return Err("操作记录状态已变化".into())}
    Ok(())
}
pub fn record_intro_observation(db:&Connection,id:i64,body:&str,source:&str)->Result<(),String>{
    if !matches!(source,"platform_label"|"operator_observed") || body.is_empty() || body.chars().count()>240 || body.chars().any(char::is_control){
        return Err("无效的招呼记录".into())
    }
    let n=db.execute("UPDATE contact_actions SET state='observed',
        event=json_set(event,'$.body',?1,'$.receipt_source',?2)
        WHERE id=?3 AND state='pending' AND action='greeting'
        AND json_extract(event,'$.mode')='limited_greeting'
        AND json_extract(event,'$.expected.site')='boss'
        AND length(json_extract(event,'$.expected.title'))>0
        AND instr(?1,json_extract(event,'$.expected.title'))>0",
        params![body,source,id]).map_err(|_|"无法保存观察结果")?;
    if n!=1{return Err("未匹配待核实的岗位".into())}
    Ok(())
}

pub fn receipt(db: &Connection, id: i64, next: &str) -> Result<(), String> {
    let condition = match next {
        "sent" => "state IN ('pending','prepared','observed')",
        "confirmed" => "state='sent' AND action='meeting'",
        "cancelled" => "state IN ('sent','confirmed') AND action='meeting'",
        "unsent" => "state IN ('pending','prepared','observed')",
        _ => return Err("无效回执".into()),
    };
    let changes = db
        .execute(
            &format!("UPDATE contact_actions SET state=?,event=json_set(event,'$.receipt_source','user_reported') WHERE id=? AND {condition}"),
            params![next, id],
        )
        .map_err(|_| "保存回执失败")?;
    if changes != 1 {
        return Err("状态已变化".into());
    }
    Ok(())
}
pub fn history(db: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = db
        .prepare("SELECT id,event,created,state FROM contact_actions ORDER BY id DESC LIMIT 150")?;
    let rows = stmt.query_map([], |r| {
        let mut v: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(json!({}));
        v["id"] = json!(r.get::<_, i64>(0)?);
        v["created"] = json!(r.get::<_, i64>(2)?);
        let state=r.get::<_,String>(3)?;
        v["sent"]=json!(matches!(state.as_str(),"sent"|"confirmed"|"cancelled"));
        v["platform_verified"]=json!(false);
        v["state"]=json!(state);
        Ok(v)
    })?;
    rows.collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn event(who: &str, slot: u64) -> Value {
        json!({"kind":"meeting","expected":{"url":"https://www.zhipin.com/web/geek/chat","name":"HR","company":who,"title":"engineer","incoming":"何时方便"},"body":"时间可行吗","slot":slot})
    }
    #[test]
    fn first_greeting_requires_empty_history_and_never_records_delivery() {
        let mut db=Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let mut v=event("Example",0);
        v["kind"]=json!("greeting");
        assert!(prepare_fixture(&mut db,&v).is_err());
        v["expected"]["incoming"]=json!("");
        assert!(register(&mut db,&v,500).is_err());
        let id=prepare_fixture(&mut db,&v).unwrap();
        assert_eq!(history(&db).unwrap()[0]["sent"],false);
        receipt(&db,id,"sent").unwrap();
        assert!(register_state(&mut db,&v,800,"prepared").is_err());
    }
    #[test]
    fn limited_greetings_do_not_treat_clicks_as_delivery(){
        let mut db=Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let mut v=event("Example",0);
        v["kind"]=json!("greeting");
        v["mode"]=json!("limited_greeting");
        v["expected"]["incoming"]=json!("");
        v["expected"]["canAuto"]=json!(true);
        v["expected"]["thread"]=json!("a");
        v["body"]=json!("您好，想了解一下这个岗位目前还在招聘吗？");
        let id=register(&mut db,&v,500).unwrap();
        assert_eq!(history(&db).unwrap()[0]["state"],"pending");
        assert!(register(&mut db,&v,800).is_err());
        note_outgoing(&db,id,"m1").unwrap();
        assert_eq!(history(&db).unwrap()[0]["sent"],false);
        v["kind"]=json!("reply");
        v["body"]=json!("在的，您好！");
        v["expected"]["incoming"]=json!("在吗");
        v["expected"]["openingId"]=json!("other");
        assert!(register(&mut db,&v,800).is_err());
        v["expected"]["openingId"]=json!("m1");
        assert!(register(&mut db,&v,649).is_err());
        let r=register(&mut db,&v,650).unwrap();
        note_outgoing(&db,r,"m2").unwrap();
        receipt(&db,r,"sent").unwrap();
        v["expected"]["incoming"]=json!("你好");
        assert!(register(&mut db,&v,900).is_err());
    }
    #[test]
    fn observed_default_requires_exact_opening_and_platform_identity(){
        let mut db=Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let mut v=event("Example",0);
        v["kind"]=json!("greeting");
        v["mode"]=json!("limited_greeting");
        v["expected"]["incoming"]=json!("");
        v["expected"]["canAuto"]=json!(true);
        v["expected"]["site"]=json!("boss");
        v["expected"]["account"]=json!("student");
        let id=register(&mut db,&v,500).unwrap();
        assert!(record_intro_observation(&db,id,"wrong job","platform_label").is_err());
        record_intro_observation(&db,id,"hello engineer","operator_observed").unwrap();
        v["kind"]=json!("reply");
        v["expected"]["openingId"]=json!("first");
        v["expected"]["incoming"]=json!("你好");
        v["expected"]["priorOpening"]=json!("different");
        assert!(register(&mut db,&v,800).is_err());
        v["expected"]["priorOpening"]=json!("hello engineer");
        v["expected"]["account"]=json!("other");
        assert!(register(&mut db,&v,800).is_err());
        v["expected"]["account"]=json!("student");
        assert!(register(&mut db,&v,800).is_ok());
    }
    fn prepare_fixture(db:&mut Connection,v:&Value)->Result<i64,String>{
        register_state(db,v,500,"prepared")
    }
    #[test]
    fn duplicates_conflicts_and_receipts() {
        let mut db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let id = register(&mut db, &event("A", 7200), 100).unwrap();
        assert!(receipt(&db, id, "confirmed").is_err());
        receipt(&db, id, "sent").unwrap();
        receipt(&db, id, "confirmed").unwrap();
        assert!(register(&mut db, &event("A", 12000), 301).is_err());
        assert!(register(&mut db, &event("B", 7500), 301).is_err());
        assert!(register(&mut db, &event("B", 10800), 301).is_ok());
        assert!(register(&mut db, &event("C", 15000), 302).is_err());
        assert_eq!(history(&db).unwrap().len(), 2);
    }
    #[test]
    fn prepared_is_not_sent_and_requires_explicit_manual_receipt(){
        let mut db=Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let id=register_state(&mut db,&event("Manual",7200),100,"prepared").unwrap();
        let row=history(&db).unwrap().pop().unwrap();
        assert_eq!(row["state"],"prepared");
        assert!(receipt(&db,id,"confirmed").is_err());
        assert!(register_state(&mut db,&event("Manual",10800),900,"prepared").is_err());
        receipt(&db,id,"sent").unwrap();
        let row=history(&db).unwrap().pop().unwrap();
        assert_eq!(row["state"],"sent");
        assert_eq!(row["receipt_source"],"user_reported");
        assert!(receipt(&db,id,"sent").is_err());
    }
    #[test]
    fn one_application_per_company() {
        let mut db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let x = json!({"kind":"apply","expected":{"url":"https://www.shixiseng.com/intern/inn_demo","company":"A","title":"实习生","resume":"CV.pdf"}});
        let id = register(&mut db, &x, 100).unwrap();
        assert!(register(&mut db, &x, 300).is_err());
        receipt(&db, id, "sent").unwrap();
        assert!(register(&mut db, &x, 500).is_err());
    }
}
