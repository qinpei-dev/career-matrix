#[path = "store_privacy.rs"]
mod privacy;
use rusqlite::{params, Connection};
use serde_json::Value;
use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn root() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(dir) = exe.parent().filter(|d| d.join("portable.txt").is_file()) {
        return dir.to_owned();
    }
    exe.ancestors()
        .find(|d| {
            d.join("desktop/tauri.conf.json").is_file()
                && d.join("extension/manifest.json").is_file()
        })
        .map(|p| p.to_owned())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
}
/// Read-only local privacy audit; no identities or profile data returned.
pub fn privacy_status() -> Value { privacy::status(&root()) }
/// Explicitly requested with the desktop stopped; creates a protected rollback manifest before edits.
pub fn protect_existing() -> Result<Value,String> {privacy::protect(&root())}
pub fn rollback_privacy(id:&str)->Result<Value,String>{privacy::rollback(&root(),id)}
pub fn protect_history()->Result<Value,String>{privacy::protect_history(&root())}
pub fn rollback_history(id:&str)->Result<Value,String>{privacy::rollback_history(&root(),id)}
pub fn create_private_dir(path:&std::path::Path)->Result<(),String>{privacy::new_private_dir(path)}
pub fn write_private_json(name:&str,value:&Value)->Result<(),String>{privacy::write_private_json(&root(),name,value)}
pub fn open() -> rusqlite::Result<Connection> {
    let folder = root().join("data");
    privacy::create_data_dir(&folder).map_err(|_| rusqlite::Error::InvalidPath(folder.clone()))?;
    let db = Connection::open(folder.join("career-v3.sqlite3"))?;
    db.busy_timeout(Duration::from_secs(4))?;
    init(&db)?;
    crate::actions::init(&db)?;
    Ok(db)
}
fn init(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS cm_runtime(id INTEGER PRIMARY KEY CHECK(id=1),updated INTEGER,value TEXT);
    CREATE TABLE IF NOT EXISTS local_profile(id INTEGER PRIMARY KEY CHECK(id=1), value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS feed(k TEXT PRIMARY KEY, payload TEXT NOT NULL, created INTEGER, pinned INTEGER DEFAULT 0, done INTEGER DEFAULT 0);
    CREATE TABLE IF NOT EXISTS visited(k TEXT PRIMARY KEY, created INTEGER);
    CREATE TABLE IF NOT EXISTS leases(site TEXT PRIMARY KEY, until INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS log(site TEXT,note TEXT,created INTEGER);")
}
const PLATFORM_GAP: u64 = 150;
/// A local round owns its exact lease expiry. Renew with a CAS before any
/// additional navigation; a stale round cannot reclaim a lease it lost.
pub struct SiteLease {
    site: String,
    until: u64,
}
impl SiteLease {
    pub fn until(&self)->u64 {self.until}
    pub fn renew(&mut self) -> bool {
        let Ok(db)=open() else {return false};
        let at=now();
        match renew_owned(&db,&self.site,self.until,at) {
            Ok(Some(until))=>{self.until=until;true}
            _=>false
        }
    }
}
pub fn acquire(site: &str) -> Option<SiteLease> {
    let db=open().ok()?;
    let at=now();
    if !claim(&db,site,at).ok()? {return None;}
    Some(SiteLease {site:site.to_owned(),until:at.saturating_add(PLATFORM_GAP)})
}
pub fn lease(site: &str) -> bool {
    acquire(site).is_some()
}
pub fn renew_token(site:&str, expected:u64)->Option<u64> {
    let db=open().ok()?;
    renew_owned(&db,site,expected,now()).ok().flatten()
}
/// Native extension writes are admitted only under their still-owned lease;
/// verify and insert on one SQLite transaction (no extra platform access).
pub fn record_under_lease(site:&str, expected:u64,item:&Value)->rusqlite::Result<Option<bool>> {
    let mut db=open()?;
    let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let valid=lease_is_current(&tx,site,expected,now())?;
    if !valid {return Ok(None);}
    let result=insert(&tx,item)?;
    tx.commit()?;
    Ok(Some(result))
}
fn lease_is_current(db:&Connection,site:&str,expected:u64,at:u64)->rusqlite::Result<bool>{
    db.query_row("SELECT EXISTS(SELECT 1 FROM leases WHERE site=?1 AND until=?2 AND until>?3)",params![site,expected,at],|r|r.get(0))
}
fn claim(db: &Connection, site: &str, at: u64) -> rusqlite::Result<bool> {
    Ok(db.execute("INSERT INTO leases VALUES(?1,?2) ON CONFLICT(site) DO UPDATE SET until=excluded.until WHERE leases.until<=?3",params![site,at.saturating_add(PLATFORM_GAP),at])?==1)
}
fn renew_owned(db:&Connection,site:&str,expected:u64,at:u64)->rusqlite::Result<Option<u64>> {
    if at>=expected {return Ok(None);}
    let new_until=at.saturating_add(PLATFORM_GAP);
    Ok((db.execute("UPDATE leases SET until=?1 WHERE site=?2 AND until=?3 AND until>?4",params![new_until,site,expected,at])?==1).then_some(new_until))
}
pub fn record(item: &Value) -> rusqlite::Result<bool> {
    insert(&open()?, item)
}
fn insert(db: &Connection, item: &Value) -> rusqlite::Result<bool> {
    let url = item["url"].as_str().unwrap_or("");
    let title = item["title"].as_str().unwrap_or("").trim();
    if !(url.starts_with("https://www.zhipin.com/")
        || url.starts_with("https://www.shixiseng.com/"))
        || title.is_empty()
        || title.len() > 2400
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let key = match item["kind"].as_str() {
        Some("job") => url.split(['?', '#']).next().unwrap_or("").to_owned(),
        Some("chat") => format!("{}|{}", url, title),
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(db.execute(
        "INSERT INTO feed(k,payload,created) VALUES(?1,?2,?3) ON CONFLICT(k) DO UPDATE SET payload=excluded.payload,created=excluded.created WHERE json_extract(feed.payload,'$.partial')=1",
        params![key, item.to_string(), now()],
    )? == 1)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn lease_renewal_is_owned_and_preserves_full_gap() {
        let db=Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        assert!(claim(&db,"boss",10).unwrap());
        assert!(lease_is_current(&db,"boss",160,100).unwrap());
        assert_eq!(renew_owned(&db,"boss",160,100).unwrap(),Some(250));
        assert!(!lease_is_current(&db,"boss",160,110).unwrap());
        assert!(lease_is_current(&db,"boss",250,249).unwrap());
        assert!(!lease_is_current(&db,"boss",250,250).unwrap());
        assert_eq!(renew_owned(&db,"boss",160,110).unwrap(),None);
        assert!(!claim(&db,"boss",249).unwrap());
        assert_eq!(renew_owned(&db,"boss",250,250).unwrap(),None);
        assert!(claim(&db,"boss",250).unwrap());
    }
    #[test]
    fn dedup_and_lease() {
        let db = Connection::open_in_memory().unwrap();
        init(&db).unwrap();
        let x =
            json!({"kind":"job","title":"Agent","url":"https://www.shixiseng.com/intern/inn_a"});
        assert!(insert(&db, &x).unwrap());
        assert!(!insert(&db, &x).unwrap());
        assert!(claim(&db, "boss", 10).unwrap());
        assert!(!claim(&db, "boss", 150).unwrap());
        assert!(claim(&db, "sxs", 151).unwrap());
        assert!(claim(&db, "boss", 160).unwrap());
    }
}
