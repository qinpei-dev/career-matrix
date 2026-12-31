use careermatrix_bridge::store::{self,now};
#[cfg(test)]
use careermatrix_bridge::handle;
use rusqlite::params;
use serde_json::{json, Value};
use std::{
    sync::{mpsc, Arc, Condvar, Mutex},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub type R<T> = Result<T, String>;
pub const SITES: [&str; 2] = ["boss", "sxs"];
pub const GAP: u64 = 150;
const READ: &str = include_str!("../../extension/platforms.js");
#[derive(Clone)]
pub struct State {
    pub source: String,
    pub enabled: [bool; 2],
    pub notes: [String; 2],
    pub next: u64,
    pub round: u64,
    pub busy: bool,
    pub epoch: u64,
    pub stopping: bool,
    pub ipc_task: Option<i64>,
    pub ipc_pausing: bool,
    pub failures: [u8; 2],
}
impl Default for State {
    fn default() -> Self {
        Self {
            source: "desktop".into(),
            enabled: [false, false],
            notes: ["等待检查".into(), "等待检查".into()],
            next: 0,
            round: 0,
            busy: false,
            epoch: 0,
            stopping: false,
            ipc_task: None,
            ipc_pausing: false,
            failures: [0; 2],
        }
    }
}
impl State {
    // Disable all automatic work and invalidate the current generation.
    // Keep busy true until the worker actually drains.
    pub fn cancel(&mut self, note: &str) -> u64 {
        let previous = self.epoch;
        self.epoch += 1;
        self.enabled = [false, false];
        self.notes = [note.into(), note.into()];
        self.failures = [0; 2];
        previous
    }
}
pub type Shared = Arc<Mutex<State>>;
// One coordinator waits on this monotonic revision. Capturing the revision
// before reading State guarantees an event arriving during a snapshot/write
// cannot be lost before the waiter sleeps.
#[derive(Default)]
pub struct SchedulerWake {
    revision: Mutex<u64>,
    changed: Condvar,
}
impl SchedulerWake {
    pub fn revision(&self) -> u64 { *self.revision.lock().unwrap() }
    pub fn notify(&self) {
        let mut n=self.revision.lock().unwrap();
        *n=n.wrapping_add(1);
        self.changed.notify_one();
    }
    pub fn wait_since(&self, seen:u64, timeout:Duration) {
        let n=self.revision.lock().unwrap();
        drop(self.changed.wait_timeout_while(n,timeout,|x|*x==seen).unwrap());
    }
}
pub fn wake_scheduler(app:&AppHandle) {
    app.state::<SchedulerWake>().notify();
}
// A single platform execution lane. Hold from admission until the last
// background page is destroyed; never wait on this mutex on the UI thread.
#[derive(Default)]
pub struct PageOperations {
    lane: Mutex<()>,
}
impl PageOperations {
    fn enter(&self)->R<std::sync::MutexGuard<'_,()>> {
        self.lane.try_lock().map_err(|_|"platform operation active".into())
    }
}
fn platform_view_conflict(labels:impl IntoIterator<Item=impl AsRef<str>>,wanted:&str)->bool{
    labels.into_iter().any(|label|{
        let label=label.as_ref();
        label!=wanted && (label.ends_with("-account")||background_epoch(label).is_some())
    })
}
pub(crate) fn enter_platform<'a>(app:&AppHandle,gates:&'a PageOperations)->R<std::sync::MutexGuard<'a,()>>{
    let guard=gates.enter()?;
    // If asynchronous destruction previously failed, do not reuse a
    // stale same-epoch label under a new batch or accidentally overlap it.
    if app.webview_windows().keys().any(|name|background_epoch(name).is_some()){
        return Err("platform context already open; retry after cleanup".into())
    }
    Ok(guard)
}
fn account_open_state(app:&AppHandle,i:usize)->Option<&'static str>{
    if app.get_webview_window(&format!("{}-account",SITES[i])).is_some(){Some("existing_account_open")}
    else if app.get_webview_window(&format!("{}-account",SITES[1-i])).is_some(){Some("other_account_open")}
    else{None}
}
fn page_label(i: usize, channel: &str, epoch: u64) -> String {
    format!("{}-{channel}-{epoch}", SITES[i])
}
pub fn close_background(app: &AppHandle, through_epoch: u64) {
    for (label, w) in app.webview_windows() {
        if background_epoch(&label).is_some_and(|epoch| epoch <= through_epoch) {
            let _ = w.destroy();
        }
    }
}
fn background_epoch(label: &str) -> Option<u64> {
    let mut parts = label.split('-');
    if !SITES.contains(&parts.next()?) || !matches!(parts.next()?, "scout" | "import") {
        return None;
    }
    let epoch = parts.next()?.parse().ok()?;
    if parts.next().is_some() { return None; }
    Some(epoch)
}
fn ensure_active(app: &AppHandle, epoch: u64) -> R<()> {
    if active(app, epoch) { Ok(()) } else { Err("已暂停".into()) }
}
// Serialize short local writes with State::cancel. Never call Tauri/WebView
// APIs (or wait for their callbacks) under this lock.
fn with_active_generation<T>(shared: &Shared, epoch: u64, f: impl FnOnce() -> R<T>) -> R<T> {
    let state = shared.lock().unwrap();
    if state.epoch != epoch || state.stopping { return Err("已暂停".into()); }
    f()
}
fn commit_active<T>(app: &AppHandle, epoch: u64, f: impl FnOnce() -> R<T>) -> R<T> {
    with_active_generation(app.state::<Shared>().inner(), epoch, f)
}
fn renew_navigation(app: &AppHandle, epoch: u64, lease: &mut store::SiteLease) -> R<()> {
    commit_active(app, epoch, || {
        if lease.renew() { Ok(()) } else { Err("平台访问间隔未到，已停止本轮".into()) }
    })
}
fn allowed_navigation(i: usize, u: &Url, visible: bool, current: bool) -> bool {
    if !visible && u.as_str() == "about:blank" { return true; }
    if !visible && !current { return false; }
    u.scheme() == "https" && u.username().is_empty() && u.password().is_none()
        && u.port().is_none()
        && u.host_str().is_some_and(|s| {
            s == host(i) || s.ends_with(if i == 0 { ".zhipin.com" } else { ".shixiseng.com" })
        })
}
pub fn host(i: usize) -> &'static str {
    if i == 0 {
        "www.zhipin.com"
    } else {
        "www.shixiseng.com"
    }
}
pub fn safe(i: usize, url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some(host(i))
            && u.username().is_empty()
            && u.password().is_none()
            && u.port().is_none()
    })
}
fn search(i: usize, n: u64, config: &Value) -> String {
    let terms = config["terms"].as_array().unwrap();
    let term = terms[n as usize % terms.len()].as_str().unwrap();
    let mut url = Url::parse(if i == 0 {
        "https://www.zhipin.com/web/geek/jobs"
    } else {
        "https://www.shixiseng.com/interns"
    })
    .unwrap();
    let city = config[if i == 0 { "code" } else { "city" }]
        .as_str()
        .unwrap();
    let query = if i == 0 && !term.contains("实习") {
        format!("{term} 实习")
    } else {
        term.to_string()
    };
    if city != "全国" {
        url.query_pairs_mut().append_pair("city", city);
    }
    url.query_pairs_mut()
        .append_pair(if i == 0 { "query" } else { "keyword" }, &query);
    url.to_string()
}
pub fn log(i: usize, note: &str) {
    if let Ok(db) = store::open() {
        let _ = db.execute(
            "INSERT INTO log VALUES(?,?,?)",
            params![SITES[i], note, now()],
        );
    }
}
pub fn show(w: &WebviewWindow) {
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
}
use crate::single_window::account_size;
struct BackgroundPage<'a>(&'a AppHandle, usize, &'static str, u64);
impl Drop for BackgroundPage<'_> {
    fn drop(&mut self) {
        let label = page_label(self.1, self.2, self.3);
        if let Some(w) = self.0.get_webview_window(&label) {
            let _ = w.destroy();
            drop(w);
            for _ in 0..40 {
                if self.0.get_webview_window(&label).is_none(){break}
                thread::sleep(Duration::from_millis(25));
            }
        }
        wake_scheduler(self.0);

    }
}
pub(crate) fn view(app: &AppHandle, i: usize, url: &str, visible: bool, channel: &str, epoch: Option<u64>) -> R<WebviewWindow> {
    if !safe(i, url) {
        return Err("地址不属于招聘平台".into());
    }
    // One platform context at a time. Account windows are user-owned.
    let name = if visible {
        format!("{}-account", SITES[i])
    } else {
        let epoch = epoch.ok_or("后台页面缺少任务编号")?;
        ensure_active(app, epoch)?;
        page_label(i, if channel == "import" { "import" } else { "scout" }, epoch)
    };
    // Never create a second platform context, or navigate a user's current
    // account view from a background task. Destroy can be asynchronous; if
    // the prior label is still registered, fail closed rather than overlap.
    if platform_view_conflict(app.webview_windows().keys(), &name) {
        return Err("platform context already open; close account or retry after cleanup".into());
    }
    let target = Url::parse(url).map_err(|_| "网址无效")?;
    if let Some(w) = app.get_webview_window(&name) {
        if !visible && w.is_visible().unwrap_or(true) {
            return Err("你正在使用此页面".into());
        }
        if visible && url.ends_with(".com/") {
            show(&w);
            return Ok(w);
        }
        if let Some(epoch) = epoch { ensure_active(app, epoch)?; }
        w.navigate(target).map_err(|_| "页面跳转失败")?;
        if let Some(epoch) = epoch { ensure_active(app, epoch)?; }
        if visible {
            show(&w)
        }
        return Ok(w);
    }
    let (width, height) = if visible {
        app.get_webview_window("main")
            .and_then(|main| main.current_monitor().ok().flatten())
            .map(|m| {
                account_size(
                    m.work_area().size.width as f64 / m.scale_factor(),
                    m.work_area().size.height as f64 / m.scale_factor(),
                )
            })
            .unwrap_or((1220., 720.))
    } else {
        (1160., 800.)
    };
    // A late WebView2 creation after cancellation must never load a platform.
    // Begin background contexts with a local internal blank document.
    let initial = if visible { target.clone() } else {
        Url::parse("about:blank").expect("built-in blank URL")
    };
    let lifecycle = app.state::<Shared>().inner().clone();
    let mut builder = WebviewWindowBuilder::new(app, &name, WebviewUrl::External(initial));
    if visible {
        builder=crate::single_window::toolbar(builder.center().min_inner_size(740.,460.),app)
            .map_err(|_|"无法创建平台导航栏")?;
    }
    let w = crate::single_window::route(builder, app, name.clone(), visible, move |u| {
        allowed_navigation(i, u, true, true)
    })
        .title(if i == 0 {
            "BOSS 直聘 · CareerMatrix"
        } else {
            "实习僧 · CareerMatrix"
        })
        .inner_size(width, height)
        .visible(visible)
        .focused(visible)
        .on_navigation(move |u| {
            // This callback can run on the UI thread: hold only a brief
            // state read, never call WebView APIs while holding the mutex.
            let current=epoch.is_none_or(|e| {
                let s=lifecycle.lock().unwrap();
                !s.stopping && s.epoch == e
            });
            allowed_navigation(i, u, visible, current)
        })
        .build()
        .map_err(|_| "平台窗口无法创建")?;
    wake_scheduler(app);
    if visible {crate::single_window::resize_with_window(&w);} else {crate::low_memory(&w);}
    // Pause can race with WebView2 creation. The generation-qualified label
    // lets us unload only the late old context, never the new run.
    if let Some(epoch) = epoch {
        if let Err(err) = ensure_active(app, epoch) {
            let _ = w.destroy();
            return Err(err);
        }
        if w.navigate(target).is_err() {
            let _ = w.destroy();
            return Err("页面跳转失败".into());
        }
        if let Err(err) = ensure_active(app, epoch) {
            let _ = w.destroy();
            return Err(err);
        }
    }
    Ok(w)
}
pub fn open(app: &AppHandle, i: usize, url: &str, source: &str) -> R<()> {
    if !safe(i, url) {
        return Err("地址无效".into());
    }
    if source!="desktop"{return Err("only built-in platform view is supported".into())}
    {
        let gates=app.state::<PageOperations>();let _gate=enter_platform(app,&gates)?;
        view(app,i,url,true,"account",None)?;
    }
    let h=app.clone();let e=app.state::<Shared>().lock().unwrap().epoch;
    thread::spawn(move||{let _=detect_login(&h,i,e,false);});

    Ok(())
}
pub fn close_account(app: &AppHandle, site: &str) -> R<()> {
    let gates = app.state::<PageOperations>();
    let _account = enter_platform(app,&gates)?;
    if let Some(w) = app.get_webview_window(&format!("{site}-account")) {
        w.destroy().map_err(|_| "关闭平台窗口失败")?;
    }
    Ok(())
}
pub fn resume() -> R<()> {
    Err("only built-in platform view is supported".into())
}
fn fetch(app: &AppHandle, i: usize, url: &str, source: &str, mode: &str, epoch: u64, lease: &mut store::SiteLease) -> R<Value> {
    fetch_terms(app,i,url,source,mode,epoch,lease,None)
}
fn fetch_terms(app: &AppHandle, i: usize, url: &str, source: &str, mode: &str, epoch: u64, lease: &mut store::SiteLease, override_terms:Option<&Value>) -> R<Value> {
    ensure_active(app, epoch)?;
    if !safe(i, url) {
        return Err("非平台地址".into());
    }
    let terms = match override_terms {Some(t)=>t.clone(),None=>careermatrix_bridge::profile::search(&careermatrix_bridge::profile::read()?).map(|v|v["terms"].clone()).unwrap_or(json!([]))};
    if source!="desktop"{return Err("only built-in platform view is supported".into())}
    renew_navigation(app, epoch, lease)?;
    let result = {
        let w = view(app, i, url, false, mode, Some(epoch))?;
        let target = Url::parse(url).unwrap();
        let mut result = Value::Null;
        for attempt in 0..16 {
            thread::sleep(Duration::from_millis(700));
            ensure_active(app, epoch)?;
            let here = w.url().map_err(|_| "页面已关闭")?;
            if let Some(state)=auth_route(i,&here){
                result=json!({"error":if state=="verification"{"检测到平台验证页面"}else{"需要登录"},"authState":state});
                break;
            }
            if here.host_str()!=Some(host(i)) {continue;}
            let (tx, rx) = mpsc::channel();
            let code = if mode=="list" {
                format!(r#"(()=>{{{READ}
                const v=cmRead({terms});if(v.knownList===true&&!v.error){{
                  const hrefs=[...new Set([...document.querySelectorAll('a[href][rel~=next], a[href][aria-label]')].filter(a=>a.getClientRects().length&&getComputedStyle(a).visibility==='visible'&&a.getAttribute('aria-disabled')!=='true'&&(a.rel.split(/\s+/).includes('next')||/^(下一页|Next page)$/i.test(a.getAttribute('aria-label')||''))).map(a=>a.href))];
                  if(hrefs.length===1)v.nextPage=hrefs[0];
                }}return v; }})()"#)
            }else{format!("(()=>{{{READ}\nreturn cmRead({terms});}})()")};
            w.eval_with_callback(code, move |text| {
                let _ = tx.send(text);
            })
            .map_err(|_| "页面读取失败")?;
            let text = wait_callback(app, epoch, rx, Duration::from_secs(8), "页面超时")?;
            result = serde_json::from_str(&text).unwrap_or(Value::Null);
            if result["error"].is_string() {
                break;
            }
            if here.path() != target.path()
                || (target.fragment().is_some() && here.fragment() != target.fragment())
                || (mode == "list" && !same_search(&here, &target)) {
                result = Value::Null;
                continue;
            }
            if match mode {
                "job" | "import" => {
                    result["job"].is_object()
                        || result["closed"] == true
                        || (attempt >= 5 && result["lead"].is_object())
                }
                "chat" => result["knownChat"] == true,
                _ => result["knownList"] == true,
            } {
                break;
            }
        }
        result
    };
    ensure_active(app, epoch)?;
    if let Some(state)=result["authState"].as_str().filter(|x|*x!="unknown"){note_login(app,i,state)}
    if let Some(e) = result["error"].as_str() {
        let state=blocked_state(e);
        if matches!(state,"verification"|"verification_possible"|"login_required"){pause_blocked_site(app,i,epoch,state);}
        return Err(e.chars().take(45).collect());
    }
    if result.is_null() {
        return Err("无法读取页面，请检查平台窗口".into());
    }
    Ok(result)
}
fn seen(key: &str) -> bool {
    store::open().and_then(|db|db.query_row("SELECT EXISTS(SELECT 1 FROM visited WHERE k=?1 UNION ALL SELECT 1 FROM feed WHERE k=?1 AND (COALESCE(json_extract(payload,'$.partial'),0)=0 OR created>unixepoch()-86400))",[key],|r|r.get(0))).unwrap_or(true)
}
fn job_scope(p: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h=std::collections::hash_map::DefaultHasher::new();
    for field in ["target","city","keywords","education","facts"] {
        p[field].as_str().unwrap_or("").hash(&mut h);
    }
    h.finish()
}
fn rejected_key(url: &str, scope: u64) -> String {
    format!("match3:{scope:016x}:{url}")
}
fn seen_job(url: &str, scope: u64) -> bool {
    let scoped=rejected_key(url, scope);
    store::open().and_then(|db|db.query_row(
        "SELECT EXISTS(SELECT 1 FROM visited WHERE k=?1 OR (k=?2 AND created>unixepoch()-86400) UNION ALL SELECT 1 FROM feed WHERE k=?1 AND (COALESCE(json_extract(payload,'$.partial'),0)=0 OR created>unixepoch()-86400))",
        params![url,scoped],|r|r.get(0))).unwrap_or(true)
}
fn mark_rejected(url: &str, scope: u64) {
    if let Ok(db)=store::open() {
        let _=db.execute("INSERT INTO visited VALUES(?,?) ON CONFLICT(k) DO UPDATE SET created=excluded.created",params![rejected_key(url,scope),now()]);
    }
}
fn mark(key: &str) {
    if let Ok(db) = store::open() {
        let _ = db.execute(
            "INSERT OR IGNORE INTO visited VALUES(?,?)",
            params![key, now()],
        );
    }
}
fn local_draft(kind: &str, text: &str, p: &Value) -> Value {
    if kind=="chat" {
        let mut info=crate::queue::route_chat(text);
        let body=info["draft"].as_str().unwrap_or("").to_string();
        info["match"]=json!(!body.is_empty());
        info["body"]=json!(body);
        info["need_confirmation"]=json!(true);
        return info;
    }
    crate::matching::draft_text(text, p)
}
fn draft_job(job:&Value,p:&Value)->Value {
    let mut local=crate::matching::evaluate(job,p);
    // Preserve structured, page-observed eligibility evidence so changing the
    // local profile does not require opening all full job pages again.
    for k in ["location","education","graduation"] {
        if !job[k].is_null() {local[k]=job[k].clone();}
    }
    let desc=job["description"].as_str().unwrap_or("");
    local["source_detail_verified"]=json!(job["source_url"].is_string() && desc.chars().count()>=30 && desc.encode_utf16().count()<2300);
    if p["engine"]=="codex" {
        local["reason"]=json!(format!("无人值守仅本地初筛 · {}",local["reason"].as_str().unwrap_or("")));
    }
    local
}
pub fn draft(kind:&str,text:&str)->R<Value> {
    // Inbox classification does not require reading the user's profile.
    if kind=="chat" { return Ok(local_draft(kind,text,&Value::Null)); }
    let profile=careermatrix_bridge::profile::read()?;
    // Never pass website text or inbox bodies to an agent/CLI. All unattended
    // classification is deterministic and locally evaluated.
    Ok(local_draft(kind,text,&profile))
}
fn active(app: &AppHandle, epoch: u64) -> bool {
    let shared=app.state::<Shared>();
    let s=shared.lock().unwrap();
    !s.stopping && s.epoch == epoch
}
// Pause between independent page navigations, never during local scoring.
fn wait_page(app: &AppHandle, i: usize, epoch: u64, label: &str) -> R<()> {
    for seconds in (1..=5).rev() {
        {
            let state = app.state::<Shared>();
            let mut s = state.lock().unwrap();
            if s.epoch != epoch || !s.enabled[i] {
                return Err("已暂停".into());
            }
            s.notes[i] = format!("{label} · {seconds} 秒后继续");
        }
        thread::sleep(Duration::from_secs(1));
    }
    if !active(app, epoch) {
        return Err("已暂停".into());
    }
    Ok(())
}
fn same_search(actual: &Url, expected: &Url) -> bool {
    actual.origin() == expected.origin()
        && actual.path() == expected.path()
        && expected
            .query_pairs()
            .all(|pair| actual.query_pairs().any(|other| pair == other))
}
fn wait_callback<T>(
    app: &AppHandle, epoch: u64, rx: mpsc::Receiver<T>, timeout: Duration, error: &str
) -> R<T> {
    let start = std::time::Instant::now();
    loop {
        ensure_active(app, epoch)?;
        if start.elapsed() >= timeout { return Err(error.into()); }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(value) => { ensure_active(app, epoch)?; return Ok(value); }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(error.into()),
        }
    }
}
fn discover(
    app:&AppHandle,i:usize,n:u64,config:&Value,source:&str,epoch:u64,
    lease:&mut store::SiteLease,
)->R<(Value,String)>{
    if source!="desktop" {
        return Err("无人值守巡检仅支持内置浏览器只读模式".into());
    }
    // Navigate directly to the existing allowlisted search URL. Never inject
    // search-box events, click buttons/links, or retry a verification gate.
    let target=search(i,n,config);
    let page=fetch(app,i,&target,source,"list",epoch,lease)?;
    Ok((page,"只读搜索页".into()))
}
pub fn cycle(app: &AppHandle, i: usize, n: u64, source: &str, epoch: u64) -> R<String> {
    ensure_active(app, epoch)?;
    let gates=app.state::<PageOperations>();let _gate=enter_platform(app,&gates)?;
    ensure_active(app,epoch)?;
    if let Some(state)=account_open_state(app,i){return Err(state.into())}

    if let Some(state)=stored_block(i){pause_blocked_site(app,i,epoch,state);return Err(if state=="login_required"{"需要登录"}else{"需要平台验证"}.into());}
    let Some(mut lease) = commit_active(app, epoch, || Ok(store::acquire(SITES[i])))? else {
        return Ok("本轮已由其他入口检查，等待下一轮".into());
    };
    let p = careermatrix_bridge::profile::read()?;
    let config = careermatrix_bridge::profile::search(&p).ok_or("请先设置求职资料")?;
    let _cleanup = BackgroundPage(app, i, "scout", epoch);
    let (page, route) = discover(app, i, n, &config, source, epoch, &mut lease)?;
    if i==0 && (std::env::args().any(|a|a=="--boss-once")||outreach_allowed(&p)) {
        let state=match page["authState"].as_str(){Some("authenticated")=>"已登录",Some("guest")=>"访客",_=>"未确认"};
        let shared=app.state::<Shared>();
        let mut s=shared.lock().unwrap();
        if s.epoch==epoch {s.notes[i]=format!("BOSS 登录状态：{state}");}
        drop(s);
        log(i,&format!("BOSS 登录状态：{state}"));
        if state=="访客" || page["guest"]==true {return Err("BOSS 访客，需要登录".into());}
    }
    if page["knownList"] != true {
        return Err("未识别职位列表，请检查页面".into());
    }
    if std::env::args().any(|x| x == "--diagnose") && page["guest"] == true {
        let _=std::fs::write(store::root().join(format!("desktop/{}-listing.log",SITES[i])),json!({"listings":page["listed"],"titles":page["examples"],"candidates":page["cards"].as_array().map(Vec::len)}).to_string());
    }
    let cards=crate::matching::rank_cards(&page["cards"].as_array().cloned().unwrap_or_default(), &p);
    let scope=job_scope(&p);
    let card_count=cards.len();
    let mut count = 0;
    let mut checked = 0;
    let mut partial = 0;
    let chat = page["chatLink"].as_str().unwrap_or("");
    let mut chat_note = if page["authState"] == "guest" || page["guest"] == true {
        "公开岗位 · 消息需登录".to_string()
    } else {
        "公开岗位 · 未核实消息入口".to_string()
    };
    // Follow a real visible same-origin chat link, not guessed paths, but never
    // infer a login merely because no login banner was found.
    if page["authState"] != "guest" && page["guest"] != true && safe(i, chat) && active(app, epoch) {
        wait_page(app, i, epoch, "准备检查消息")?;
        let inbox = fetch(app, i, chat, source, "chat", epoch, &mut lease)?;
        if inbox["authState"] == "guest" || inbox["guest"] == true {
            return Err("消息页需要登录，已暂停".into());
        }
        chat_note = if inbox["knownChat"] == true && inbox["authState"] == "authenticated" {
            "消息已检查".to_string()
        } else {
            "未识别消息列表".to_string()
        };
        let mut new_chats=0usize;
        for item in inbox["messages"].as_array().filter(|_| inbox["knownChat"] == true && inbox["authState"] == "authenticated").into_iter().flatten().take(8) {
            let text = item.as_str().unwrap_or("");
            let key = format!("{chat}|{text}");
            if text.is_empty() || seen(&key) {
                continue;
            }
            if !active(app, epoch) {
                return Ok("已暂停".into());
            }
            let mut msg = draft("chat", text)?;
            ensure_active(app, epoch)?;
            if msg["match"] != true {
                msg["body"] = json!("")
            }
            msg["kind"] = json!("chat");
            msg["source"] = json!(source);
            msg["title"] = item.clone();
            msg["url"] = json!(chat);
            if commit_active(app, epoch, || store::record(&msg).map_err(|_| "来信保存失败".into()))? {
                new_chats+=1;
            }
        }
        if new_chats>0 {chat_note=format!("本轮新来信 {new_chats}");}
        if i==0 && inbox["knownChat"]==true && inbox["authState"]=="authenticated" && p["follow"]==true && !std::env::args().any(|x|x=="--boss-once") {
            if let Some(note)=follow_one(app,epoch,&p)? {chat_note.push_str(&format!(" · {note}"));}
        }
    }
    let outreach=i==0 && outreach_allowed(&p) && page["authState"]=="authenticated" && !std::env::args().any(|a|a=="--boss-once");
    let mut queue=if outreach{pending_jobs(&tracking_index())}else{vec![]};
    queue.extend(cards.iter().cloned());
    let mut unique=std::collections::HashSet::new();
    let mut greeted=0;
    for card in &queue {
        if !active(app, epoch) {
            return Ok("已暂停".into());
        }
        let url = card["url"].as_str().unwrap_or("");
        if !safe(i, url) || !unique.insert(url.to_string()) || (card["queued"]!=true&&seen_job(url, scope)) {
            continue;
        }
        if checked >= 3 {
            break;
        }
        checked += 1;
        wait_page(
            app,
            i,
            epoch,
            if page["guest"] == true {
                "访客 · 准备查看公开岗位"
            } else {
                "准备查看岗位"
            },
        )?;
        let detail = fetch(app, i, url, source, "job", epoch, &mut lease)?;
        if std::env::args().any(|x| x == "--diagnose") {
            let _ = std::fs::write(
                store::root().join(format!("desktop/{}-detail.log", SITES[i])),
                detail["evidence"].to_string(),
            );
        }
        if outreach && card["queued"]==true && detail["closed"]==true{
            let mut index=tracking_index();
            if let Some(id)=url.rsplit('/').next(){index["checked"][id.trim_end_matches(".html")]=json!(now());persist_index("outreach-index.json",&index)?;}
        }
        if detail["closed"] == true {
            commit_active(app, epoch, || { mark(url); Ok(()) })?;
            continue;
        }
        let job = &detail["job"];
        if job["source_url"] != url {
            if let Some(lead) = detail["lead"].as_object() {
                if lead["source_url"] == url {
                    let row = json!({"url":url,"title":lead["title"],"company":lead["company"],"kind":"job","source":source,"partial":true,"reason":"平台只展示了部分信息。请重新核实职责、学历、届别和工作地点。","body":""});
                    commit_active(app, epoch, || store::record(&row).map_err(|_| "待核实岗位保存失败".into()))?;
                    partial += 1;
                    continue;
                }
            }
            if detail["evidence"]["masked"] == true {
                return Ok(format!("正文不可读，未判断匹配 · {chat_note}"));
            }
            if detail["guest"] == true {
                return Ok(format!("初筛 {card_count} · 无法完整核实 · 需登录"));
            }
            return Err("详情未完整加载".into());
        }
        if detail["lead"].is_null()
            && i == 0
            && !job["title"].as_str().unwrap_or("").contains("实习")
        {
            commit_active(app, epoch, || { mark(url); Ok(()) })?;
            continue;
        }
        if outreach && auto_contact(app,epoch,url)?{greeted+=1;}
        if card["queued"]==true&&seen_job(url,scope){continue}
        let mut item=draft_job(job, &p);
        ensure_active(app, epoch)?;
        let is_review=item["match_status"] == "review";
        if item["match"] == true || is_review {
            item["kind"] = json!("job");
            item["source"] = json!(source);
            item["title"] = job["title"].clone();
            item["company"] = job["company"].clone();
            item["description"] = json!(job["description"]
                .as_str()
                .unwrap_or("")
                .chars()
                .take(2300)
                .collect::<String>());
            item["url"] = json!(url);
            let inserted=commit_active(app, epoch, || store::record(&item).map_err(|_| "岗位保存失败".into()))? as u8;
            if is_review { partial+=inserted; } else { count+=inserted; }
        } else if item["match_status"] == "rejected" {
            commit_active(app, epoch, || { mark_rejected(url,scope); Ok(()) })?;
        }
    }
    Ok(format!("{route} · 初筛 {card_count} · 逐条读取 {checked} · 已打招呼 {greeted} · 新增 {count} · 待核实 {partial} · {chat_note}"))
}

