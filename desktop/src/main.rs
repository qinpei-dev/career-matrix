#![windows_subsystem = "windows"]
mod assistant;
mod local_ipc;
mod engine;
mod single_window;
mod matching;
mod queue;
mod workflow;
mod resume_online;
mod resume_import;
mod follow_policy;
mod greet_approval;
use careermatrix_bridge::store::{self, now};
use careermatrix_bridge::{actions, profile};
use engine::*;
use serde_json::{json, Value};
use std::{
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, RunEvent, WebviewWindow, WebviewWindowBuilder,
};
fn trusted_main_origin(url: &tauri::Url) -> bool {
    url.username().is_empty() && url.password().is_none()
        && url.port().is_none()
        && matches!((url.scheme(),url.host_str()),
           ("tauri",Some("localhost"))|("http"|"https",Some("tauri.localhost")))
}
fn check(w: &WebviewWindow) -> R<()> {
    if w.label()=="main" && w.url().is_ok_and(|url|trusted_main_origin(&url)) {
        Ok(())
    } else {
        Err("拒绝外部页面".into())
    }
}
#[tauri::command]
fn cm_task(window:WebviewWindow,app:AppHandle,op:String,payload:Value)->R<Value>{
    check(&window)?;
    let obj=payload.as_object().ok_or("任务参数错误")?;
    match op.as_str(){
        "list" if obj.is_empty()=>local_ipc::list_recent().map_err(|_|"任务列表暂不可用".into()),
        "privacy" if obj.is_empty()=>Ok(store::privacy_status()),
        "start" if obj.len()==2 && obj.contains_key("site") && obj.contains_key("limit")=>{
            let site=payload["site"].as_str().filter(|x|matches!(*x,"boss"|"sxs"|"all")).ok_or("请选择平台")?;
            let limit=payload["limit"].as_u64().filter(|x|(1..=50).contains(x)).ok_or("数量必须为1至50")?;
            {
                let shared=app.state::<Shared>();let s=shared.lock().unwrap();
                if s.busy || s.enabled.iter().any(|v|*v) || s.stopping || s.ipc_pausing{
                    return Err("请先暂停旧巡检或等待当前操作结束".into());
                }
            }
            let p=profile::read()?;
            profile::search(&p).ok_or("请先填写求职方向、城市和关键词")?;
            let mut request=json!({"site":site,"limit":limit});
            for key in ["city","target","keywords"]{
                if p[key].is_string(){request[key]=p[key].clone();}
            }
            local_ipc::submit("jobs_scan",&request).map_err(|_|"任务未创建：已有任务、程序忙碌或参数不合规，请检查任务面板".into())
        },
        "pause"|"resume"|"cancel" if obj.len()==1 && obj.contains_key("request_id")=>{
            let id=payload["request_id"].as_i64().filter(|x|*x>0).ok_or("无效任务编号")?;
            let v=local_ipc::status(id).map_err(|_|"任务不存在")?;
            if v["op"]!="jobs_scan"{return Err("只可操作岗位采集任务".into())}
            let result=match op.as_str(){"pause"=>local_ipc::pause(id),"resume"=>local_ipc::resume(id),_=>local_ipc::cancel(id)}
                .map_err(|_|"该任务状态不允许此操作，请刷新后查看")?;
            Ok(json!({"request_id":id,"state":result["state"],"sent":0}))
        },
        _=>Err("不支持的任务操作".into())
    }
}

