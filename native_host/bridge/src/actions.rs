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
        || (kind == "greeting" && initial != "prepared")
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
    if kind=="greeting" && exists("SELECT EXISTS(SELECT 1 FROM contact_actions WHERE recipient=?1)",&[&recipient])? {
        return Err("已有沟通记录，不能再次准备首次招呼".into());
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
pub fn receipt(db: &Connection, id: i64, next: &str) -> Result<(), String> {
    let condition = match next {
        "sent" => "state IN ('pending','prepared')",
        "confirmed" => "state='sent' AND action='meeting'",
        "cancelled" => "state IN ('sent','confirmed') AND action='meeting'",
        "unsent" => "state IN ('pending','prepared')",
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
