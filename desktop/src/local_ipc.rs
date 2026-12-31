use careermatrix_bridge::store::{self,now};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json,Value};
type R<T> = Result<T,Box<dyn std::error::Error>>;
pub const VERSION:u64=3;
fn init(db:&Connection)->R<()>{
    db.execute_batch("CREATE TABLE IF NOT EXISTS cm_ipc(id INTEGER PRIMARY KEY AUTOINCREMENT,pid INTEGER NOT NULL,instance TEXT NOT NULL,op TEXT NOT NULL,args TEXT NOT NULL,state TEXT NOT NULL,created INTEGER NOT NULL,updated INTEGER NOT NULL,result TEXT,progress TEXT);")?;
    Ok(())
}
fn valid(op:&str,v:&Value)->bool {
    let Some(a)=v.as_object() else{return false};
    let site=v["site"].as_str();
    match op {
        "job_intro"=>a.len()==1 && ["inspect","authorize_one"].iter().any(|k|v[*k].as_i64().is_some_and(|id|id>0)),
        "login_refresh"=>a.len()==1 && matches!(site,Some("boss"|"sxs"|"all")),
        "resume_inspect"|"login_open"|"resume_open"|"page_layout"=>a.len()==1 && matches!(site,Some("boss"|"sxs")),
        "jobs_scan"=>matches!(site,Some("boss"|"sxs"|"all")) && v["limit"].as_u64().is_some_and(|n|(1..=500).contains(&n)) && a.iter().all(|(k,x)|match k.as_str() {"site"|"limit"=>true,"city"=>x.as_str().is_some_and(|s| matches!(s,"成都"|"北京"|"上海"|"广州"|"深圳"|"杭州"|"重庆"|"南京"|"武汉"|"西安"|"全国")),"target"|"keywords"=>x.as_str().is_some_and(|s|!s.trim().is_empty() && s.chars().count()<=if k=="target"{60}else{300}),_=>false}),
        _=>false,
    }
}
#[cfg(windows)]
fn process_matches(pid:u64)->bool{
    use std::ffi::c_void;
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut c_void;
        fn GetExitCodeProcess(handle:*mut c_void,code:*mut u32)->i32;
        fn QueryFullProcessImageNameW(handle:*mut c_void,flags:u32,out:*mut u16,len:*mut u32)->i32;
        fn CloseHandle(handle:*mut c_void)->i32;
    }
    let Ok(pid)=u32::try_from(pid) else{return false};
    let Ok(exe)=std::env::current_exe() else{return false};
    let expected=exe.with_file_name("CareerMatrix.exe").to_string_lossy().into_owned();
    unsafe{let h=OpenProcess(0x1000,0,pid);if h.is_null(){return false}
        let mut code=0;let mut buf=vec![0u16;32768];let mut len=buf.len() as u32;
        let ok=GetExitCodeProcess(h,&mut code)!=0&&code==259&&QueryFullProcessImageNameW(h,0,buf.as_mut_ptr(),&mut len)!=0&&String::from_utf16_lossy(&buf[..len as usize]).eq_ignore_ascii_case(&expected);
        CloseHandle(h);ok
    }
}
#[cfg(not(windows))]
fn process_matches(_pid:u64)->bool{false}
fn owner(db:&Connection)->R<(u64,String)> {
    let (at,raw):(u64,String)=db.query_row("SELECT updated,value FROM cm_runtime WHERE id=1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let v:Value=serde_json::from_str(&raw)?;
    if now().checked_sub(at).is_none_or(|age|age>v["heartbeat_interval_s"].as_u64().map(|n|n.saturating_mul(2).clamp(8,120)).unwrap_or(8))||v["ipc_version"]!=VERSION||v["stopping"]==true{return Err("compatible live desktop instance required".into());}
    let pid=v["pid"].as_u64().filter(|p|*p>0).ok_or("missing runtime pid")?;
    if !process_matches(pid){return Err("desktop process not running".into())}
    let instance=v["ipc_instance"].as_str().filter(|s|!s.is_empty()).ok_or("missing instance")?.to_owned();
    Ok((pid,instance))
}
fn existing_scan(db:&Connection,instance:&str,args:&Value)->rusqlite::Result<Option<i64>> {
    db.query_row("SELECT id FROM cm_ipc WHERE op='jobs_scan' AND
        ((instance=?1 AND state IN ('queued','running','pause_requested','cancel_requested'))
         OR (state IN ('paused','partial') AND args=?2))
        ORDER BY id DESC LIMIT 1",params![instance,args.to_string()],|r|r.get(0)).optional()
}
pub fn submit(op:&str,args:&Value)->R<Value>{
    if !valid(op,args){return Err("invalid local request".into());}
    let mut db=store::open()?;init(&db)?;
    let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let (pid,instance)=owner(&tx)?;
    let count:u64=tx.query_row("SELECT count(*) FROM cm_ipc WHERE instance=? AND state IN ('queued','running','pause_requested','cancel_requested')",[&instance],|r|r.get(0))?;
    if count>=8{return Err("queue full; check existing tasks".into());}
    if op=="jobs_scan"{
        let existing=existing_scan(&tx,&instance,args)?;
        if let Some(id)=existing{return Ok(json!({"request_id":id,"state":"existing_task","action_required":"resume_or_cancel"}))}
    }
    tx.execute("INSERT INTO cm_ipc(pid,instance,op,args,state,created,updated) VALUES(?,?,?,?,'queued',?,?)",params![pid,instance,op,args.to_string(),now(),now()])?;
    let id=tx.last_insert_rowid();tx.commit()?;
    Ok(json!({"request_id":id,"state":"queued"}))
}
pub fn status(id:i64)->R<Value>{
    let db=store::open()?;init(&db)?;
    let (mut state,result,progress,instance,op,args):(String,Option<String>,Option<String>,String,String,String)=db.query_row("SELECT state,result,progress,instance,op,args FROM cm_ipc WHERE id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    if matches!(state.as_str(),"queued"|"running"|"pause_requested"|"cancel_requested") && !owner(&db).is_ok_and(|(_,x)|x==instance){state="interrupted".into();}
    let parse=|s:Option<String>|s.and_then(|x|serde_json::from_str::<Value>(&x).ok()).unwrap_or(Value::Null);
    let mut public_progress=parse(progress); if let Some(obj)=public_progress.as_object_mut(){obj.remove("seen_urls");obj.remove("feed_ids");obj.remove("pending");obj.remove("search_config");obj.remove("visited_pages");}
    Ok(json!({"request_id":id,"state":state,"op":op,"args":serde_json::from_str::<Value>(&args).unwrap_or_default(),"result":parse(result),"progress":public_progress}))
}
pub(crate) fn safe_summary(v:Value)->Value {
    let mut out=json!({});
    for k in ["listed","checked","inserted","review","closed","skipped","reused","sent","requested_limit","remaining","pages","pending_count","next_batch_at","batches"] {
        if let Some(n)=v[k].as_u64(){out[k]=json!(n)}
    }
    for k in ["limit_reached","open_account_required","manual_action_required"]{if let Some(b)=v[k].as_bool(){out[k]=json!(b)}}
    const STATES:&[&str]=&["partial","limit_reached","complete","verification","verification_possible","login_required","login_unknown","rate_limited","page_unavailable","unsupported_list","unsupported_detail","unsupported_or_logged_out","pagination_unverified","interrupted","batch_limit","local_cooldown","existing_account_open","account_open","other_account_open","resume_open","existing_resume_open","manual_navigation_required","account_not_open","account_not_visible","unsupported_route","layout_observed","guest","authenticated","unknown","unavailable","failed","exhausted","page_scope_changed"];
    for k in ["outcome","state","site"]{if let Some(x)=v[k].as_str(){if STATES.contains(&x)||matches!(x,"boss"|"sxs"){out[k]=json!(x)}}}
    if let Some(route)=v["route"].as_str().filter(|s|matches!(*s,"resume"|"job_list"|"job_detail"|"chat"|"home"|"other_platform_page"|"unsupported_route"|"login_required"|"verification")){out["route"]=json!(route);}
    let mut jobs=json!({});
    for k in ["candidate_links","list_items","search_controls","next_controls","headings"]{if let Some(n)=v["jobs"][k].as_u64(){jobs[k]=json!(n.min(10000))}}
    if jobs.as_object().is_some_and(|x|!x.is_empty()){out["jobs"]=jobs}
    if v["error"].is_string(){out["failure"]=json!("operation_failed")}
    let mut sites=json!({});
    for site in ["boss","sxs"]{
        let x=v["sites"][site].as_str().or_else(||v[site]["state"].as_str());
        if let Some(x)=x.filter(|x|STATES.contains(x)){sites[site]=json!(x);}
    }
    if sites.as_object().is_some_and(|x|!x.is_empty()){out["sites"]=sites}
    out
}
pub(crate) fn sanitize_layout(site:&str,route:&str,v:&Value)->Value{
    const LABELS:&[&str]=&["姓名","在线简历","我的简历","简历管理","个人信息","基本信息","个人优势","自我评价","自我介绍","求职意向","期望职位","期望行业","期望薪资","期望城市","工作城市","教育经历","教育背景","学校名称","学校","学历","专业","项目经历","项目名称","项目描述","工作经历","实习经历","技能","专业技能","编辑","添加","新增","保存","取消"];
    const TAGS:&[&str]=&["h1","h2","h3","h4","h5","div","span","p","label","button","a","section","article","li","ul","dl","dt","dd","input","textarea","select","other"];
    const MARKERS:&[&str]=&["resume","resume-item","resume-section","resume-info","resume-content","resume-box","resume-module","resume-title","resume-edit","resume-item-title","resume-item-content","resume-info-item","resume-name","resume-text","resume-user","resume-detail","resume-preview","resume-left","resume-right","item","item-title","item-content","item-header","item-body","item-info","title","sub-title","section-title","section-content","section-header","content","content-wrap","text","name","edit","add","item-edit","form-item","form-label","form-content","label","value","input","input-wrap","dialog","dialog-wrap","dialog-content","el-dialog","el-form-item","el-form-item__label","el-form-item__content","form-group","info","info-item","info-title","info-content","user-info","user-name","user-detail","education","project","skill","education-item","project-item","skill-item","education-list","project-list","skill-list"];
    const TYPES:&[&str]=&["text","search","month","date","radio","checkbox","number","password","email","tel","other_input","textarea","select","contenteditable"];
    let mut out=json!({"site":site,"route":route,"state":"unsupported_route","write_capable":false,"sent":0});
    if v["site"]!=site{return out}
    let state=match v["state"].as_str(){Some("observed_structure_only"|"layout_observed")=>"layout_observed",Some("guest"|"login_required")=>"login_required",Some("verification")=>"verification",Some("verification_possible")=>"verification_possible",_=>"unsupported_route"};
    out["state"]=json!(state);
    if state!="layout_observed"{return out}
    let count=|x:&Value|x.as_u64().unwrap_or(0).min(10000);
    let structure=|x:&Value|{
        let tag=x["tag"].as_str().filter(|s|TAGS.contains(s)).unwrap_or("other");
        let markers=x["markers"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s|MARKERS.contains(s)).take(8).collect::<Vec<_>>();
        json!({"tag":tag,"markers":markers})
    };
    let mut labels=json!({});
    for name in LABELS{
        let x=&v["labels"][name];if !x.is_object(){continue}
        let samples=x["samples"].as_array().into_iter().flatten().take(3).map(|s|json!({"self":structure(&s["self"]),"parent":structure(&s["parent"]),"grandparent":structure(&s["grandparent"]),"siblings":s["siblings"].as_array().into_iter().flatten().take(8).map(&structure).collect::<Vec<_>>()})).collect::<Vec<_>>();
        labels[name]=json!({"count":count(&x["count"]),"samples":samples});
    }
    out["labels"]=labels;
    let mut markers=json!({});for name in MARKERS{if v["markers"][name].is_u64(){markers[name]=json!(count(&v["markers"][name]))}} out["markers"]=markers;
    let mut controls=json!({});for name in TYPES{
        let x=&v["controls"][name];if x.is_object(){controls[name]=json!({"count":count(&x["count"]),"labels":x["labels"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s|LABELS.contains(s)).take(LABELS.len()).collect::<Vec<_>>()})}
    }out["controls"]=controls;
    let mut fields=json!({});
    for name in LABELS{let x=&v["field_controls"][name];if x.is_object(){
        fields[name]=json!({"visible_count":count(&x["visible_count"]),"editable_count":count(&x["editable_count"]),"readonly_count":count(&x["readonly_count"]),"disabled_count":count(&x["disabled_count"]),"types":x["types"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|s|TYPES.contains(s)).take(TYPES.len()).collect::<Vec<_>>()});
    }}out["field_controls"]=fields;
    let mut sections=json!({});
    if site=="boss"&&route=="resume"{
        for label in ["个人优势","期望职位","教育经历","项目经历","专业技能"]{
            let x=&v["resume_sections"][label];if !x.is_object(){continue}
            let mut actions=json!({});for k in ["edit","add","save","cancel","other"]{actions[k]=json!(count(&x["actions"][k]));}
            sections[label]=json!({"list_count":count(&x["list_count"]),"display_rows":count(&x["display_rows"]),"actions":actions});
        }
    }
    out["resume_sections"]=sections;
    let mut jobs=json!({});for k in ["candidate_links","list_items","search_controls","next_controls","headings","list_roles","listitem_roles","buttons","links","pagination_controls","job_cards","generic_lists"]{if v["jobs"][k].is_u64(){jobs[k]=json!(count(&v["jobs"][k]))}}out["jobs"]=jobs;
    if site=="boss" && v["outreach"].is_object(){
        let x=&v["outreach"];let mut outreach=json!({"first_contact_preview_verified":false,"write_capable":false});
        // Missing or malformed evidence must never become zero/false on a second sanitization.
        const COUNTS:&[&str]=&["start_controls","start_enabled","continue_controls","continue_enabled","greeting_controls","conversation_scopes","modal_scopes","scoped_editors","scoped_send_controls","scoped_send_enabled"];
        let counts_valid=COUNTS.iter().all(|k|x[*k].as_u64().is_some_and(|n|n<=10000));
        for k in COUNTS{if let Some(n)=x[*k].as_u64().filter(|n|*n<=10000){outreach[*k]=json!(n);}}
        if let Some(b)=x["blocked_signal"].as_bool(){outreach["blocked_signal"]=json!(b);}
        let chat=route=="chat";
        outreach["existing_chat_route"]=json!(chat);
        let coherent=counts_valid && x["start_enabled"].as_u64()<=x["start_controls"].as_u64()
            && x["continue_enabled"].as_u64()<=x["continue_controls"].as_u64()
            && x["scoped_send_enabled"].as_u64()<=x["scoped_send_controls"].as_u64();
        let clear=coherent && x["blocked_signal"].as_bool()==Some(false);
        let candidate=clear&&chat&&x["conversation_scopes"]==1&&x["scoped_editors"]==1
            &&x["scoped_send_controls"]==1&&x["scoped_send_enabled"]==1&&x["modal_scopes"]==0
            &&x["start_controls"]==0;
        outreach["prefill_candidate"]=json!(candidate);
        outreach["state"]=json!(if x["blocked_signal"]==true {"blocked"} else if candidate {"existing_chat_editor_observed"}
            else if clear&&route=="job_detail"&&x["start_controls"].as_u64().is_some_and(|n|n>0) {"start_action_requires_confirmation"}
            else if clear&&route=="job_detail"&&x["continue_controls"].as_u64().is_some_and(|n|n>0) {"existing_conversation_link"}
            else {"no_verified_editor"});
        out["outreach"]=outreach;
    }
    if site=="boss"&&matches!(route,"job_detail"|"chat")&&v["modal_probe"]["site"]=="boss"&&v["modal_probe"]["route"]==route {
        let p=&v["modal_probe"];
        let state=p["state"].as_str().filter(|s|matches!(*s,"unsupported"|"platform_blocked"|"platform_state_unknown"|"login_required"|"modal_or_conversation_unverified"|"read_only_observation")).unwrap_or("unsupported");
        let mut controls=json!({});for k in ["modal_scopes","editor_count","editable_count","send_text_count","semantic_send_count","enabled_semantic_send_count"]{if let Some(n)=p["controls"][k].as_u64().filter(|v|*v<=10000){controls[k]=json!(n);}}
        let mut messages=json!({});for k in ["visible_rows","own_rows","incoming_rows","unclassified_rows"]{if let Some(n)=p["messages"][k].as_u64().filter(|v|*v<=500){messages[k]=json!(n);}}
        out["modal_probe"]=json!({"site":"boss","route":route,"state":state,"controls":controls,"messages":messages,"write_capable":false,"receipt_verified":false,"history_complete":false});
    }
    if out.to_string().len()>48000 {
        if let Some(obj)=out["labels"].as_object_mut(){for value in obj.values_mut(){if let Some(samples)=value["samples"].as_array_mut(){samples.truncate(1);}}}
        out["truncated"]=json!(true);
    }
    out
}
pub(crate) fn public_layout_result(v:Value)->Value{
    let Some(site)=v["site"].as_str().filter(|s|matches!(*s,"boss"|"sxs")) else{return safe_summary(v)};
    let Some(route)=v["route"].as_str().filter(|s|matches!(*s,"resume"|"job_list"|"job_detail"|"chat"|"home"|"other_platform_page"|"unsupported_route"|"verification"|"login_required")) else{return safe_summary(v)};
    if v["state"]!="layout_observed"{return safe_summary(v)}
    sanitize_layout(site,route,&v)
}
pub(crate) fn public_page_request(v:Value)->R<Value>{
    let op=v["op"].as_str().filter(|s|matches!(*s,"resume_open"|"page_layout")).ok_or("not a page request")?;
    let site=v["args"]["site"].as_str().filter(|s|matches!(*s,"boss"|"sxs")).ok_or("invalid request site")?;
    if (v["state"]=="complete" || !v["result"]["site"].is_null()) && v["result"]["site"]!=site{return Err("page result site mismatch".into())}
    let mut result=if op=="page_layout"{public_layout_result(v["result"].clone())}else{safe_summary(v["result"].clone())};
    if result.is_object(){result["sent"]=json!(0);result["write_capable"]=json!(false);}
    Ok(json!({"request_id":v["request_id"],"state":v["state"],"op":op,"site":site,"result":result,"write_capable":false,"sent":0}))
}
pub fn list_recent()->R<Value>{
    let db=store::open()?;init(&db)?;
    let live=owner(&db).ok().map(|(_,x)|x);
    let mut q=db.prepare("SELECT id,op,state,progress,result,created,updated,instance,args FROM cm_ipc WHERE op IN ('jobs_scan','login_refresh','login_open','resume_inspect','resume_open','page_layout') ORDER BY CASE WHEN op='jobs_scan' AND state IN ('queued','running','pause_requested','cancel_requested','paused','partial') THEN 0 WHEN state IN ('queued','running','pause_requested','cancel_requested','paused','partial') THEN 1 ELSE 2 END,id DESC LIMIT 15")?;
    let rows=q.query_map([],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?,r.get::<_,u64>(5)?,r.get::<_,u64>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?)))?;
    let mut items=Vec::new();
    for row in rows{
        let (id,op,mut state,progress,result,created,updated,instance,args)=row?;
        if !matches!(op.as_str(),"jobs_scan"|"login_refresh"|"login_open"|"resume_inspect"|"resume_open"|"page_layout"){continue}
        if matches!(state.as_str(),"running"|"queued"|"pause_requested"|"cancel_requested")&&live.as_deref()!=Some(&instance){state="interrupted".into();}
        if !matches!(state.as_str(),"running"|"queued"|"pause_requested"|"cancel_requested"|"paused"|"partial"|"cancelled"|"complete"|"failed"|"interrupted"){state="unknown".into();}
        let summary=|raw:Option<String>|safe_summary(raw.and_then(|x|serde_json::from_str(&x).ok()).unwrap_or_default());
        let args:Value=serde_json::from_str(&args).unwrap_or_default();
        let site=args["site"].as_str().filter(|x|matches!(*x,"boss"|"sxs"|"all"));
        let limit=args["limit"].as_u64().filter(|x|(1..=500).contains(x));
        items.push(json!({"request_id":id,"op":op,"state":state,"site":site,"limit":limit,"progress":summary(progress),"result":summary(result),"created":created,"updated":updated}));
    }
    Ok(json!({"tasks":items}))
}
fn action(id:i64,op:&str)->R<Value>{
    let db=store::open()?;init(&db)?;
    let live=owner(&db);
    if op=="cancel" {
        let row:Option<(u64,String,String)>=db.query_row("SELECT pid,instance,state FROM cm_ipc WHERE id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((old_pid,old_instance,state))=row {
            if matches!(state.as_str(),"queued"|"running"|"paused"|"partial"|"pause_requested"|"cancel_requested") && !process_matches(old_pid) {
                if db.execute("UPDATE cm_ipc SET state='cancelled',updated=? WHERE id=? AND instance=? AND state=?",params![now(),id,old_instance,state])?==1{return status(id)}
            }
        }
    }
    let (pid,instance)=live?;
    if op=="resume"{
        // Explicit resume can recover an interrupted request after an instance
        // restart; do not steal a still-live request owned by another process.
        let row:Option<(u64,String,String)>=db.query_row("SELECT pid,instance,state FROM cm_ipc WHERE id=?",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((old_pid,old_instance,state))=row{
            if old_instance!=instance && matches!(state.as_str(),"paused"|"partial"|"queued"|"running"|"pause_requested") && !process_matches(old_pid){
                if db.execute("UPDATE cm_ipc SET pid=?,instance=?,state='queued',result=CASE WHEN json_extract(result,'$.next_batch_at') IS NOT NULL THEN result END,updated=? WHERE id=? AND instance=? AND state=? AND NOT EXISTS(SELECT 1 FROM cm_ipc other WHERE other.op='jobs_scan' AND other.instance=? AND other.id<>cm_ipc.id AND other.state IN ('queued','running','pause_requested','cancel_requested'))",params![pid,instance,now(),id,old_instance,state,instance])?==1{return status(id)}
            }
        }
    }
    let sql=match op {
        "cancel"=>"UPDATE cm_ipc SET state=CASE WHEN state IN ('running','pause_requested') THEN 'cancel_requested' ELSE 'cancelled' END,updated=? WHERE id=? AND instance=? AND state IN ('queued','paused','partial','running','pause_requested')",
        "pause"=>"UPDATE cm_ipc SET state=CASE WHEN state='running' THEN 'pause_requested' ELSE 'paused' END,updated=? WHERE id=? AND instance=? AND state IN ('queued','running')",
        "resume"=>"UPDATE cm_ipc SET state='queued',result=CASE WHEN json_extract(result,'$.next_batch_at') IS NOT NULL THEN result END,updated=? WHERE id=? AND instance=? AND state IN ('paused','partial') AND NOT EXISTS(SELECT 1 FROM cm_ipc other WHERE other.op='jobs_scan' AND other.instance=cm_ipc.instance AND other.id<>cm_ipc.id AND other.state IN ('queued','running','pause_requested','cancel_requested'))",
        _=>return Err("invalid action".into())
    };
    if db.execute(sql,params![now(),id,instance])?!=1{return Err("task state does not permit action".into())}
    status(id)
}
pub fn pause_instance(instance:&str)->R<()>{
    let db=store::open()?;init(&db)?;
    pause_on(&db,instance)?;
    Ok(())
}
fn pause_on(db:&Connection,instance:&str)->rusqlite::Result<usize>{
    db.execute("UPDATE cm_ipc SET state=CASE WHEN state='running' THEN 'pause_requested' ELSE 'paused' END,updated=? WHERE instance=? AND state IN ('queued','running')",params![now(),instance])
}
pub fn cancel(id:i64)->R<Value>{action(id,"cancel")}
pub fn pause(id:i64)->R<Value>{action(id,"pause")}
pub fn resume(id:i64)->R<Value>{action(id,"resume")}
pub fn instance()->&'static str { static ID:std::sync::OnceLock<String>=std::sync::OnceLock::new();ID.get_or_init(||format!("{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos())).as_str() }
pub struct Request{pub id:i64,pub op:String,pub args:Value}
fn due_request(db:&Connection,instance:&str,at:u64)->rusqlite::Result<Option<(i64,String,String)>> {
    db.query_row("SELECT id,op,args FROM cm_ipc WHERE instance=? AND state='queued'
        AND COALESCE(json_extract(result,'$.next_batch_at'),0)<=? ORDER BY id LIMIT 1",
        params![instance,at],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()
}
pub fn claim(instance:&str)->R<Option<Request>>{
    let mut db=store::open()?;init(&db)?;
    let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row=due_request(&tx,instance,now())?;
    let Some((id,op,raw))=row else{return Ok(None)};
    let args=serde_json::from_str::<Value>(&raw).unwrap_or_default();
    if !valid(&op,&args){tx.execute("UPDATE cm_ipc SET state='failed',updated=? WHERE id=?",params![now(),id])?;tx.commit()?;return Ok(None)}
    tx.execute("UPDATE cm_ipc SET state='running',result=NULL,updated=? WHERE id=?",params![now(),id])?;
    tx.commit()?;Ok(Some(Request{id,op,args}))
}
pub fn interrupted(id:i64)->bool{
    store::open().ok().and_then(|db|db.query_row("SELECT state FROM cm_ipc WHERE id=?",[id],|r|r.get::<_,String>(0)).ok()).is_none_or(|s|s!="running")
}
pub fn checkpoint(id:i64)->Value{store::open().ok().and_then(|db|db.query_row("SELECT progress FROM cm_ipc WHERE id=?",[id],|r|r.get::<_,Option<String>>(0)).ok()).flatten().and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_default()}
pub fn progress(id:i64,v:&Value){
    if let Ok(db)=store::open(){let _=db.execute("UPDATE cm_ipc SET progress=?,updated=? WHERE id=? AND state IN ('running','pause_requested','cancel_requested')",params![v.to_string(),now(),id]);}
}
pub fn finish(id:i64,v:Result<Value,String>){
    let (state,result)=match v {Ok(x)=>(if x["outcome"]=="partial"{"partial"}else{"complete"},x),Err(err)=>("failed",json!({"error":err.chars().take(180).collect::<String>(),"sent":0}))};
    if let Ok(db)=store::open(){let _=finish_on(&db,id,state,&result);}
}
fn finish_on(db:&Connection,id:i64,state:&str,result:&Value)->rusqlite::Result<usize>{
    // A successful bounded pass can yield the executor while the site cools down.
    // Never requeue authentication, verification, rate limits or uncertain pages.
    let mut result=result.clone();
    let sites=result["sites"].as_object();
    let ready=result["batches"].as_u64().is_some_and(|n|n>0 && n<=result["checked"].as_u64().unwrap_or(0)+8) && sites.is_some_and(|s| s.values().any(|v|v=="batch_limit" || v=="local_cooldown")
        && s.values().all(|v|v=="batch_limit" || v=="exhausted" || v=="local_cooldown"));
    let state=if state=="partial" && ready {
        result["next_batch_at"]=json!(now()+150);
        "queued"
    } else {state};
    let raw=result.to_string();
    let (state,raw)=if raw.len()<=65536{(state,raw)}else{("failed",json!({"error":"result exceeded storage bound"}).to_string())};
    db.execute("UPDATE cm_ipc SET state=CASE state WHEN 'pause_requested' THEN 'paused' WHEN 'cancel_requested' THEN 'cancelled' ELSE ? END,result=?,updated=? WHERE id=? AND state IN ('running','pause_requested','cancel_requested')",params![state,raw,now(),id])
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]
 fn batches_yield_and_only_continue_after_success(){
    let db=Connection::open_in_memory().unwrap();init(&db).unwrap();
    db.execute("INSERT INTO cm_ipc(pid,instance,op,args,state,created,updated) VALUES(1,'a','jobs_scan','{}','running',0,0)",[]).unwrap();
    let pass=json!({"batches":1,"sites":{"boss":"batch_limit","sxs":"exhausted"}});
    finish_on(&db,1,"partial",&pass).unwrap();
    assert!(due_request(&db,"a",now()+145).unwrap().is_none());
    assert_eq!(due_request(&db,"a",now()+151).unwrap().unwrap().0,1);
    assert_eq!(pause_on(&db,"a").unwrap(),1);
    assert!(due_request(&db,"a",u64::MAX/2).unwrap().is_none());
    assert_eq!(existing_scan(&db,"a",&json!({})).unwrap(),Some(1));
    assert_eq!(existing_scan(&db,"a",&json!({"city":"成都"})).unwrap(),None);
    db.execute("UPDATE cm_ipc SET state='running'",[]).unwrap();
    finish_on(&db,1,"partial",&json!({"batches":1,"sites":{"boss":"local_cooldown"}})).unwrap();
    assert!(due_request(&db,"a",now()+151).unwrap().is_some());
    for reason in ["verification","login_unknown","login_required","rate_limited","unsupported_detail","pagination_unverified"] {
        db.execute("UPDATE cm_ipc SET state='running'",[]).unwrap();
        finish_on(&db,1,"partial",&json!({"batches":1,"sites":{"boss":"batch_limit","sxs":reason}})).unwrap();
        assert!(due_request(&db,"a",now()+300).unwrap().is_none());
    }
 }
 #[test] fn allowlist_is_closed(){assert!(valid("jobs_scan",&json!({"site":"all","limit":50})));assert!(!valid("eval",&json!({"site":"all"})));assert!(!valid("jobs_scan",&json!({"site":"all","limit":501})));assert!(!valid("resume_inspect",&json!({"site":"all"})));assert!(!valid("login_refresh",&json!({"site":"boss","url":"https://elsewhere.invalid"})));}
 #[test] fn pause_wins_over_completion_and_does_not_touch_other_instance(){
 let db=Connection::open_in_memory().unwrap();init(&db).unwrap();
 for (id,instance,state) in [(1,"a","running"),(2,"a","queued"),(3,"b","running")]{
 db.execute("INSERT INTO cm_ipc(id,pid,instance,op,args,state,created,updated) VALUES(?,1,?,'jobs_scan','{}',?,0,0)",params![id,instance,state]).unwrap();}
 assert_eq!(pause_on(&db,"a").unwrap(),2);
 finish_on(&db,1,"complete",&json!({"sent":0})).unwrap();
 for (id,state) in [(1,"paused"),(2,"paused"),(3,"running")]{assert_eq!(db.query_row("SELECT state FROM cm_ipc WHERE id=?",[id],|r|r.get::<_,String>(0)).unwrap(),state);}
 assert_eq!(finish_on(&db,1,"complete",&json!({})).unwrap(),0);
 }
 #[test] fn summary_never_leaks_original_payload(){
 let v=safe_summary(json!({"args":{"target":"private"},"feed_ids":[1],"seen_urls":["https://private.invalid"],"error":"private details","checked":3,"sites":{"boss":"verification","sxs":"private"}}));
 assert_eq!(v,json!({"checked":3,"failure":"operation_failed","sites":{"boss":"verification"}}));
 }
 #[test] fn outreach_candidate_requires_complete_chat_evidence(){
 let base=json!({"site":"boss","route":"chat","state":"layout_observed","outreach":{"start_controls":0,"start_enabled":0,"continue_controls":0,"continue_enabled":0,"greeting_controls":0,"conversation_scopes":1,"modal_scopes":0,"scoped_editors":1,"scoped_send_controls":1,"scoped_send_enabled":1,"blocked_signal":false,"existing_chat_route":true,"prefill_candidate":true}});
 assert_eq!(public_layout_result(base.clone())["outreach"]["prefill_candidate"],true);
 for route in ["resume","job_detail","other_platform_page"]{let mut v=base.clone();v["route"]=json!(route);let r=public_layout_result(v);assert_eq!(r["outreach"]["prefill_candidate"],false);assert_eq!(r["outreach"]["existing_chat_route"],false);}
 for key in ["blocked_signal","modal_scopes","scoped_send_controls","conversation_scopes","scoped_editors","scoped_send_enabled","start_controls"]{
  let mut v=base.clone();v["outreach"].as_object_mut().unwrap().remove(key);
  let r=public_layout_result(v);assert_eq!(r["outreach"]["prefill_candidate"],false,"missing {key}");assert_eq!(public_layout_result(r)["outreach"]["prefill_candidate"],false,"repeat missing {key}");
  let mut v=base.clone();v["outreach"][key]=json!("0");assert_eq!(public_layout_result(v)["outreach"]["prefill_candidate"],false,"wrong type {key}");
 }
 let mut v=base.clone();v["outreach"]["blocked_signal"]=json!(true);assert_eq!(public_layout_result(v)["outreach"]["state"],"blocked");
 let mut v=base;v["outreach"]["scoped_send_controls"]=json!(0);assert_eq!(public_layout_result(v)["outreach"]["prefill_candidate"],false);
 }
 #[test] fn outreach_diagnostic_is_readonly_and_redacted(){
 let v=json!({"site":"boss","route":"job_detail","state":"layout_observed","outreach":{"start_controls":1,"scoped_editors":0,"prefill_candidate":true,"first_contact_preview_verified":true,"write_capable":true,"state":"start_action_requires_confirmation","hr":"SECRET","text":"SECRET","href":"https://private.invalid"}});
 let x=public_layout_result(v);assert_eq!(x["outreach"]["start_controls"],1);assert_eq!(x["outreach"]["prefill_candidate"],false);assert_eq!(x["outreach"]["write_capable"],false);assert_eq!(x["outreach"]["first_contact_preview_verified"],false);assert!(!x.to_string().contains("SECRET"));assert!(!x.to_string().contains("private.invalid"));
 }
 #[test] fn modal_probe_cannot_expose_private_content_or_imply_send(){
     let v=json!({"site":"boss","route":"job_detail","state":"layout_observed","modal_probe":{"site":"boss","route":"job_detail","state":"read_only_observation","write_capable":true,"receipt_verified":true,"history_complete":true,"controls":{"editor_count":1,"private":"SECRET"},"messages":{"visible_rows":2,"expected_own_exact":1,"body":"SECRET"},"recipient":"SECRET"}});
     let out=public_layout_result(v);assert_eq!(out["modal_probe"]["controls"]["editor_count"],1);assert_eq!(out["modal_probe"]["write_capable"],false);assert_eq!(out["modal_probe"]["receipt_verified"],false);assert!(!out.to_string().contains("SECRET"));assert!(out["modal_probe"]["messages"]["expected_own_exact"].is_null());
 }
 #[test] fn schema_only_creates_task_table(){let db=Connection::open_in_memory().unwrap();init(&db).unwrap();assert_eq!(db.query_row("SELECT count(*) FROM cm_ipc",[],|r|r.get::<_,u64>(0)).unwrap(),0);}
}