#[derive(Default)]
struct ResumeDraft(Mutex<Option<ResumeCandidate>>);
struct ResumeCandidate { id:String, original:Value, fields:Value, source:std::path::PathBuf, source_sha256:String, created:Instant }
fn local_candidate_patch(base:&Value,fields:&Value,keys:&[Value])->R<Value>{
    if keys.is_empty()||keys.len()>6{return Err("请选择要采用的资料字段".into())}
    let mut next=base.clone();let mut seen=std::collections::BTreeSet::new();
    for key in keys{
        let k=key.as_str().filter(|k|matches!(*k,"name"|"education"|"target"|"city"|"keywords"|"facts")).ok_or("不支持的导入字段")?;
        if !seen.insert(k){return Err("重复字段".into())}
        let v=fields[k]["value"].as_str().filter(|v|!v.trim().is_empty()).ok_or("候选字段不可用")?;
        // Only exact, evidence-backed candidates displayed in the user's local preview.
        if !fields[k]["evidence"].is_object() || fields[k]["status"]!="candidate" || !matches!(fields[k]["confidence"].as_str(),Some("high"|"medium")) {return Err("候选字段缺少证据".into())}
        next[k]=json!(v);
    }
    Ok(next)
}
#[tauri::command]
async fn cm_resume(window:WebviewWindow,app:AppHandle,op:String,payload:Value)->R<Value>{
    check(&window)?;
    tauri::async_runtime::spawn_blocking(move || cm_resume_dispatch(&app,&op,&payload)).await.map_err(|_|"简历处理未完成".to_string())?
}
fn cm_resume_dispatch(app:&AppHandle,op:&str,payload:&Value)->R<Value>{
    let obj=payload.as_object().ok_or("简历操作参数错误")?;
    match op{
        "open"|"layout"|"inspect" if obj.len()==1=>{
            let site=payload["site"].as_str().filter(|s|matches!(*s,"boss"|"sxs")).ok_or("请选择平台")?;
            let request_op=match op{"open"=>"resume_open","layout"=>"page_layout",_=>"resume_inspect"};
            local_ipc::submit(request_op,&json!({"site":site})).map_err(|_|"本地页面任务无法创建，请检查状态".into())
        }
        "result" if obj.len()==1=>{
            let id=payload["request_id"].as_i64().filter(|n|*n>0).ok_or("任务编号无效")?;
            let v=local_ipc::status(id).map_err(|_|"任务不存在")?;
            match v["op"].as_str(){
                Some("resume_inspect")=>resume_online::run(&["inspect".into(),"--request".into(),id.to_string()]).map_err(|_|"资料读取失败".into()),
                Some("resume_open"|"page_layout")=>local_ipc::public_page_request(v).map_err(|_|"页面结果站点不一致或无法验证".into()),
                _=>Err("不是简历诊断任务".into())
            }
        }
        "versions" if obj.is_empty()=>resume_import::versions().map_err(|_|"已登记简历不可用".into()),
        "import" if obj.len()==1=>{
            let original=profile::read()?;
            let path=if let Some(p)=payload["path"].as_str(){std::path::PathBuf::from(p)}else if let Some(id)=payload["version_id"].as_str(){
                resume_import::registered_path(id).map_err(|_|"已登记简历不可用或内容已变化")?
            }else{return Err("请选择本地简历".into())};
            let mut result=resume_import::preview(&path).map_err(|_|"简历提取失败；仅支持本地 PDF/Word 可读文字".to_string())?;
            let id=format!("{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
            let sha=result["source_sha256"].as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or("简历来源无法验证")?.to_owned();
            let fields=result["fields"].clone();
            if !fields.is_object(){return Err("候选格式异常".into())}
            result["candidate_id"]=json!(id);result["online_updated"]=json!(false);
            let drafts=app.state::<ResumeDraft>();
            *drafts.0.lock().map_err(|_|"候选缓存不可用")?=Some(ResumeCandidate{id,original,fields,source:path,source_sha256:sha,created:Instant::now()});
            Ok(result)
        }
        "apply_local" if obj.len()==3 && payload["confirm"]==true=>{
            let id=payload["candidate_id"].as_str().ok_or("候选已失效，请重新提取")?;
            let keys=payload["keys"].as_array().ok_or("请选择字段")?;
            let drafts=app.state::<ResumeDraft>();
            let mut lock=drafts.0.lock().map_err(|_|"候选缓存不可用")?;
            let snapshot=lock.as_ref().filter(|s|s.id==id&&s.created.elapsed().as_secs()<900).ok_or("候选已失效，请重新提取")?;
            resume_import::verify_source(&snapshot.source,&snapshot.source_sha256).map_err(|_|"简历源文件已变化，请重新提取")?;
            let next=local_candidate_patch(&snapshot.original,&snapshot.fields,keys)?;
            profile::save_if_unchanged(&snapshot.original,&next)?;
            *lock=None;
            Ok(json!({"saved":true,"local_only":true,"online_updated":false,"changed_fields":keys,"applied_keys":keys}))
        }
        _=>Err("该操作尚未获验证；禁止自动线上写入".into())
    }
}
#[tauri::command]
fn snapshot(window: WebviewWindow, app: AppHandle) -> R<Value> {
    check(&window)?;
    let s = app.state::<Shared>().lock().unwrap().clone();
    let db = store::open().map_err(|_| "本地队列不可用")?;
    let account = profile::read()?;
    let history = actions::history(&db).map_err(|_| "无法读取跟进记录")?;
    let mut stmt=db.prepare("SELECT rowid,payload,created,pinned,done FROM feed ORDER BY pinned DESC,created DESC LIMIT 300").map_err(|_|"队列读取失败")?;
    let items: Vec<Value> = stmt
        .query_map([], |r| {
            let mut item: Value =
                serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(json!({}));
            item["id"] = json!(r.get::<_, i64>(0)?);
            item["at"] = json!(r.get::<_, i64>(2)?);
            item["pin"] = json!(r.get::<_, bool>(3)?);
            item["done"] = json!(r.get::<_, bool>(4)?);
            Ok(item)
        })
        .map_err(|_| "读取队列失败")?
        .flatten()
        .collect();
    let mut logs = db
        .prepare("SELECT site,note,created FROM log ORDER BY rowid DESC LIMIT 40")
        .map_err(|_| "日志不可用")?;
    let events:Vec<_>=logs.query_map([],|r|Ok(json!({"site":r.get::<_,String>(0)?,"note":r.get::<_,String>(1)?,"at":r.get::<_,i64>(2)?}))).map_err(|_|"读取失败")?.flatten().collect();
    // The desktop and cm queue read the identical local queue projection.
    // Do not fabricate zero counts from a chat-only view.
    let mut queue=queue::snapshot(&db).map_err(|_|"本地待确认队列不可用")?;
    let chats=items.iter().filter(|r|r["kind"]=="chat").map(|r|{
        let info=queue::route_chat(r["title"].as_str().unwrap_or(""));
        json!({"source":"feed","id":r["id"],"intent":info["intent"],"kind":"chat"})
    }).collect::<Vec<_>>();
    if let Some(q)=queue["items"].as_array_mut(){
        for chat in chats{if !q.iter().any(|x|x["source"]=="feed"&&x["id"]==chat["id"]){q.push(chat)}}
    }

    let tracking=tracking_index();
    let mut checks=resume_checks();
    if let Some(contacts)=tracking["contacts"].as_object(){
        for (id,c) in contacts {
            if !checks[id].is_object(){checks[id]=json!({"state":"unknown"});}
            checks[id]["greeted"]=c["greeted"].clone();
            checks[id]["title"]=c["title"].clone();
            checks[id]["contactAt"]=c["at"].clone();
        }
    }
    Ok(
        json!({"login":[login_status(0),login_status(1)],"tracking":{"discovered":tracking["discovered"],"listings":tracking["listings"]},"resumeChecks":checks,"outreach":assistant::outreach_summary(&tracking,store::now()),"queue":queue,"resources":runtime_snapshot(&app,&s),"accounts":SITES.map(|site|app.get_webview_window(&format!("{site}-account")).is_some()),"portable":store::root().join("portable.txt").is_file(),"profile":account,"history":history,"source":s.source,"enabled":s.enabled,"notes":s.notes,"next":s.next,"round":s.round,"busy":s.busy,"items":items,"events":events}),
    )
}
#[tauri::command]
async fn control(window: WebviewWindow, app: AppHandle, op: String, arg: String) -> R<()> {
    check(&window)?;
    let accepted_epoch={
        let shared=app.state::<Shared>();
        let state=shared.lock().unwrap();
        if state.stopping{return Err("正在退出".into());}
        state.epoch
    };
    tauri::async_runtime::spawn_blocking(move || -> R<()> {
        let shared = app.state::<Shared>();
        let source = shared.lock().unwrap().source.clone();
        if op=="login_check" {
            let i=SITES.iter().position(|x|*x==arg).ok_or("无效平台")?;
            if app.state::<Shared>().lock().unwrap().stopping{return Err("正在退出".into())}
            return detect_login(&app,i,accepted_epoch,true)
        }
        if op=="close_account" && SITES.contains(&arg.as_str()){
            return engine::close_account(&app, &arg);
        }
        if op == "open" {
            let i = if safe(0, &arg) { 0 } else { 1 };
            return open(&app, i, &arg, &source);
        }
        if op == "resume" && source == "ego" {
            return resume();
        }
        if op == "folder" {
            let path = store::root().join("extension");
            std::process::Command::new("explorer.exe")
                .arg(path)
                .spawn()
                .map_err(|_| "无法打开目录")?;
            return Ok(());
        }
        if op == "recheck" {
            let id = arg.parse::<i64>().map_err(|_| "无效编号")?;
            let link: String = store::open()
                .and_then(|db| {
                    db.query_row(
                        "SELECT k FROM feed WHERE rowid=? AND json_extract(payload,'$.partial')=1",
                        [id],
                        |r| r.get(0),
                    )
                })
                .map_err(|_| "岗位已更新")?;
            let reason = engine::recheck(&app, &link, accepted_epoch)?;
            if !reason.is_empty() {
                return Err(reason);
            }
            return Ok(());
        }
        if matches!(op.as_str(), "pin" | "done") {
            let id = arg.parse::<i64>().map_err(|_| "记录无效")?;
            let sql = if op == "pin" {
                "UPDATE feed SET pinned=1-pinned WHERE rowid=?"
            } else {
                "UPDATE feed SET done=1-done WHERE rowid=?"
            };
            store::open()
                .and_then(|db| db.execute(sql, [id]))
                .map_err(|_| "未能更新")?;
            return Ok(());
        }
        if op == "stop" {
            pause(&app);
            return Ok(());
        }
        if op == "source" && arg != "desktop" { return Err("本版本只使用内置 WebView2 执行器".into()); }
        if op == "source" && arg == "desktop" {
            let previous = {
                let mut s = shared.lock().unwrap();
                let epoch = s.cancel("等待开始");
                s.source = arg;
                epoch
            };
            wake_scheduler(&app);
            close_background(&app, previous);
            return Ok(());
        }
        let mut s = shared.lock().unwrap();
        match op.as_str() {
            "start" => {
                if s.stopping { return Err("正在退出".into()); }
                if s.epoch!=accepted_epoch {return Err("状态已变化，请重试".into());}
                if profile::search(&profile::read()?).is_none() {
                    return Err("请先填写个人资料".into());
                }
                if s.source!="desktop" {
                    return Err("无人值守仅支持内置浏览器只读巡检；其他浏览器请本人操作".into());
                }
                if s.busy {
                    return Err("请等待当前检查结束".into());
                }
                if !SITES.contains(&arg.as_str()) && arg != "all" {
                    return Err("平台无效".into());
                }
                if !s.enabled.contains(&true) {
                    s.epoch += 1;
                }
                for i in 0..2 {
                    if arg == "all" || arg == SITES[i] {
                        s.enabled[i] = true;
                        s.notes[i] = "排队中".into();
                    }
                }
                s.next = now();
            }
            _ => return Err("未知操作".into()),
        }
        drop(s);
        wake_scheduler(&app);
        Ok(())
    })
    .await
    .map_err(|_| "工作线程已退出")?
}
#[tauri::command]
async fn universal(window: WebviewWindow, app: AppHandle, kind: String, text: String) -> R<String> {
    check(&window)?;
    if text.trim().is_empty() || text.len() > 5000 {
        return Err("请检查输入长度".into());
    }
    let accepted_epoch={
        let shared=app.state::<Shared>();
        let state=shared.lock().unwrap();
        if state.stopping{return Err("正在退出".into());}
        state.epoch
    };
    tauri::async_runtime::spawn_blocking(move || match kind.as_str() {
        "job" => import_job(&app, &text, accepted_epoch),
        "chat" | "reply" => {
            let result = draft("chat", &text)?;
            if kind == "reply" && result["match"] != true {
                return Err(result["reason"].as_str().unwrap_or("不建议回复").into());
            }
            let key = if result["match"] == true {
                "body"
            } else {
                "reason"
            };
            Ok(result[key].as_str().unwrap_or("").to_string())
        }
        _ => Err("类型无效".into()),
    })
    .await
    .map_err(|_| "分析失败")?
}
fn run_round(app: AppHandle, task: State) {
    // RAII ensures a panic cannot leave the coordinator permanently busy.
    struct RoundFinished(AppHandle,u64);
    impl Drop for RoundFinished {
        fn drop(&mut self) {
            let shared=self.0.state::<Shared>();
            let mut s=shared.lock().unwrap_or_else(|e|e.into_inner());
            s.busy=false;
            if s.epoch==self.1 {
                s.next=s.next.max(now()+GAP);
            }
            drop(s);
            wake_scheduler(&self.0);
        }
    }
    let _finished=RoundFinished(app.clone(),task.epoch);
    for i in 0..2 {
        if !task.enabled[i] { continue; }
        {
            let shared=app.state::<Shared>();
            let mut s=shared.lock().unwrap();
            if s.stopping || s.epoch!=task.epoch { break; }
            s.notes[i]="检查中…".into();
        }
        wake_scheduler(&app);
        let result=cycle(&app,i,task.round-1,&task.source,task.epoch);
        let note=match &result { Ok(x)|Err(x)=>x.clone() };
        {
            let shared=app.state::<Shared>();
            let mut s=shared.lock().unwrap();
            if s.stopping || s.epoch!=task.epoch { break; }
            log(i,&note);
            s.notes[i]=note;
            if std::env::args().any(|a|a=="--boss-once") && task.enabled==[true,false] {
                s.enabled[i]=false;
            } else if result.is_err() {
                s.enabled[i]=false;
                s.failures[i]=0;
                s.notes[i].push_str("；已停止该平台，请核实后恢复");
            } else {
                s.failures[i]=0;
            }
        }
        wake_scheduler(&app);
    }
}
fn heartbeat_interval(s:&State, windows:usize)->u64 {
    if s.busy { 10 }
    else if s.enabled.contains(&true) || windows>0 { 30 }
    else { 60 }
}
fn take_due_round(s:&mut State, at:u64)->Option<State> {
    if s.stopping || s.busy || !s.enabled.contains(&true) || s.next>at {return None;}
    s.next=at.saturating_add(GAP);
    s.busy=true;
    s.round+=1;
    Some(s.clone())
}
fn runtime_snapshot(app:&AppHandle, s:&State)->Value {
    let views=app.webview_windows();
    json!({
        "pid":std::process::id(), "ipc_version":local_ipc::VERSION, "ipc_instance":local_ipc::instance(),
        "enabled":s.enabled,"busy":s.busy,"source":s.source,"notes":s.notes,
        "next":s.next,"round":s.round,"stopping":s.stopping,
        "heartbeat_interval_s":heartbeat_interval(s,views.len()),
        "webview_count":views.len(),"main_open":views.contains_key("main"),
        "account_windows":views.keys().filter(|k|k.ends_with("-account")).count(),
        "background_windows":views.keys().filter(|k|k.contains("-scout-")||k.contains("-import-")).count()
    })
}
fn clear_runtime(db: &rusqlite::Connection) {
    // A normal quit must not leave a stale running heartbeat. PID filter
    // avoids removing a row published by another instance.
    let _=db.execute("DELETE FROM cm_runtime WHERE id=1 AND json_extract(value,'$.pid')=?",
        [std::process::id()]);
}
fn run_loop(app:AppHandle) {
    thread::spawn(move || {
        let mut db=None;
        let mut last_payload=None;
        let mut next_heartbeat=Instant::now();
        let mut stopping_since=None::<Instant>;
        loop {
            let wake=app.state::<SchedulerWake>();
            let revision=wake.revision();
            let shared=app.state::<Shared>();
            // Only one coordinator admits a worker. Pause/cancel invalidates
            // its generation, and busy remains set until its cleanup finishes.
            let current=shared.lock().unwrap().ipc_task;
            if current.is_some_and(local_ipc::interrupted) {
                let mut s=shared.lock().unwrap();
                if s.ipc_task==current {s.epoch=s.epoch.wrapping_add(1);}
            }
            let admission={let s=shared.lock().unwrap();if !s.stopping&&!s.busy&&!s.ipc_pausing{Some(s.epoch)}else{None}};
            let mut request=admission.and_then(|_|local_ipc::claim(local_ipc::instance()).ok().flatten());
            let mut rejected=None;
            let (s,task)={
                let mut s=shared.lock().unwrap_or_else(|e|e.into_inner());
                if let Some(r)=request.as_ref(){
                    if !s.stopping&&!s.busy&&!s.ipc_pausing&&admission==Some(s.epoch){
                        s.busy=true;s.ipc_task=Some(r.id);
                    }else{rejected=request.take();}
                }
                let task=take_due_round(&mut s,now());
                (s.clone(),task)
            };
            if let Some(r)=rejected{
                if app.state::<Shared>().lock().unwrap().ipc_pausing{let _=local_ipc::pause_instance(local_ipc::instance());}
                local_ipc::finish(r.id,Err("desktop changed before request start".into()));
            }
            if let Some(r)=request {
                let app=app.clone();
                let epoch=s.epoch;
                thread::spawn(move||{
                    let value=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||match r.op.as_str(){
                        "login_refresh"=>engine::ipc_login(&app,&r.args,epoch),
                        "login_open"=>engine::ipc_open_account(&app,&r.args,epoch),
                        "resume_open"=>engine::ipc_open_resume(&app,&r.args,epoch),
                        "page_layout"=>engine::ipc_page_layout(&app,&r.args,epoch),
                        "job_intro"=>workflow::job_intro(&app,&r.args,epoch),
                        "jobs_scan"=>engine::ipc_scan(&app,r.id,&r.args,epoch),
                        "resume_inspect"=>engine::ipc_resume(&app,&r.args,epoch),
                        _=>Err("invalid request".into()),
                    })).unwrap_or_else(|_|Err("worker failed".into()));
                    // If native pause races the worker's last callback, settle
                    // the request as paused rather than report a false complete.
                    if app.state::<Shared>().lock().unwrap().ipc_pausing{let _=local_ipc::pause_instance(local_ipc::instance());}
                    local_ipc::finish(r.id,value);
                    let shared=app.state::<Shared>();
                    let mut s=shared.lock().unwrap_or_else(|e|e.into_inner());
                    s.busy=false;s.ipc_task=None;s.next=s.next.max(now()+GAP);
                    drop(s);
                    wake_scheduler(&app);
                });
            }
            if let Some(task)=task {
                let app=app.clone();
                thread::spawn(move||run_round(app,task));
            }
            // Shutdown is coordinated instead of blocking the Tauri UI thread.
            // Give the cancelled worker a short opportunity to kill its own
            // Ego child/finish cleanup, without waiting for a remote operation.
            if s.stopping {
                let started=*stopping_since.get_or_insert_with(Instant::now);
                if !s.busy || started.elapsed()>=Duration::from_secs(2) {
                    if db.is_none() { db=store::open().ok(); }
                    if let Some(conn)=db.as_ref() { clear_runtime(conn); }
                    app.exit(0);
                    return;
                }
                wake.wait_since(revision, Duration::from_secs(2).saturating_sub(started.elapsed()));
                continue;
            }
            let payload=runtime_snapshot(&app,&s);
            let interval=Duration::from_secs(payload["heartbeat_interval_s"].as_u64().unwrap_or(60));
            let due=Instant::now()>=next_heartbeat;
            let changed=last_payload.as_ref()!=Some(&payload);
            if changed && last_payload.is_some() {
                if let Some(w)=app.get_webview_window("main") {
                    let _=w.eval("window.dispatchEvent(new Event('matrix-change'))");
                }
            }
            if due || changed {
                if db.is_none(){db=store::open().ok();}
                let published=db.as_ref().is_some_and(|conn|
                    conn.execute("INSERT OR REPLACE INTO cm_runtime VALUES(1,?,?)",
                        rusqlite::params![now(),payload.to_string()]).is_ok());
                if published {
                    last_payload=Some(payload);
                    next_heartbeat=Instant::now()+interval;
                } else {
                    // A transient SQLite lock/open error does not terminate
                    // scheduling or cause an expensive tight retry loop.
                    db=None;
                    next_heartbeat=Instant::now()+Duration::from_secs(10);
                }
            }
            // Sleep until the earlier of the next eligible search or heartbeat.
            // With no active worker and no enabled sites only the sparse
            // heartbeat remains; all commands signal the same condition variable.
            let mut timeout=next_heartbeat.saturating_duration_since(Instant::now());
            if !s.busy && s.enabled.contains(&true) {
                timeout=timeout.min(Duration::from_secs(s.next.saturating_sub(now())));
            }
            wake.wait_since(revision,timeout.min(Duration::from_secs(2)));
        }
    });
}
// Main webview is created on demand, and native Close destroys it. The
// tray and scheduler live independently of the webview.
#[derive(Default)]
struct MainOpening(AtomicBool);
fn low_memory(w:&WebviewWindow) {
    #[cfg(windows)]
    let _=w.with_webview(|view| {
        use windows_core::Interface;
        use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_19,COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW};
        // Tauri owns the WebView and invokes this on its UI thread. Optional on older runtimes.
        unsafe {
            if let Ok(core)=view.controller().CoreWebView2().and_then(|v|v.cast::<ICoreWebView2_19>()){
                let _=core.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
        }
    });
}
fn create_main(app: &AppHandle, visible: bool) -> R<WebviewWindow> {
    let config=app.config().app.windows.iter().find(|w|w.label=="main").ok_or("主窗口配置缺失")?;
    WebviewWindowBuilder::from_config(app, config).map_err(|_|"主窗口配置无效")?
        .visible(visible).focused(visible).build().map_err(|_|"主窗口无法创建".into())
}
fn front(app: &AppHandle) {
    if app.state::<Shared>().lock().unwrap().stopping {return;}
    let opening = app.state::<MainOpening>();
    if opening.0.swap(true, Ordering::AcqRel) {
        return;
    }
    let app = app.clone();
    thread::spawn(move || {
        if let Some(w) = app.get_webview_window("main") {
            show(&w);
        } else if let Ok(w)=create_main(&app,true) {
            low_memory(&w);
            if app.state::<Shared>().lock().unwrap().stopping {
                let _=w.destroy();
            } else {
                show(&w);
            }
        }
        app.state::<MainOpening>().0.store(false, Ordering::Release);
        wake_scheduler(&app);
    });
}
fn pause(app: &AppHandle) {
    workflow::stop_chat();
    let previous={
        let shared=app.state::<Shared>();let mut s=shared.lock().unwrap();
        s.ipc_pausing=true;s.cancel("已暂停")
    };
    wake_scheduler(app);close_background(app,previous);
    let a=app.clone();
    thread::spawn(move||{
        let result=local_ipc::pause_instance(local_ipc::instance());
        let shared=a.state::<Shared>();let mut s=shared.lock().unwrap();
        if result.is_ok(){s.ipc_pausing=false;}else{s.notes=["本地任务暂停未确认，停止接入".into(),"本地任务暂停未确认，停止接入".into()];}
        drop(s);wake_scheduler(&a);
    });
}
fn request_shutdown(app:&AppHandle) {
    workflow::stop_chat();
    let previous={
        let shared=app.state::<Shared>();
        let mut s=shared.lock().unwrap();
        if s.stopping{return;}
        s.stopping=true;
        s.cancel("正在退出")
    };
    close_background(app,previous);
    wake_scheduler(app);
}
fn headless(args: &[String]) -> bool {
    args.iter().any(|x| x == "--boss-start" || x == "--boss-review" || x == "--boss-once" || x == "--start" || x == "--pause" || x == "--shutdown")
}
#[tauri::command]
fn assistant_path(window:WebviewWindow)->R<String>{
    check(&window)?;
    Ok(std::env::current_exe().map_err(|_|"无法定位程序")?.with_file_name("cm.exe").display().to_string())
}
fn main() {
    // Retired legacy file protocol bypasses the single execution owner.
    if std::env::args().any(|a|a=="--boss-review") { std::process::exit(2); }
    if std::env::args().any(|a| a == "--check-empty") {
        let p = profile::read().expect("profile");
        let db = store::open().expect("local storage");
        let count: u64 = db
            .query_row("select count(*) from feed", [], |r| r.get(0))
            .unwrap();
        let clean = p == json!({}) && actions::history(&db).unwrap().is_empty() && count == 0;
        std::process::exit(if clean { 0 } else { 2 })
    }
    let state: Shared = Arc::new(Mutex::new(State::default()));
    if std::env::args().any(|a| a == "--pause") {
        state.lock().unwrap().notes=["已暂停".into(),"已暂停".into()];
    }
    let boss_once = std::env::args().any(|a| a == "--boss-once");
    let boss_only=std::env::args().any(|a|a=="--boss-start");
    if (boss_only || boss_once || std::env::args().any(|a| a == "--start"))
        && profile::read()
            .ok()
            .and_then(|p| profile::search(&p))
            .is_some()
    {
        let mut init = state.lock().unwrap();
        init.enabled = [true, !boss_once && !boss_only];
        if let Ok(db) = store::open() {
            init.next = db
                .query_row("SELECT COALESCE(MAX(until),0) FROM leases", [], |r| {
                    r.get::<_, u64>(0)
                })
                .unwrap_or(0)
                .max(now());
            init.round = db
                .query_row("SELECT count(*) FROM log WHERE site='boss'", [], |r| {
                    r.get::<_, u64>(0)
                })
                .unwrap_or(0);
        }
    }
    let mut context=tauri::generate_context!();
    if headless(&std::env::args().collect::<Vec<_>>()) && !std::env::args().any(|a|a=="--restore-boss") {
        // Do not create an invisible WebView2: hidden is not unloaded.
        if let Some(w) = context.config_mut().app.windows.first_mut() {
            w.create = false;
        }
    }
    if store::root().join("portable.txt").is_file(){
        use std::hash::{Hash,Hasher};
        let mut h=std::collections::hash_map::DefaultHasher::new();
        store::root().hash(&mut h);
        context.config_mut().identifier=format!("dev.qinpei.careermatrix.p{:x}",h.finish());
    }
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            match args.get(1).map(String::as_str) {
                Some("--pause") => pause(app),
                Some("--shutdown") => request_shutdown(app),
                Some("--start"|"--boss-start") => {
                    let shared = app.state::<Shared>();
                    let mut s = shared.lock().unwrap();
                    if !s.stopping && s.source=="desktop"
                        && profile::read().ok().and_then(|p| profile::search(&p)).is_some()
                    {
                        if !s.enabled.contains(&true) {
                            // Re-enabling cannot start another worker while a cancelled
                            // worker drains; run_loop enforces busy independently.
                            s.next = now();
                            s.epoch += 1;
                            s.notes = ["排队中".into(), "排队中".into()];
                        }
                        s.enabled = [true, args[1]=="--start"];
                    }
                    drop(s);
                    wake_scheduler(app);
                    // Invalid/unconfigured --start never steals focus.
                }
                _ => front(app),
            }
        }))
        .manage(state)
        .manage(MainOpening::default())
        .manage(SchedulerWake::default())
        .manage(PageOperations::default())
        .manage(ResumeDraft::default())
        .invoke_handler(tauri::generate_handler![assistant_path,snapshot, control, universal,workflow::workflow,cm_task,cm_resume])
        .setup(|app| {
            if let Some(w)=app.get_webview_window("main"){low_memory(&w);}
            if std::env::args().any(|x|x=="--shutdown") {
                // No existing instance handled this command; no GUI, no
                // background worker, and no new heartbeat is needed.
                if let Ok(db)=store::open() {
                    let _=db.execute("DELETE FROM cm_runtime WHERE id=1",[]);
                }
                app.handle().exit(0);
                return Ok(());
            }
            let open = MenuItem::with_id(app, "open", "打开 CareerMatrix", true, None::<&str>)?;
            let pause_item = MenuItem::with_id(app, "pause", "暂停桌面巡检", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &pause_item, &quit])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("CareerMatrix 3.0")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "quit" => request_shutdown(app),
                    "open" => front(app),
                    "pause" => pause(app),
                    _ => (),
                })
                .on_tray_icon_event(|tray, e| {
                    if matches!(e, TrayIconEvent::DoubleClick { .. }) {
                        front(tray.app_handle())
                    }
                })
                .build(app)?;
            if std::env::args().any(|x|x=="--diagnose"){
                if let Some(window)=app.get_webview_window("main") {
                thread::spawn(move||{
                  thread::sleep(Duration::from_secs(4));
                  let _=window.eval_with_callback("(()=>{document.querySelector('#assistant').click();document.querySelector('[data-tab=jobs]').click();const jobControl=!!document.querySelector('article[aria-label] details');document.querySelector('[data-tab=chat]').click();const draftControl=!!document.querySelector('article textarea[aria-label]');const desk=!document.querySelector('#aiDesk').hidden;document.querySelector('#leaveDesk').click();document.querySelector('[data-tab=platforms]').click();document.querySelector('[data-page=home]').click();return ({found:document.querySelector('#found').textContent,contacted:document.querySelector('#contacted').textContent,delivered:document.querySelector('#delivered').textContent,active:!document.querySelector('#toggle').disabled,quick:!!document.querySelector('#quick').onsubmit,desk,jobControl,draftControl,assistant:!!document.querySelector('#assistant').onclick,engine:document.querySelector('[name=engine]').value,sources:document.querySelector('#source').length,sites:document.querySelectorAll('.site').length,menu:document.querySelectorAll('nav button').length,overflow:document.documentElement.scrollWidth>innerWidth,feed:!!document.querySelector('#feed>*'),profile:!!document.querySelector('#profile').onclick,workflow:!!document.querySelector('#approve').onclick,emptyProfile:document.querySelector('#person').textContent==='我的求职资料',emptyHistory:document.querySelector('#feed .empty')!==null})})()",|result|{let _=std::fs::write(store::root().join("desktop/ui-check.log"),result);});
                });
                }
            }
            if std::env::args().any(|x|x=="--tray-check"){
                if let Some(w)=app.get_webview_window("main") {
                    let app=app.handle().clone();
                    thread::spawn(move||{
                        thread::sleep(Duration::from_secs(5));
                        let _=w.close();
                        drop(w);
                        thread::sleep(Duration::from_secs(2));
                        let unloaded=app.get_webview_window("main").is_none();
                        front(&app);
                        thread::sleep(Duration::from_secs(2));
                        let restored=app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(false));
                        let _=std::fs::write(store::root().join("desktop/tray-check.log"),format!("unloaded={unloaded}, restored={restored}"));
                    });
                }
            }
            // Explicit, local-only diagnostic: construct the same main WebView
            // hidden, then close it natively. No website navigation, focus, or
            // scheduler start; lets an operator measure OS process reclamation.
            if std::env::args().any(|x|x=="--pause") && std::env::args().any(|x|x=="--verify-unload") {
                let app=app.handle().clone();
                thread::spawn(move||{
                    thread::sleep(Duration::from_secs(2));
                    let opening=app.state::<MainOpening>();
                    if opening.0.swap(true,Ordering::AcqRel) {return;}
                    if let Ok(w)=create_main(&app,false) {
                        wake_scheduler(&app);
                        thread::sleep(Duration::from_secs(8));
                        let _=w.close();
                        drop(w);
                    }
                    opening.0.store(false,Ordering::Release);
                });
            }
            if std::env::args().any(|a|a=="--restore-boss") {
                let h=app.handle().clone();
                thread::spawn(move||{let _=engine::open(&h,0,"https://www.zhipin.com/","desktop");});
            }
            if std::env::args().any(|a|a=="--check-sxs-login"){
                let h=app.handle().clone();
                thread::spawn(move||{
                    let epoch=h.state::<Shared>().lock().unwrap().epoch;
                    let _=engine::detect_login(&h,1,epoch,true);
                });
            }
            run_loop(app.handle().clone());
            Ok(())
        })
        .build(context);
    if let Ok(app) = app {
        app.run(|app,event| {
            match event {
                RunEvent::ExitRequested { code: None, api, .. } => {
                    // Native close of the last window leaves tray/coordinator.
                    api.prevent_exit();
                }
                RunEvent::WindowEvent { label, event:tauri::WindowEvent::Destroyed, .. } => {
                    if label=="main" || label.ends_with("-account") {workflow::stop_chat();}
                    // Manager removes the closed window before dispatching
                    // this RunEvent; publish the resulting view count promptly.
                    wake_scheduler(app);
                }
                _=>()
            }
        });
    } else {
        let _ = std::fs::write(
            store::root().join("desktop/startup.log"),
            "Unable to start WebView2 / Tauri",
        );
    }
}