pub fn import_job(app: &AppHandle, link: &str, epoch: u64) -> R<String> {
    ensure_active(app, epoch)?;
    let mut url = Url::parse(link.trim()).map_err(|_| "请粘贴职位详情链接")?;
    let i = if safe(0, link) { 0 } else { 1 };
    if !safe(i, link)
        || !url.path().starts_with(if i == 0 {
            "/job_detail/"
        } else {
            "/intern/inn_"
        })
    {
        return Err("只接收 BOSS 或实习僧职位详情链接".into());
    }
    url.set_query(None);
    url.set_fragment(None);
    if seen(url.as_str()) {
        return Err("该职位已处理".into());
    }
    evaluate_link(app, i, &url, false, epoch)
}
pub fn recheck(app: &AppHandle, link: &str, epoch: u64) -> R<String> {
    ensure_active(app, epoch)?;
    let i = if safe(0, link) { 0 } else { 1 };
    let url = Url::parse(link).map_err(|_| "链接无效")?;
    evaluate_link(app, i, &url, true, epoch)
}
fn evaluate_link(app: &AppHandle, i: usize, url: &Url, rechecking: bool, epoch: u64) -> R<String> {
    ensure_active(app, epoch)?;
    // Every import is serialised and scoped to the generation in which it
    // began. A later pause cancels it rather than allowing a stale save.
    let gates = app.state::<PageOperations>();
    let _gate = enter_platform(app,&gates)?;
    if !safe(i, url.as_str()) { return Err("链接无效".into()); }
    if let Some(state)=stored_block(i){pause_blocked_site(app,i,epoch,state);return Err(if state=="login_required"{"需要登录"}else{"需要平台验证"}.into());}
    ensure_active(app,epoch)?;
    if let Some(state)=account_open_state(app,i){return Err(state.into())}
    let mut lease = commit_active(app, epoch, || Ok(store::acquire(SITES[i])))?
        .ok_or("该平台刚检查过，请稍后再核实")?;
    let _cleanup = BackgroundPage(app, i, "import", epoch);
    let page = fetch(app, i, url.as_str(), "desktop", "import", epoch, &mut lease)?;
    if page["closed"] == true {
        return Err("职位已下线或已联系".into());
    }
    let job = &page["job"];
    if job["source_url"] != url.as_str() {
        return Err("无法核实职位详情".into());
    }
    let mut item=draft_job(job,&careermatrix_bridge::profile::read()?);
    ensure_active(app, epoch)?;
    let reason = item["reason"].as_str().unwrap_or("").to_string();
    let matched=item["match"] == true;
    if matched || item["match_status"] == "review" {
        item["kind"] = json!("job");
        item["source"] = json!("link");
        item["title"] = job["title"].clone();
        item["company"] = job["company"].clone();
        item["description"] = json!(job["description"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(2300)
            .collect::<String>());
        item["url"] = json!(url.as_str());
        commit_active(app, epoch, || store::record(&item).map_err(|_| "本地保存失败".into()))?;
        if rechecking && matched {
            return Ok(String::new());
        }
    }
    Ok(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scheduler_wake_does_not_lose_a_signal_before_wait() {
        let wake=SchedulerWake::default();
        let old=wake.revision();
        wake.notify();
        assert_ne!(wake.revision(),old);
        let started=std::time::Instant::now();
        wake.wait_since(old,Duration::from_secs(2));
        assert!(started.elapsed()<Duration::from_secs(1));
    }
    #[test]
    fn cancelled_generation_rejects_navigation_and_local_writes() {
        let shared:Shared=Arc::new(Mutex::new(State {epoch:2,..Default::default()}));
        assert_eq!(with_active_generation(&shared,2,|| Ok(17)),Ok(17));
        shared.lock().unwrap().cancel("已暂停");
        assert!(with_active_generation::<()>(&shared,2,|| panic!("stale write")).is_err());
        assert_eq!(with_active_generation(&shared,3,|| Ok(17)),Ok(17));
        let url=Url::parse("https://www.zhipin.com/").unwrap();
        assert!(allowed_navigation(0,&url,false,true));
        assert!(!allowed_navigation(0,&url,false,false));
        assert!(allowed_navigation(0,&url,true,false));
        assert!(allowed_navigation(0,&Url::parse("about:blank").unwrap(),false,false));
        assert!(!allowed_navigation(0,&Url::parse("https://www.zhipin.com.evil.test/").unwrap(),false,true));
    }
    #[test]
    fn cancellation_invalidates_previous_generation_without_clearing_busy() {
        let mut state = State { enabled: [true,true], busy: true, epoch: 17, ..Default::default() };
        assert_eq!(state.cancel("已暂停"), 17);
        assert_eq!(state.epoch, 18);
        assert_eq!(state.enabled, [false,false]);
        assert!(state.busy);
        assert_eq!(state.notes, ["已暂停", "已暂停"]);
    }
    #[test]
    fn background_labels_are_generation_scoped_and_never_match_accounts() {
        assert_eq!(background_epoch(&page_label(0, "scout", 5)),Some(5));
        assert_eq!(background_epoch(&page_label(1, "import", 6)),Some(6));
        assert_eq!(background_epoch("boss-account"),None);
        assert_eq!(background_epoch("main"),None);
        assert_eq!(background_epoch("other-scout-5"),None);
        assert_eq!(background_epoch("boss-scout-5-extra"),None);
    }
    #[test]
    fn offline_rules() {
        let p = json!({"city":"成都","keywords":"Python，Agent","target":"研发"});
        let uncertain=local_draft("job","python 后端",&p);
        assert_eq!(uncertain["match_status"],"review");
        assert_eq!(uncertain["body"],"");
        assert_ne!(job_scope(&p),job_scope(&json!({"city":"北京","keywords":"Python，Agent","target":"研发"})));
        assert_eq!(local_draft("job", "会计", &p)["match"], false);
        let contact=local_draft("chat","面试请加微信",&p);
        assert_eq!(contact["need_confirmation"],true);
        assert_eq!(contact["can_execute"],false);
        assert!(!contact["body"].as_str().unwrap_or("").contains("微信号"));
        let interview=local_draft("chat","来面试吗",&p);
        assert_eq!(interview["match"],false); assert_eq!(interview["body"],"");
        assert_eq!(interview["intent"],"interview");
        assert_eq!(interview["can_execute"],false);
    }
    #[test]
    fn account_fits_work_area() {
        for (w, h) in [(1280., 680.), (1706., 910.), (1024., 640.)] {
            let (width, height) = account_size(w, h);
            let body = height - crate::single_window::bar::HEIGHT;
            let z=crate::single_window::fit(width,body);
            assert!(width < w && height < h && width / z >= 1399. && body/z>=769.);
        }
    }
    #[test]
    fn exact_search() {
        let u = Url::parse("https://www.shixiseng.com/interns?city=成都&keyword=Agent").unwrap();
        assert!(same_search(&u, &u));
        assert!(!same_search(
            &Url::parse("https://www.shixiseng.com/interns?keyword=Agent").unwrap(),
            &u
        ));
    }
    #[test]
    fn targets() {
        let config = json!({"terms":["Python"],"city":"成都","code":"101270100"});
        assert!(safe(0, &search(0, 0, &config)));
        assert!(safe(1, &search(1, 2, &config)));
        assert!(!safe(
            1,
            "https://www.shixiseng.com.evil.test/intern/inn_demo"
        ));
        assert!(!safe(
            0,
            "https://www.zhipin.com@other.test/job_detail/x.html"
        ));
        assert!(!safe(0, "http://www.zhipin.com/"));
        assert!(search(0, 1, &config).contains("101270100"));
        assert_eq!(GAP, 150);
    }
    #[test]
    fn queue_input() {
        let fixture = json!({"action":"scout_draft","kind":"other","text":"no commands"});
        assert!(handle(fixture.to_string().as_bytes()).is_none());
    }
}

include!("boss_review.rs");
include!("follow.rs");
include!("auto_contact.rs");

pub fn login_status(i:usize)->Value {
    std::fs::read(store::root().join(format!("{}-login-state.json",SITES[i]))).ok().and_then(|b|serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}
fn stored_block(i:usize)->Option<&'static str>{
    match login_status(i)["state"].as_str(){Some("verification")=>Some("verification"),Some("verification_possible")=>Some("verification_possible"),Some("guest")=>Some("login_required"),_=>None}
}
fn note_login(app:&AppHandle,i:usize,status:&str){
    if !matches!(status,"authenticated"|"guest"|"verification"|"verification_possible"|"unknown"){return}
    let old=login_status(i);
    // A failed or unrecognised read must never erase explicit prior gate evidence.
    if status=="unknown"&&matches!(old["state"].as_str(),Some("guest"|"verification"|"verification_possible")){return}
    if old["state"]==status && now().saturating_sub(old["at"].as_u64().unwrap_or(0))<30{return}
    if persist_index(&format!("{}-login-state.json",SITES[i]),&json!({"at":now(),"state":status})).is_ok(){
        if let Some(w)=app.get_webview_window("main"){let _=w.eval("window.dispatchEvent(new Event('matrix-change'))");}
    }
}
pub fn detect_login(app:&AppHandle,i:usize,epoch:u64,explicit:bool)->R<()>{
    let gates=app.state::<PageOperations>();
    let _gate=enter_platform(app,&gates)?;
    let existing=app.get_webview_window(&format!("{}-account",SITES[i]));
    let _lease;
    let _cleanup;
    let w=if let Some(w)=existing{w}else if explicit{
        if stored_block(i).is_some(){return Err("请先在平台账户窗口完成验证或登录".into())}
        // Existing visible account checks are DOM-only; hidden page creation
        // requires the same platform navigation lease as search.
        if let Some(state)=account_open_state(app,i){return Err(state.into())}
        _lease=store::acquire(SITES[i]).ok_or("平台访问间隔未到")?;
        _cleanup=BackgroundPage(app,i,"import",epoch);
        view(app,i,if i==0{"https://www.zhipin.com/web/geek/chat"}else{"https://www.shixiseng.com/"},false,"import",Some(epoch))?
    }else{return Ok(())};
    let code=format!("(()=>{{{READ}\nconst v=cmRead([]);return /验证/.test(v.error||'')?'verification_possible':v.authState||'unknown'}})()");
    for attempt in 0..16{
        thread::sleep(Duration::from_millis(550));
        ensure_active(app,epoch)?;
        let Ok(here)=w.url() else{return Err("平台窗口已关闭".into())};
        if let Some(state)=auth_route(i,&here){note_login(app,i,state);return Ok(())}
        if !(safe(i,here.as_str())||(i==1&&here.host_str()==Some("resume.shixiseng.com")&&allowed_navigation(i,&here,true,true))){continue}
        let(tx,rx)=mpsc::channel();
        w.eval_with_callback(&code,move|t|{let _=tx.send(t);}).map_err(|_|"平台窗口已关闭")?;
        let raw=wait_callback(app,epoch,rx,Duration::from_secs(3),"检测超时")?;
        let status=raw.trim_matches('"');
        if status=="verification_possible"{pause_blocked_site(app,i,epoch,status);return Err("可能需要平台验证".into())}
        if matches!(status,"authenticated"|"verification")||(status=="guest"&&attempt>=5){note_login(app,i,status);return Ok(())}
    }
    if explicit {note_login(app,i,"unknown");}
    Ok(())
}
fn auth_route(i:usize,u:&Url)->Option<&'static str>{
    if !allowed_navigation(i,u,true,true){return None}
    let path=u.path().to_ascii_lowercase();
    let first=u.host_str().unwrap_or("").split('.').next().unwrap_or("");
    if ["captcha","verify","security","challenge"].iter().any(|x|path.split('/').any(|p|p==*x)||first==*x) {Some("verification")}
    else if ["login","signin","passport"].iter().any(|x|path.split('/').any(|p|p==*x)||first==*x) {Some("guest")}
    else {None}
}
fn blocked_state(error:&str)->&'static str{
    if error=="existing_account_open"{"existing_account_open"}
    else if error=="other_account_open"{"other_account_open"}
    else if error=="platform operation active"||error.contains("platform context already open"){"page_scope_changed"}
    else if error.contains("检测到平台验证页面") {"verification"}
    else if error.contains("验证")||error.contains("频繁")||error.contains("拒绝") {"verification_possible"}
    else if error.contains("登录") {"login_required"}
    else if error.contains("间隔") || error.contains("rate_limited") {"rate_limited"}
    else if error.contains("暂停") || error.contains("interrupted") {"interrupted"}
    else {"page_unavailable"}
}
fn pause_blocked_site(app:&AppHandle,i:usize,epoch:u64,state:&str){
    if !matches!(state,"verification"|"verification_possible"|"login_required"){return}
    note_login(app,i,if state=="login_required"{"guest"}else{state});
    let shared=app.state::<Shared>();let mut s=shared.lock().unwrap();
    if s.epoch==epoch{s.enabled[i]=false;s.notes[i]=if state=="login_required"{"需要登录".into()}else{"需要平台验证".into()};}
}
const LIVE_DETAILS_PER_SITE:usize=3;
fn valid_next_page(i:usize,base:&str,current:&str,candidate:&str)->Option<String>{
    if !safe(i,candidate){return None}
    let base=Url::parse(base).ok()?;let current=Url::parse(current).ok()?;let next=Url::parse(candidate).ok()?;
    if !same_search(&next,&base)||next==current||next.fragment().is_some(){return None}
    let extra=next.query_pairs().filter(|p|!base.query_pairs().any(|b|b==*p)).collect::<Vec<_>>();
    if extra.len()!=1||!matches!(extra[0].0.as_ref(),"page"|"pageNo"|"pageNum") {return None}
    let num=extra[0].1.parse::<u64>().ok()?;
    let prev=current.query_pairs().find(|(k,_)|k==&extra[0].0).and_then(|(_,v)|v.parse::<u64>().ok()).unwrap_or(1);
    if num!=prev.checked_add(1)?{return None}
    Some(next.to_string())
}
pub fn ipc_scan(app:&AppHandle,id:i64,args:&Value,epoch:u64)->R<Value>{
    let mut p=careermatrix_bridge::profile::read()?;
    if !p.is_object(){p=json!({});}
    for k in ["target","city","keywords"]{if args[k].is_string(){p[k]=args[k].clone();}}
    if args["target"].is_string()&&!args["keywords"].is_string(){p["keywords"]=args["target"].clone();}
    let config=careermatrix_bridge::profile::search(&p).ok_or("configure search first")?;
    let prior=crate::local_ipc::checkpoint(id);
    // Resume cannot silently change the selection scope.
    if !prior["search_config"].is_null()&&prior["search_config"]!=config{return Err("search criteria changed; create a new task".into())}
    let limit=args["limit"].as_u64().unwrap_or(1).min(500) as usize;
    let num=|k:&str|prior[k].as_u64().unwrap_or(0) as usize;
    let mut batches=num("batches");
    let mut listed=num("listed");let mut checked=num("checked");let mut inserted=num("inserted");
    let mut review=num("review");let mut closed=num("closed");let mut skipped=num("skipped");
    let mut states=json!({});let mut feed_ids:Vec<i64>=prior["feed_ids"].as_array().into_iter().flatten().filter_map(Value::as_i64).collect();
    let mut seen:std::collections::HashSet<String>=prior["seen_urls"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    let mut pending=if prior["pending"].is_object(){prior["pending"].clone()}else{json!({})};
    let gates=app.state::<PageOperations>();let _gate=enter_platform(app,&gates)?;
    macro_rules! checkpoint{()=>{crate::local_ipc::progress(id,&json!({"batches":batches,"listed":listed,"checked":checked,"inserted":inserted,"review":review,"closed":closed,"skipped":skipped,"sent":0,"feed_ids":feed_ids,"seen_urls":seen,"pending":pending,"search_config":config,"sites":states}));}}
    batches+=1;
    for i in 0..2 {
        let site=SITES[i];
        if checked>=limit||!(args["site"]=="all"||args["site"]==site){continue}
        ensure_active(app,epoch)?;
        if crate::local_ipc::interrupted(id){return Err("interrupted".into())}
        if let Some(state)=stored_block(i){pause_blocked_site(app,i,epoch,state);states[site]=json!(state);continue}
        if let Some(state)=account_open_state(app,i){states[site]=json!(state);continue}
        let mut cursor=pending[site].clone();
        if cursor["exhausted"]==true{states[site]=json!("exhausted");continue}
        let Some(mut lease)=store::acquire(site) else{
            // Only a known local lease may defer work. Unknown DB failures and
            // limits reported by a platform must stop the task.
            let at=store::now();
            let cooling=store::open().ok().and_then(|db|db.query_row(
                "SELECT until FROM leases WHERE site=?",[site],|r|r.get::<_,u64>(0)).ok())
                .is_some_and(|until|until>at && until<=at+150);
            states[site]=json!(if cooling {"local_cooldown"}else{"rate_limited"});continue
        };
        let _cleanup=BackgroundPage(app,i,"scout",epoch);
        let mut urls:Vec<String>=cursor["urls"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        let mut state="batch_limit";
        if urls.is_empty(){
            let term=cursor["term"].as_u64().unwrap_or(0) as usize;
            if term>=config["terms"].as_array().map_or(0,Vec::len){pending[site]=json!({"exhausted":true});states[site]=json!("exhausted");checkpoint!();continue}
            let base=search(i,term as u64,&config);
            let nav=cursor["next"].as_str().unwrap_or(&base).to_owned();
            let page=match fetch_terms(app,i,&nav,"desktop","list",epoch,&mut lease,Some(&config["terms"])){Ok(v)=>v,Err(e)=>{let st=blocked_state(&e);pause_blocked_site(app,i,epoch,st);states[site]=json!(st);continue}};
            if page["guest"]==true||page["authState"]=="guest"{pause_blocked_site(app,i,epoch,"login_required");states[site]=json!("login_required");continue}
            if page["authState"]!="authenticated"{states[site]=json!("login_unknown");continue}
            if page["knownList"]!=true{states[site]=json!("unsupported_list");continue}
            let cards=crate::matching::rank_cards(&page["cards"].as_array().cloned().unwrap_or_default(),&p);
            listed+=cards.len();
            let mut distinct=std::collections::HashSet::new();
            for card in cards.iter().take(200){
                let Some(u)=card["url"].as_str() else{continue};
                if safe(i,u)&&!seen.contains(u)&&distinct.insert(u.to_owned()){urls.push(u.to_owned())}
            }
            let next=page["nextPage"].as_str().and_then(|u|valid_next_page(i,&base,&nav,u));
            // Never synthesize a page number. Without an observed next link,
            // the next explicit resume can check the next configured term.
            cursor=json!({"term":if next.is_some(){term}else{term+1},"next":next,"urls":urls});
            pending[site]=cursor.clone();checkpoint!();
        }
        for _ in 0..LIVE_DETAILS_PER_SITE{
            if checked>=limit||urls.is_empty(){break}
            ensure_active(app,epoch)?;
            if crate::local_ipc::interrupted(id){return Err("interrupted".into())}
            let url=urls[0].clone();
            if !safe(i,&url)||seen.contains(&url){urls.remove(0);cursor["urls"]=json!(urls);pending[site]=cursor.clone();skipped+=1;checkpoint!();continue}
            for _ in 0..20 {ensure_active(app,epoch)?;thread::sleep(Duration::from_millis(250));}
            let detail=match fetch_terms(app,i,&url,"desktop","job",epoch,&mut lease,Some(&config["terms"])){Ok(v)=>v,Err(e)=>{state=blocked_state(&e);break}};
            if detail["guest"]==true||detail["authState"]=="guest"{state="login_required";break}
            if detail["authState"]=="verification"{state="verification";break}
            ensure_active(app,epoch)?;
            let job=&detail["job"];
            let item=if detail["closed"]==true{closed+=1;None}
            else if job["source_url"]==url{
                let mut item=draft_job(job,&p);
                if item["match"]!=true&&item["match_status"]!="review"{skipped+=1;None}else{
                    if item["match_status"]=="review"{review+=1}
                    item["kind"]=json!("job");item["source"]=json!("desktop_batch");item["title"]=job["title"].clone();item["company"]=job["company"].clone();
                    item["description"]=json!(job["description"].as_str().unwrap_or("").chars().take(2300).collect::<String>());item["url"]=json!(url);Some(item)
                }
            }else if detail["lead"]["source_url"]==url{
                review+=1;Some(json!({"url":url,"title":detail["lead"]["title"],"company":detail["lead"]["company"],"kind":"job","source":"desktop_batch","partial":true,"reason":"detail incomplete","body":""}))
            }else{state="unsupported_detail";break};
            if let Some(item)=item{
                let (new,feed_id)=commit_active(app,epoch,||{
                    let new=store::record(&item).map_err(|_|"local save failed")?;
                    let db=store::open().map_err(|_|"local database unavailable")?;
                    let k=url.split(['?','#']).next().unwrap_or(&url);
                    let feed_id=db.query_row("SELECT rowid FROM feed WHERE k=?",[k],|r|r.get::<_,i64>(0)).ok();
                    Ok((new,feed_id))
                })?;
                inserted+=usize::from(new);
                if let Some(fid)=feed_id{if !feed_ids.contains(&fid){feed_ids.push(fid)}}
            }
            checked+=1;seen.insert(url);urls.remove(0);cursor["urls"]=json!(urls);pending[site]=cursor.clone();checkpoint!();
        }
        if checked>=limit{state="limit_reached"}else if urls.is_empty()&&state=="batch_limit"&&cursor["next"].is_null(){
            if cursor["term"].as_u64().unwrap_or(0) as usize>=config["terms"].as_array().map_or(0,Vec::len){
                cursor["exhausted"]=json!(true);pending[site]=cursor.clone();state="pagination_unverified";
            }
        }
        pause_blocked_site(app,i,epoch,state);states[site]=json!(state);checkpoint!();
    }
    ensure_active(app,epoch)?;checkpoint!();
    let exhausted=(0..2).filter(|i|args["site"]=="all"||args["site"]==SITES[*i]).all(|i|pending[SITES[i]]["exhausted"]==true);
    Ok(json!({"batches":batches,"listed":listed,"checked":checked,"inserted":inserted,"review":review,"closed":closed,"skipped":skipped,"sites":states,"feed_ids":feed_ids,"sent":0,"requested_limit":limit,"remaining":limit.saturating_sub(checked),"limit_reached":checked>=limit,"outcome":if checked>=limit{"limit_reached"}else if exhausted{"exhausted"}else{"partial"}}))
}
pub fn ipc_login(app:&AppHandle,args:&Value,epoch:u64)->R<Value>{
    let mut out=json!({"sent":0});
    for i in 0..2 {
        if args["site"]!="all"&&args["site"]!=SITES[i]{continue}
        ensure_active(app,epoch)?;
        // Read account view if open; otherwise use a short-lived hidden view.
        match detect_login(app,i,epoch,true) {
            Ok(())=>{let status=login_status(i);let name=status["state"].as_str().unwrap_or("");pause_blocked_site(app,i,epoch,if name=="guest"{"login_required"}else{name});out[SITES[i]]=status;},
            Err(e)=>{ensure_active(app,epoch)?;let state=if e.contains("可能需要平台验证"){"verification_possible"}else{stored_block(i).unwrap_or_else(||blocked_state(&e))};pause_blocked_site(app,i,epoch,state);out[SITES[i]]=json!({"state":state,"open_account_required":stored_block(i).is_some()});},
        }
    }
    ensure_active(app,epoch)?;Ok(out)
}
pub fn ipc_open_account(app:&AppHandle,args:&Value,epoch:u64)->R<Value>{
    let i=if args["site"]=="boss"{0}else{1};
    ensure_active(app,epoch)?;
    let gates=app.state::<PageOperations>();
    let _gate=enter_platform(app,&gates)?;
    if let Some(w)=app.get_webview_window(&format!("{}-account",SITES[i])){
        ensure_active(app,epoch)?;show(&w);
        return Ok(json!({"site":SITES[i],"state":"existing_account_open","manual_action_required":true,"sent":0}));
    }
    if app.get_webview_window(&format!("{}-account",SITES[1-i])).is_some(){
        return Ok(json!({"site":SITES[i],"state":"other_account_open","manual_action_required":true,"sent":0}));
    }
    // Explicit user requested UI only; never invoked through automatic refresh.
    ensure_active(app,epoch)?;
    view(app,i,if i==0{"https://www.zhipin.com/"}else{"https://www.shixiseng.com/"},true,"account",None)?;
    Ok(json!({"site":SITES[i],"state":"account_open","manual_action_required":true,"sent":0}))
}
// Explicit user-requested navigation only. Never called by automated scan.
pub fn ipc_open_resume(app:&AppHandle,args:&Value,epoch:u64)->R<Value>{
    let i=if args["site"]=="boss"{0}else{1};let site=SITES[i];
    ensure_active(app,epoch)?;
    let gates=app.state::<PageOperations>();let _gate=enter_platform(app,&gates)?;
    if let Some(state)=stored_block(i){return Ok(json!({"site":site,"state":state,"open_account_required":true,"manual_action_required":true,"sent":0}))}
    let existing=app.get_webview_window(&format!("{}-account",site));
    if let Some(w)=existing.as_ref(){
        let here=w.url().map_err(|_|"page unavailable")?;
        if let Some(state)=auth_route(i,&here){let s=if state=="guest"{"login_required"}else{state};pause_blocked_site(app,i,epoch,s);return Ok(json!({"site":site,"state":s,"manual_action_required":true,"sent":0}))}
        if page_route(i,&here)=="resume" {ensure_active(app,epoch)?;show(w);return Ok(json!({"site":site,"state":"existing_resume_open","manual_action_required":false,"sent":0}))}
        if !allowed_navigation(i,&here,true,true){return Ok(json!({"site":site,"state":"unsupported_route","manual_action_required":true,"sent":0}))}
    }
    if app.get_webview_window(&format!("{}-account",SITES[1-i])).is_some(){return Ok(json!({"site":site,"state":"other_account_open","manual_action_required":true,"sent":0}))}
    // A new SXS account can only open the regular home page. Resume URL
    // must be an observed, visible, unique link from that account page.
    if i==1{
        let Some(w)=existing else{
            let _lease=store::acquire(site).ok_or("rate_limited")?;
            ensure_active(app,epoch)?;view(app,i,"https://www.shixiseng.com/",true,"account",None)?;
            return Ok(json!({"site":site,"state":"manual_navigation_required","manual_action_required":true,"sent":0}))
        };
        let here=w.url().map_err(|_|"page unavailable")?;
        if !safe(i,here.as_str())||!w.is_visible().unwrap_or(false){return Ok(json!({"site":site,"state":"manual_navigation_required","manual_action_required":true,"sent":0}))}
        let script=format!(r#"(()=>{{{READ}
          const x=cmRead([]);if(x.error||x.authState!=="authenticated")return {{state:/验证/.test(x.error||'')?'verification_possible':x.guest||x.authState==="guest"||/登录/.test(x.error||'')?'login_required':'login_unknown'}};
          const links=[...new Set([...document.querySelectorAll('a[href]')].filter(a=>a.getClientRects().length&&getComputedStyle(a).visibility==='visible'&&getComputedStyle(a).opacity!=='0'&&a.hostname==='resume.shixiseng.com'&&a.protocol==='https:'&&!a.username&&!a.password&&!a.port&&!/login|verify|captcha|passport/i.test(a.pathname)&&/^(在线简历|我的简历|简历管理)(?:\s*[（(]\d{{1,3}}%[）)])?$/.test((a.innerText||'').trim())).map(a=>a.href))];
          return {{url:links.length===1?links[0]:''}}; }})()"#);
        let(tx,rx)=mpsc::channel();w.eval_with_callback(&script,move|v|{let _=tx.send(v);}).map_err(|_|"page unavailable")?;
        let raw=wait_callback(app,epoch,rx,Duration::from_secs(4),"page timeout")?;
        let v:Value=serde_json::from_str(&raw).unwrap_or_default();
        if let Some(state @ ("verification_possible"|"login_required"))=v["state"].as_str(){pause_blocked_site(app,i,epoch,state);return Ok(json!({"site":site,"state":state,"manual_action_required":true,"sent":0}))}
        let target=v["url"].as_str().and_then(|u|Url::parse(u).ok()).filter(|u|page_route(i,u)=="resume");
        let Some(target)=target else{return Ok(json!({"site":site,"state":"manual_navigation_required","manual_action_required":true,"sent":0}))};
        if !w.url().is_ok_and(|u|u==here){return Ok(json!({"site":site,"state":"page_scope_changed","manual_action_required":true,"sent":0}))}
        let _lease=store::acquire(site).ok_or("rate_limited")?;
        ensure_active(app,epoch)?;w.navigate(target).map_err(|_|"page unavailable")?;show(&w);
    }else{
        let _lease=store::acquire(site).ok_or("rate_limited")?;
        ensure_active(app,epoch)?;view(app,i,"https://www.zhipin.com/web/geek/resume",true,"account",None)?;
    }
    Ok(json!({"site":site,"state":"resume_open","manual_action_required":false,"sent":0}))
}
fn page_route(i:usize,u:&Url)->&'static str{
    if !allowed_navigation(i,u,true,true){return "unsupported_route"}
    if let Some(state)=auth_route(i,u){return if state=="guest"{"login_required"}else{state}}
    let path=u.path();let host=u.host_str().unwrap_or("");
    if i==0&&host=="www.zhipin.com"&&(path=="/web/geek/resume"||path.starts_with("/web/geek/resume/"))||i==1&&host=="resume.shixiseng.com"{return "resume"}
    if host!=host_for_site(i){return "other_platform_page"}
    if i==0&&host=="www.zhipin.com"&&path=="/web/geek/chat"{return "chat"}
    if (i==0&&path=="/web/geek/jobs")||(i==1&&path=="/interns"){return "job_list"}
    if path.starts_with(if i==0{"/job_detail/"}else{"/intern/inn_"}){return "job_detail"}
    if path=="/" {return "home"} "other_platform_page"
}
fn host_for_site(i:usize)->&'static str{host(i)}
pub fn ipc_resume(app:&AppHandle,args:&Value,epoch:u64)->R<Value>{
    let i=if args["site"]=="boss"{0}else{1};
    ensure_active(app,epoch)?;
    let gates=app.state::<PageOperations>();
    let _gate=enter_platform(app,&gates)?;
    if let Some(state)=stored_block(i){pause_blocked_site(app,i,epoch,state);return Ok(json!({"site":SITES[i],"state":state,"write_capable":false,"open_account_required":true}))}
    ensure_active(app,epoch)?;
    if let Some(state)=account_open_state(app,i){
        if state=="existing_account_open" {
            let Some(w)=app.get_webview_window(&format!("{}-account",SITES[i])) else{return Err("page unavailable".into())};
            let here=w.url().map_err(|_|"page unavailable")?;
            if let Some(auth)=auth_route(i,&here){
                let auth=if auth=="guest"{"login_required"}else{auth};pause_blocked_site(app,i,epoch,auth);
                return Ok(json!({"site":SITES[i],"state":auth,"write_capable":false}))
            }
            if page_route(i,&here)=="resume"&&w.is_visible().unwrap_or(false){
                let(tx,rx)=mpsc::channel();
                w.eval_with_callback(include_str!("resume_online.js"),move|v|{let _=tx.send(v);}).map_err(|_|"page unavailable")?;
                let raw=wait_callback(app,epoch,rx,Duration::from_secs(5),"page timeout")?;
                if !w.url().is_ok_and(|u|u==here)||!w.is_visible().unwrap_or(false){return Ok(json!({"site":SITES[i],"state":"page_scope_changed","write_capable":false}))}
                if raw.len()>32768{return Err("resume response too large".into())}
                let v=serde_json::from_str::<Value>(&raw).unwrap_or_default();
                if v.is_object()&&v["site"]==SITES[i]&&v["write_capable"]==false {
                    if let Some(state)=v["state"].as_str(){pause_blocked_site(app,i,epoch,if state=="guest"{"login_required"}else{state});}
                    return Ok(v)
                }
                return Ok(json!({"site":SITES[i],"state":"unknown","write_capable":false}))
            }
        }
        return Ok(json!({"site":SITES[i],"state":state,"write_capable":false,"open_account_required":false}))
    }
    let mut lease=store::acquire(SITES[i]).ok_or("rate_limited")?;
    let _cleanup=BackgroundPage(app,i,"import",epoch);
    let url=if i==0{"https://www.zhipin.com/web/geek/resume"}else{"https://www.shixiseng.com/"};
    let w=view(app,i,url,false,"import",Some(epoch))?;
    let mut target=Url::parse(url).unwrap();
    if i==1{
        let search=format!(r#"(()=>{{{READ}
            const v=cmRead([]);if(v.error||v.guest||v.authState==='guest')return {{state:/验证/.test(v.error||'')?'verification_possible':(/登录/.test(v.error||'')||v.guest||v.authState==='guest')?'login_required':'unavailable'}};
            const urls=[...new Set([...document.querySelectorAll('a[href]')].filter(a=>a.getClientRects().length&&getComputedStyle(a).visibility==='visible'&&a.hostname==='resume.shixiseng.com'&&a.protocol==='https:'&&!a.username&&!a.password&&!a.port&&!/login|verify|captcha|passport/i.test(a.pathname)&&/^(在线简历|我的简历|简历管理)(?:\s*[（(]\d{{1,3}}%[）)])?$/.test((a.innerText||'').trim())).map(a=>a.href))];return {{url:urls.length===1?urls[0]:''}} }})()"#);
        let mut found=None;
        for _ in 0..12 {
            thread::sleep(Duration::from_millis(600));ensure_active(app,epoch)?;
            let Ok(here)=w.url() else{return Err("page unavailable".into())};
            if let Some(state)=auth_route(i,&here){let state=if state=="guest"{"login_required"}else{state};pause_blocked_site(app,i,epoch,state);return Ok(json!({"site":SITES[i],"state":state,"write_capable":false}))}
            if !safe(i,here.as_str()){continue}
            let (tx,rx)=mpsc::channel();w.eval_with_callback(&search,move |v|{let _=tx.send(v);}).map_err(|_|"page unavailable")?;
            let raw=wait_callback(app,epoch,rx,Duration::from_secs(3),"page timeout")?;
            if let Ok(v)=serde_json::from_str::<Value>(&raw){
                if let Some(state @ ("verification"|"verification_possible"|"login_required"))=v["state"].as_str(){pause_blocked_site(app,i,epoch,state);return Ok(json!({"site":SITES[i],"state":state,"write_capable":false}))}
                if let Some(url)=v["url"].as_str(){if let Ok(u)=Url::parse(url){
                    if u.scheme()=="https"&&u.host_str()==Some("resume.shixiseng.com")&&u.username().is_empty()&&u.password().is_none()&&u.port().is_none()&&auth_route(i,&u).is_none(){found=Some(u);break}
                }}
            }
        }
        let Some(t)=found else{return Ok(json!({"site":"sxs","state":"unsupported_or_logged_out","write_capable":false}))};
        renew_navigation(app,epoch,&mut lease)?;
        target=t;
        w.navigate(target.clone()).map_err(|_|"page unavailable")?;
    }
    let code=include_str!("resume_online.js");
    for _ in 0..15{
        thread::sleep(Duration::from_millis(600));ensure_active(app,epoch)?;
        let Ok(here)=w.url() else{return Err("page unavailable".into())};
        if let Some(state)=auth_route(i,&here){let state=if state=="guest"{"login_required"}else{state};pause_blocked_site(app,i,epoch,state);return Ok(json!({"site":SITES[i],"state":state,"write_capable":false}))}
        if here.origin()!=target.origin()||here.path()!=target.path(){continue}
        let(tx,rx)=mpsc::channel();
        w.eval_with_callback(code,move |v|{let _=tx.send(v);}).map_err(|_|"page unavailable")?;
        let raw=wait_callback(app,epoch,rx,Duration::from_secs(5),"page timeout")?;
        if raw.len()>32768{return Err("resume response too large".into())}
        let v=serde_json::from_str::<Value>(&raw).unwrap_or_default();
        if v.is_object()&&v["site"]==SITES[i]&&v["write_capable"]==false{
            if let Some(state)=v["state"].as_str(){pause_blocked_site(app,i,epoch,if state=="guest"{"login_required"}else{state});}
            return Ok(v)
        }
    }
    Ok(json!({"site":SITES[i],"state":"unknown","write_capable":false}))
}

