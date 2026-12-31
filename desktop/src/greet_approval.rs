//! Local-only consent and idempotency for an individual greeting.
//! The UI callback must be a real user confirmation, not an IPC argument.
//! Snapshots and resolution evidence must come from a trusted page adapter.
//! No networking, browser actions, or external sending occurs here.
#![allow(dead_code)]
use rusqlite::{params,Connection,OptionalExtension,Transaction,TransactionBehavior};
use sha2::{Digest,Sha256};
type R<T>=Result<T,String>;
const MAX_TTL:u64=900;
const MAX_AGE:u64=30;
#[derive(Clone,Copy,Eq,PartialEq)]
pub(super) enum ContactHistory{VerifiedClear,PriorContact,Unknown}
#[derive(Clone,Copy,Eq,PartialEq)]
pub(super) enum PageStatus{Ready,Verification,RateLimited,LoginExpired,Closed,Rejected,Paused,Unknown}
/// All IDs stable and verified in the actual authenticated page. VerifiedClear
/// requires checking the platform and existing local contact history.
pub(super) struct PageSnapshot<'a>{
    pub platform:&'a str,pub account_id:&'a str,pub company_id:&'a str,pub job_id:&'a str,pub recipient_id:&'a str,
    pub account_label:&'a str,pub company_label:&'a str,pub job_label:&'a str,pub recipient_label:&'a str,
    pub page_identity_verified:bool,pub observed_at:u64,pub history:ContactHistory,pub draft_body:&'a str,
    pub status:PageStatus,pub webview_instance:&'a str,pub page_epoch:u64,pub thread_id:Option<&'a str>,pub first_only:bool,
}
pub(super) struct ApprovalPreview<'a>{
    pub platform:&'a str,pub account_id:&'a str,pub company_id:&'a str,pub job_id:&'a str,pub recipient_id:&'a str,
    pub account_label:&'a str,pub company_label:&'a str,pub job_label:&'a str,pub recipient_label:&'a str,pub body:&'a str,
}
/// The live main UI retains this private, non-serializable, non-cloneable ticket.
/// A database row or approval ID alone cannot produce a claim permit.
pub(super) struct ApprovalTicket{id:i64,binding:Binding,expires:u64,approved_at:u64}
impl ApprovalTicket{pub(super) fn id(&self)->i64{self.id}}
pub(super) struct ClaimPermit{id:i64}
impl ClaimPermit{pub(super) fn id(&self)->i64{self.id}}
#[derive(PartialEq,Eq)]
struct Binding{platform:String,account:String,company:String,job:String,recipient:String,body:String,labels:String,page:String}
fn digest(scope:&str,text:&str)->String{
    let mut h=Sha256::new();h.update(b"CareerMatrix greeting approval v1");
    h.update((scope.len() as u64).to_le_bytes());h.update(scope.as_bytes());
    h.update((text.len() as u64).to_le_bytes());h.update(text.as_bytes());h.finalize().iter().map(|b|format!("{b:02x}")).collect::<String>()
}
fn valid_id(s:&str)->bool{(3..=160).contains(&s.len())&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_-~.:".contains(&b))}
fn valid_label(s:&str)->bool{!s.trim().is_empty()&&s.chars().count()<=200&&!s.chars().any(char::is_control)}
fn valid_body(s:&str)->bool{!s.trim().is_empty()&&s.chars().count()<=240&&!s.chars().any(char::is_control)}
fn fresh(at:u64,now:u64)->bool{at<=now&&now-at<=MAX_AGE&&i64::try_from(now).is_ok()}
fn binding(p:&PageSnapshot<'_>,body:&str,now:u64,clear:bool)->R<Binding>{
    if !matches!(p.platform,"boss"|"sxs")||!p.page_identity_verified||
       !valid_id(p.account_id)||!valid_id(p.company_id)||!valid_id(p.job_id)||!valid_id(p.recipient_id)||
       p.status!=PageStatus::Ready||!valid_id(p.webview_instance)||p.page_epoch==0||
       !fresh(p.observed_at,now)||!valid_body(body){
        return Err("verified account, recipient, job, fresh evidence, exact greeting required".into())
    }
    if clear&&(p.history!=ContactHistory::VerifiedClear||p.draft_body!=body||!p.first_only||p.thread_id.is_some()){return Err("first-only pre-contact page, prior history or exact displayed greeting unverified".into())}
    let labels=serde_json::to_string(&[p.account_label,p.company_label,p.job_label,p.recipient_label]).map_err(|_|"label binding failed")?;
    let page=serde_json::to_string(&(p.webview_instance,p.page_epoch,p.first_only,p.thread_id)).map_err(|_|"page binding failed")?;
    Ok(Binding{platform:p.platform.into(),account:digest("account",p.account_id),company:digest("company",p.company_id),job:digest("job",p.job_id),recipient:digest("recipient",p.recipient_id),body:digest("body",body),labels:digest("labels",&labels),page:digest("page",&page)})
}
pub(super) fn init(db:&Connection)->rusqlite::Result<()>{
    db.execute_batch("CREATE TABLE IF NOT EXISTS cm_greet_approvals(
      id INTEGER PRIMARY KEY AUTOINCREMENT,platform TEXT NOT NULL CHECK(platform IN ('boss','sxs')),
      account_digest TEXT NOT NULL,company_digest TEXT NOT NULL,job_digest TEXT NOT NULL,recipient_digest TEXT NOT NULL,body_digest TEXT NOT NULL,
      labels_digest TEXT NOT NULL,page_digest TEXT NOT NULL,
      created INTEGER NOT NULL,expiry INTEGER NOT NULL CHECK(expiry>created),
      claimed INTEGER,resolved INTEGER,receipt_digest TEXT,receipt_thread_digest TEXT,receipt_sent_at INTEGER,
      state TEXT NOT NULL CHECK(state IN ('approved','expired','revoked','pending','uncertain','confirmed','verified_not_sent')));
      CREATE UNIQUE INDEX IF NOT EXISTS cm_greet_uniq_job ON cm_greet_approvals(platform,account_digest,job_digest) WHERE state IN ('approved','pending','uncertain','confirmed');
      CREATE UNIQUE INDEX IF NOT EXISTS cm_greet_uniq_recipient ON cm_greet_approvals(platform,account_digest,recipient_digest) WHERE state IN ('approved','pending','uncertain','confirmed');
      CREATE UNIQUE INDEX IF NOT EXISTS cm_greet_uniq_receipt ON cm_greet_approvals(platform,account_digest,receipt_digest) WHERE receipt_digest IS NOT NULL;")
}
fn begin(db:&mut Connection)->R<Transaction<'_>>{
    init(db).map_err(|_|"greeting ledger unavailable")?;
    db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|"greeting ledger busy".into())
}
fn expire(tx:&Transaction<'_>,now:u64)->R<()>{
    tx.execute("UPDATE cm_greet_approvals SET state='expired',resolved=?1 WHERE state='approved' AND expiry<=?1",[now]).map_err(|_|"greeting ledger expiration failed")?;Ok(())
}
fn duplicate(tx:&Transaction<'_>,b:&Binding,exclude:i64)->R<bool>{
    tx.query_row("SELECT EXISTS(SELECT 1 FROM cm_greet_approvals WHERE id<>?1 AND platform=?2 AND account_digest=?3 AND (job_digest=?4 OR recipient_digest=?5) AND state IN ('approved','pending','uncertain','confirmed'))",params![exclude,b.platform,b.account,b.job,b.recipient],|r|r.get(0)).map_err(|_|"greeting history unavailable".into())
}
/// ONLY an origin-checked trusted local UI handler may invoke. The callback
/// must show the human-readable preview and await explicit user confirmation.
/// Never register this function as a raw command, CLI, or expose a true flag.
/// The caller must put the ticket in private Rust state, never serialize it.
pub(super) fn request_from_trusted_ui<F:FnOnce(&ApprovalPreview<'_>)->bool>(
    db:&mut Connection,page:&PageSnapshot<'_>,body:&str,now:u64,ttl:u64,prompt:F
)->R<ApprovalTicket>{
    if !(1..=MAX_TTL).contains(&ttl){return Err("invalid approval lifetime".into())}
    let b=binding(page,body,now,true)?;
    if ![page.account_label,page.company_label,page.job_label,page.recipient_label].iter().all(|v|valid_label(v)){return Err("visible account, role and recipient required".into())}
    let expiry=now.checked_add(ttl).filter(|n|i64::try_from(*n).is_ok()).ok_or("invalid approval time")?;
    {let tx=begin(db)?;expire(&tx,now)?;
     if duplicate(&tx,&b,0)?{return Err("contact already approved, pending, uncertain or confirmed".into())}
     tx.commit().map_err(|_|"greeting ledger commit failed")?;}
    let preview=ApprovalPreview{platform:page.platform,account_id:page.account_id,company_id:page.company_id,job_id:page.job_id,recipient_id:page.recipient_id,account_label:page.account_label,company_label:page.company_label,job_label:page.job_label,recipient_label:page.recipient_label,body};
    if !prompt(&preview){return Err("local user did not approve greeting".into())}
    let tx=begin(db)?;expire(&tx,now)?;
    if duplicate(&tx,&b,0)?{return Err("contact state changed during confirmation".into())}
    tx.execute("INSERT INTO cm_greet_approvals(platform,account_digest,company_digest,job_digest,recipient_digest,body_digest,labels_digest,page_digest,created,expiry,state) VALUES(?,?,?,?,?,?,?,?,?,?,'approved')",params![b.platform,b.account,b.company,b.job,b.recipient,b.body,b.labels,b.page,now,expiry]).map_err(|_|"greeting ledger insert refused")?;
    let id=tx.last_insert_rowid();tx.commit().map_err(|_|"greeting ledger commit failed")?;
    Ok(ApprovalTicket{id,binding:b,expires:expiry,approved_at:now})
}
/// Consume the unforgeable in-process ticket. Fresh trusted page verification
/// and durable pending reservation occur before the permit is produced.
/// Process crash after this leaves a duplicate blocker, not a retry.
pub(super) fn claim_once(db:&mut Connection,ticket:ApprovalTicket,page:&PageSnapshot<'_>,body:&str,now:u64)->R<ClaimPermit>{
    let b=binding(page,body,now,true)?;
    if b!=ticket.binding||now>=ticket.expires||page.observed_at<=ticket.approved_at{return Err("approval binding changed, expired, or no fresh post-approval page observation".into())}
    let tx=begin(db)?;expire(&tx,now)?;
    if duplicate(&tx,&b,ticket.id)?{return Err("duplicate greeting reservation".into())}
    let n=tx.execute("UPDATE cm_greet_approvals SET state='pending',claimed=?1 WHERE id=?2 AND state='approved' AND expiry>?1 AND created<=?1 AND expiry=?3 AND platform=?4 AND account_digest=?5 AND company_digest=?6 AND job_digest=?7 AND recipient_digest=?8 AND body_digest=?9 AND labels_digest=?10 AND page_digest=?11",params![now,ticket.id,ticket.expires,b.platform,b.account,b.company,b.job,b.recipient,b.body,b.labels,b.page]).map_err(|_|"greeting reservation failed")?;
    if n!=1{return Err("approval consumed, revoked or unavailable".into())}
    tx.commit().map_err(|_|"greeting reservation commit failed")?;
    Ok(ClaimPermit{id:ticket.id})
}
pub(super) fn revoke(db:&mut Connection,ticket:ApprovalTicket,now:u64)->R<()>{
    let tx=begin(db)?;expire(&tx,now)?;
    if tx.execute("UPDATE cm_greet_approvals SET state='revoked',resolved=?1 WHERE id=?2 AND state='approved' AND created<=?1",params![now,ticket.id]).map_err(|_|"greeting revocation failed")?!=1{return Err("approval no longer revocable".into())}
    tx.commit().map_err(|_|"greeting revocation commit failed".into())
}
pub(super) fn mark_uncertain(db:&mut Connection,permit:ClaimPermit)->R<()>{
    let tx=begin(db)?;
    if tx.execute("UPDATE cm_greet_approvals SET state='uncertain' WHERE id=? AND state='pending'",[permit.id]).map_err(|_|"uncertain state not saved")?!=1{return Err("greeting reservation already resolved".into())}
    tx.commit().map_err(|_|"uncertain state commit failed".into())
}
/// Authoritative fresh page receipt from the trusted backend, NOT external
/// JSON or apparent click response. Unknown/partial/cached history is no proof.
pub(super) enum Resolution<'a>{
    ObservedSent{message_id:&'a str,outgoing_body:&'a str,sent_at:u64,sender_account_id:&'a str,receiver_id:&'a str,thread_id:&'a str},
    VerifiedNotSent,
}
/// Only the verified adapter may reconcile from real platform evidence.
/// Verified absence permits new approval, never revives an old ticket.
pub(super) fn reconcile(db:&mut Connection,id:i64,page:&PageSnapshot<'_>,approved_body:&str,now:u64,result:Resolution<'_>)->R<()>{
    let b=binding(page,approved_body,now,false)?;
    let (st,receipt,thread,sent_at)=match result{
        Resolution::ObservedSent{message_id,outgoing_body,sent_at,sender_account_id,receiver_id,thread_id}
            if page.history==ContactHistory::PriorContact&&valid_id(message_id)&&valid_id(thread_id)&&page.thread_id==Some(thread_id)&&
               !page.first_only&&sender_account_id==page.account_id&&receiver_id==page.recipient_id&&outgoing_body==approved_body&&
               sent_at<=page.observed_at&&i64::try_from(sent_at).is_ok()
            =>("confirmed",Some(digest("receipt",message_id)),Some(digest("thread",thread_id)),Some(sent_at)),
        Resolution::VerifiedNotSent if page.history==ContactHistory::VerifiedClear&&page.first_only&&page.thread_id.is_none()
            =>("verified_not_sent",None,None,None),
        _=>return Err("authoritative greeting result unverified".into())
    };
    let tx=begin(db)?;
    let n=tx.execute("UPDATE cm_greet_approvals SET state=?1,resolved=?2,receipt_digest=?3,receipt_thread_digest=?4,receipt_sent_at=?5 WHERE id=?6 AND state IN ('pending','uncertain') AND claimed IS NOT NULL AND claimed<=?7 AND (?5 IS NULL OR claimed<=?5) AND platform=?8 AND account_digest=?9 AND company_digest=?10 AND job_digest=?11 AND recipient_digest=?12 AND body_digest=?13",
        params![st,now,receipt,thread,sent_at,id,page.observed_at,b.platform,b.account,b.company,b.job,b.recipient,b.body]).map_err(|_|"greeting resolution failed or receipt duplicate")?;
    if n!=1{return Err("greeting binding mismatch or no unresolved reservation".into())}
    tx.commit().map_err(|_|"greeting resolution commit failed".into())
}
pub(super) fn state(db:&Connection,id:i64)->R<Option<String>>{
    init(db).map_err(|_|"greeting ledger unavailable")?;
    db.query_row("SELECT state FROM cm_greet_approvals WHERE id=?",[id],|r|r.get(0)).optional().map_err(|_|"greeting state unavailable".into())
}
#[cfg(test)]
mod tests{
    use super::*;
    const BODY:&str="你好，我想进一步了解这个岗位。";
    fn page(at:u64)->PageSnapshot<'static>{PageSnapshot{platform:"boss",account_id:"account-A",company_id:"company-A",job_id:"job-A",recipient_id:"hr-A",account_label:"测试账号",company_label:"测试公司",job_label:"测试岗位",recipient_label:"测试招聘者",page_identity_verified:true,observed_at:at,history:ContactHistory::VerifiedClear,draft_body:BODY,status:PageStatus::Ready,webview_instance:"view-A",page_epoch:1,thread_id:None,first_only:true}}
    fn fixture_db()->Connection{let db=Connection::open_in_memory().unwrap();init(&db).unwrap();db}
    #[test]fn no_user_consent_no_ticket_and_only_hashes_persist(){
        let mut db=fixture_db();assert!(request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|false).is_err());
        assert_eq!(db.query_row("SELECT count(*) FROM cm_greet_approvals",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|p|{assert_eq!(p.body,BODY);assert_eq!(p.recipient_id,"hr-A");true}).unwrap();
        let (a,r,b):(String,String,String)=db.query_row("SELECT account_digest,recipient_digest,body_digest FROM cm_greet_approvals",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(a.len(),64);assert_eq!(r.len(),64);assert_eq!(b.len(),64);assert_ne!(a,"account-A");assert_ne!(b,BODY);
        assert_eq!(state(&db,t.id()).unwrap().as_deref(),Some("approved"));
    }
    #[test]fn fresh_page_stable_id_and_exact_identity_required(){
        let mut db=fixture_db();let mut p=page(100);p.page_identity_verified=false;
        assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("unverified prompt")).is_err());
        let mut p=page(100);p.recipient_id="";
        assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("no stable id")).is_err());
        assert!(request_from_trusted_ui(&mut db,&page(0),BODY,100,30,|_|panic!("stale")).is_err());
        assert!(request_from_trusted_ui(&mut db,&page(101),BODY,100,30,|_|panic!("future")).is_err());
        let mut p=page(100);p.history=ContactHistory::Unknown;
        assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("history")).is_err());
        for mismatch in 0..11 {
            let mut db=fixture_db();let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|true).unwrap();
            let mut p=page(101);match mismatch{0=>p.account_id="account-B",1=>p.job_id="job-B",2=>p.recipient_id="hr-B",3=>p.company_id="company-B",4=>p.account_label="new account label",5=>p.job_label="new role",6=>p.company_label="new company",7=>p.recipient_label="new hr",8=>p.webview_instance="view-B",9=>p.page_epoch=2,_=>p.draft_body="different"};
            assert!(claim_once(&mut db,t,&p,BODY,101).is_err());
            assert_eq!(state(&db,1).unwrap().as_deref(),Some("approved"));
        }
    }
    #[test]fn expiry_only_releases_unconsumed_and_pending_blocks(){
        let mut db=fixture_db();let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,2,|_|true).unwrap();
        assert!(claim_once(&mut db,t,&page(102),BODY,102).is_err());
        let t2=request_from_trusted_ui(&mut db,&page(102),BODY,102,30,|_|true).unwrap();
        assert_eq!(state(&db,1).unwrap().as_deref(),Some("expired"));
        let p=claim_once(&mut db,t2,&page(103),BODY,103).unwrap();assert_eq!(state(&db,p.id()).unwrap().as_deref(),Some("pending"));
        assert!(request_from_trusted_ui(&mut db,&page(200),BODY,200,30,|_|panic!("pending duplicate")).is_err());
    }
    #[test]fn uncertainty_blocks_same_job_or_recipient_until_proven(){
        let mut db=fixture_db();let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|true).unwrap();let permit=claim_once(&mut db,t,&page(101),BODY,101).unwrap();let id=permit.id();mark_uncertain(&mut db,permit).unwrap();
        let mut p=page(200);p.job_id="job-B";assert!(request_from_trusted_ui(&mut db,&p,BODY,200,30,|_|panic!("recipient duplicate")).is_err());
        let mut p=page(200);p.recipient_id="hr-B";assert!(request_from_trusted_ui(&mut db,&p,BODY,200,30,|_|panic!("job duplicate")).is_err());
        let mut p=page(201);p.history=ContactHistory::Unknown;
        assert!(reconcile(&mut db,id,&p,BODY,201,Resolution::VerifiedNotSent).is_err());
        assert_eq!(state(&db,id).unwrap().as_deref(),Some("uncertain"));
        let mut p=page(202);p.history=ContactHistory::PriorContact;p.thread_id=Some("thread-A");p.first_only=false;
        assert!(reconcile(&mut db,id,&p,BODY,202,Resolution::ObservedSent{message_id:"message-1",outgoing_body:"wrong",sent_at:102,sender_account_id:"account-A",receiver_id:"hr-A",thread_id:"thread-A"}).is_err());
        p.account_id="account-B";assert!(reconcile(&mut db,id,&p,BODY,202,Resolution::ObservedSent{message_id:"message-1",outgoing_body:BODY,sent_at:102,sender_account_id:"account-A",receiver_id:"hr-A",thread_id:"thread-A"}).is_err());
        p.account_id="account-A";reconcile(&mut db,id,&p,BODY,202,Resolution::ObservedSent{message_id:"message-1",outgoing_body:BODY,sent_at:102,sender_account_id:"account-A",receiver_id:"hr-A",thread_id:"thread-A"}).unwrap();
        assert_eq!(state(&db,id).unwrap().as_deref(),Some("confirmed"));
        assert!(request_from_trusted_ui(&mut db,&page(300),BODY,300,30,|_|panic!("confirmed replay")).is_err());
    }
    #[test]fn blocked_precontact_and_old_or_duplicate_receipt_rejected(){
        for status in [PageStatus::Verification,PageStatus::RateLimited,PageStatus::LoginExpired,PageStatus::Closed,PageStatus::Rejected,PageStatus::Paused,PageStatus::Unknown]{
            let mut db=fixture_db();let mut p=page(100);p.status=status;
            assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("blocked page prompt")).is_err());
        }
        let mut db=fixture_db();let mut p=page(100);p.thread_id=Some("thread-old");
        assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("existing conversation")).is_err());
        let mut p=page(100);p.first_only=false;
        assert!(request_from_trusted_ui(&mut db,&p,BODY,100,30,|_|panic!("not first-only")).is_err());
        let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|true).unwrap();
        let perm=claim_once(&mut db,t,&page(101),BODY,101).unwrap();let first=perm.id();
        let mut p=page(150);p.history=ContactHistory::PriorContact;p.thread_id=Some("thread-A");p.first_only=false;
        let proof=|sent_at|Resolution::ObservedSent{message_id:"message-A",outgoing_body:BODY,sent_at,sender_account_id:"account-A",receiver_id:"hr-A",thread_id:"thread-A"};
        assert!(reconcile(&mut db,first,&p,BODY,150,proof(99)).is_err());
        assert!(reconcile(&mut db,first,&p,BODY,150,proof(151)).is_err());
        reconcile(&mut db,first,&p,BODY,150,proof(102)).unwrap();
        let mut p=page(200);p.job_id="job-B";p.recipient_id="hr-B";
        let t=request_from_trusted_ui(&mut db,&p,BODY,200,30,|_|true).unwrap();p.observed_at=201;
        let perm=claim_once(&mut db,t,&p,BODY,201).unwrap();let second=perm.id();
        p.history=ContactHistory::PriorContact;p.thread_id=Some("thread-B");p.first_only=false;p.observed_at=210;
        assert!(reconcile(&mut db,second,&p,BODY,210,Resolution::ObservedSent{message_id:"message-A",outgoing_body:BODY,sent_at:202,sender_account_id:"account-A",receiver_id:"hr-B",thread_id:"thread-B"}).is_err());
        assert_eq!(state(&db,second).unwrap().as_deref(),Some("pending"));
    }
    #[test]fn reused_preapproval_snapshot_refused(){
        let mut db=fixture_db();let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|true).unwrap();
        assert!(claim_once(&mut db,t,&page(100),BODY,101).is_err());
        assert_eq!(state(&db,1).unwrap().as_deref(),Some("approved"));
    }
    #[test]fn two_parallel_confirmations_ledger_admits_one(){
        use std::{sync::{Arc,Barrier},time::{Duration,SystemTime,UNIX_EPOCH}};
        let path=std::env::temp_dir().join(format!("cm-greet-ledger-{}-{}.sqlite3",std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        let fixture=Connection::open(&path).unwrap();init(&fixture).unwrap();drop(fixture);
        let barrier=Arc::new(Barrier::new(2));
        let threads=(0..2).map(|_|{
            let path=path.clone();let b=barrier.clone();std::thread::spawn(move||{
                let mut c=Connection::open(path).unwrap();c.busy_timeout(Duration::from_secs(3)).unwrap();
                request_from_trusted_ui(&mut c,&page(100),BODY,100,30,|_|{b.wait();true}).is_ok()
            })
        }).collect::<Vec<_>>();
        assert_eq!(threads.into_iter().map(|t|t.join().unwrap()).filter(|v|*v).count(),1);
        let c=Connection::open(&path).unwrap();assert_eq!(c.query_row("SELECT count(*) FROM cm_greet_approvals WHERE state='approved'",[],|r|r.get::<_,i64>(0)).unwrap(),1);drop(c);
        std::fs::remove_file(path).unwrap();
    }
    #[test]fn verified_absence_never_revives_old_consent(){
        let mut db=fixture_db();let t=request_from_trusted_ui(&mut db,&page(100),BODY,100,30,|_|true).unwrap();let p=claim_once(&mut db,t,&page(101),BODY,101).unwrap();let id=p.id();mark_uncertain(&mut db,p).unwrap();
        reconcile(&mut db,id,&page(200),BODY,200,Resolution::VerifiedNotSent).unwrap();assert_eq!(state(&db,id).unwrap().as_deref(),Some("verified_not_sent"));
        assert!(request_from_trusted_ui(&mut db,&page(201),BODY,201,30,|_|false).is_err());
        let next=request_from_trusted_ui(&mut db,&page(202),BODY,202,30,|_|true).unwrap();assert_ne!(id,next.id());
        revoke(&mut db,next,203).unwrap();assert_eq!(state(&db,2).unwrap().as_deref(),Some("revoked"));
    }
}