#[cfg(test)]
mod window_lifecycle_tests {
    use super::*;
    #[test]
    fn scheduler_due_and_idle_policy() {
        let mut s=State::default();
        assert_eq!(heartbeat_interval(&s,0),60);
        assert_eq!(heartbeat_interval(&s,1),30);
        assert!(take_due_round(&mut s,100).is_none());
        s.enabled=[true,false];s.next=150;
        assert_eq!(heartbeat_interval(&s,0),30);
        assert!(take_due_round(&mut s,149).is_none());
        assert!(take_due_round(&mut s,150).is_some());
        assert_eq!(s.next,300);
        assert_eq!(heartbeat_interval(&s,0),10);
        assert!(take_due_round(&mut s,500).is_none());
        s.cancel("已暂停");s.busy=false;
        assert!(take_due_round(&mut s,500).is_none());
        s.enabled=[true,true];s.stopping=true;
        assert!(take_due_round(&mut s,500).is_none());
    }
    #[test]
    fn headless_commands_do_not_construct_main() {
        assert!(headless(&["app".into(), "--boss-once".into()]));
        assert!(headless(&["app".into(), "--start".into()]));
        assert!(headless(&["app".into(), "--pause".into()]));
        assert!(headless(&["app".into(), "--shutdown".into()]));
        assert!(!headless(&["app".into()]));
    }
}