#[cfg(test)]
#[test]fn auth_route_does_not_trust_foreign_redirects(){
    assert_eq!(auth_route(0,&Url::parse("https://www.zhipin.com/web/verify").unwrap()),Some("verification"));
    assert_eq!(auth_route(1,&Url::parse("https://passport.shixiseng.com/login").unwrap()),Some("guest"));
    assert_eq!(auth_route(1,&Url::parse("https://evil.example/login").unwrap()),None);
    assert_eq!(blocked_state("平台访问间隔未到，已停止本轮"),"rate_limited");
    assert_eq!(blocked_state("需要平台验证"),"verification_possible");
    assert_eq!(blocked_state("检测到平台验证页面"),"verification");
}

#[cfg(test)]
#[test]fn normal_pagination_requires_visible_url_with_exact_scope(){
 let base="https://www.zhipin.com/web/geek/jobs?query=rust&city=1";
 assert!(valid_next_page(0,base,base,"https://www.zhipin.com/web/geek/jobs?city=1&query=rust&page=2").is_some());
 for u in ["https://www.zhipin.com/web/geek/jobs?city=2&query=rust&page=2","https://www.zhipin.com/web/geek/jobs?city=1&query=rust&page=3","https://www.zhipin.com/web/geek/chat?city=1&query=rust&page=2","https://www.zhipin.com/web/geek/jobs?city=1&query=rust&token=x&page=2"]{assert!(valid_next_page(0,base,base,u).is_none())}
}
pub fn ipc_page_layout(app:&AppHandle,args:&Value,epoch:u64)->R<Value>{
    let i=if args["site"]=="boss"{0}else{1};let site=SITES[i];ensure_active(app,epoch)?;
    let gates=app.state::<PageOperations>();let _gate=enter_platform(app,&gates)?;
    let Some(w)=app.get_webview_window(&format!("{}-account",site)) else{return Ok(json!({"site":site,"state":"account_not_open","sent":0}))};
    if !w.is_visible().unwrap_or(false){return Ok(json!({"site":site,"state":"account_not_visible","sent":0}))}
    let here=w.url().map_err(|_|"page unavailable")?;let route=page_route(i,&here);
    if matches!(route,"verification"|"login_required"){pause_blocked_site(app,i,epoch,route);return Ok(json!({"site":site,"route":route,"state":route,"sent":0}))}
    if !matches!(route,"resume"|"job_list"|"job_detail"|"chat"|"home"|"other_platform_page"){return Ok(json!({"site":site,"state":"unsupported_route","sent":0}))}
    let script=if i==0 && matches!(route,"chat"|"job_detail"){
        format!("(()=>{{ {}\n{}\nconst result=({}); if(result.state==='observed_structure_only'){{result.modal_probe=cmOutreachModal({{}});}} return result; }})()",READ,include_str!("outreach_modal.js"),include_str!("resume_layout.js"))
    }else{include_str!("resume_layout.js").to_owned()};
    let (tx,rx)=mpsc::channel();w.eval_with_callback(&script,move|v|{let _=tx.send(v);}).map_err(|_|"page unavailable")?;
    let raw=wait_callback(app,epoch,rx,Duration::from_secs(6),"page timeout")?;
    if !w.url().is_ok_and(|u|u==here)||!w.is_visible().unwrap_or(false){return Ok(json!({"site":site,"state":"page_scope_changed","sent":0}))}
    if raw.len()>131072{return Err("layout response exceeds bound".into())}
    let mut v=serde_json::from_str::<Value>(&raw).unwrap_or_default();if v["state"]=="verification"{v["state"]=json!("verification_possible");}let out=crate::local_ipc::sanitize_layout(site,route,&v);
    if let Some(state)=out["state"].as_str(){pause_blocked_site(app,i,epoch,state);}
    Ok(out)
}
#[cfg(test)]
#[test]fn layout_does_not_return_untrusted_private_strings(){
    let v=json!({"site":"boss","state":"observed_structure_only","labels":{"个人优势":{"count":1,"samples":[{"self":{"tag":"div","markers":["resume-item","private_token"]},"unexpected":"private_value"}]},"private_label":{"count":7}},"markers":{"resume":1,"private_token":5},"controls":{"text":{"count":1,"labels":["个人优势","private_label"],"value":"private_value"}},"jobs":{"candidate_links":3,"private_count":5},"url":"https://private.invalid","token":"private_value"});
    let result=crate::local_ipc::sanitize_layout("boss","resume",&v);
    assert!(!result.to_string().contains("private"));assert_eq!(result["labels"]["个人优势"]["count"],1);assert_eq!(result["jobs"]["candidate_links"],3);
    assert_eq!(page_route(0,&Url::parse("https://www.zhipin.com/web/geek/jobs?query=private").unwrap()),"job_list");
    assert_eq!(page_route(0,&Url::parse("https://www.zhipin.com/web/geek/chat?query=private").unwrap()),"chat");
    assert_ne!(page_route(0,&Url::parse("https://www.zhipin.com/web/geek/chat/fake").unwrap()),"chat");
    assert_ne!(page_route(0,&Url::parse("https://evil.example/web/geek/chat").unwrap()),"chat");
    assert_eq!(page_route(0,&Url::parse("https://evil.example/web/geek/resume").unwrap()),"unsupported_route");
}