#[cfg(test)]
mod ui_security_tests{
    use super::*;
    #[test]
    fn main_invoke_origin_is_local_only(){
        for url in ["http://tauri.localhost/","https://tauri.localhost/index.html","tauri://localhost/"]{
            assert!(trusted_main_origin(&tauri::Url::parse(url).unwrap()));
        }
        for url in ["https://www.zhipin.com/","https://tauri.localhost.evil.invalid/","http://tauri.localhost:1234/","https://user@tauri.localhost/","file:///C:/temp/index.html"]{
            assert!(!trusted_main_origin(&tauri::Url::parse(url).unwrap()));
        }
    }
}


#[cfg(test)]
mod resume_candidate_tests {
 use super::*;
 #[test] fn only_confirmed_candidate_fields_may_be_applied(){
    let base=json!({"name":"old","target":"Agent"});
    let fields=json!({"name":{"value":"New Name","evidence":{"kind":"explicit label"},"status":"candidate","confidence":"high"},"phone":{"value":"123","evidence":{"kind":"explicit"},"status":"candidate","confidence":"high"},"city":{"value":"成都"}});
    assert_eq!(local_candidate_patch(&base,&fields,&[json!("name")]).unwrap()["name"],"New Name");
    assert!(local_candidate_patch(&base,&fields,&[json!("phone")]).is_err());
    assert!(local_candidate_patch(&base,&fields,&[json!("city")]).is_err());
    assert!(local_candidate_patch(&base,&fields,&[json!("name"),json!("name")]).is_err());
    assert_eq!(base["name"],"old");
 }
}