#[cfg(test)]
#[test]
fn platform_lane_releases_after_error_and_panic_and_prevents_overlap(){
    let lanes=PageOperations::default();
    {
        let _first=lanes.enter().unwrap();
        assert!(lanes.enter().is_err());
    }
    assert!(lanes.enter().is_ok());
    let failure=||->R<()> {let _lane=lanes.enter()?;Err("cancelled".into())};
    assert!(failure().is_err());assert!(lanes.enter().is_ok());
    // Panics fail closed (poisoned lock), preventing another view from
    // being opened until native restart instead of overlapping unknown state.
    let _=std::panic::catch_unwind(||{let _lane=lanes.enter().unwrap();panic!("fixture")});
    assert!(lanes.enter().is_err());
}
#[cfg(test)]
#[test]
fn platform_context_conflict_is_fail_closed(){
    assert!(!platform_view_conflict(["main"],"boss-scout-1"));
    assert!(!platform_view_conflict(["main","boss-scout-1"],"boss-scout-1"));
    assert!(platform_view_conflict(["boss-account"],"boss-scout-1"));
    assert!(platform_view_conflict(["boss-account"],"sxs-account"));
    assert!(platform_view_conflict(["boss-scout-1"],"boss-import-1"));
    assert!(platform_view_conflict(["boss-scout-1"],"boss-scout-2"));
    assert!(!platform_view_conflict(["main","boss-account"],"boss-account"));
}
