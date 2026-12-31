use crate::{
    check,
    engine::{self, Shared, R},
};
use careermatrix_bridge::{actions, profile, store};
use serde_json::{json, Value};
use std::{sync::mpsc, time::Duration};
use tauri::{AppHandle, Manager, WebviewWindow};

const ACTION: &str = include_str!("../../extension/action.js");
fn inspect(w: &WebviewWindow, opts: &Value) -> R<Value> {
    evaluate(w,format!("(()=>{{{ACTION}\nreturn cmAction({opts});}})()"))
}
fn evaluate(w: &WebviewWindow, script: String) -> R<Value> {
    if !w.is_visible().unwrap_or(false) {
        return Err("请先打开平台并选中要处理的会话或投递弹窗".into());
    }
    let url = w.url().map_err(|_| "页面已关闭")?;
    if !engine::safe(
        if w.label() == "boss-account" { 0 } else { 1 },
        url.as_str(),
    ) {
        return Err("请检查登录和网站地址".into());
    }
    let (tx, rx) = mpsc::channel();
    w.eval_with_callback(script, move |result| {
        let _ = tx.send(result);
    })
    .map_err(|_| "无法读取当前页面")?;
    let raw = rx
        .recv_timeout(Duration::from_secs(6))
        .map_err(|_| "未收到页面回执，请勿重复操作")?;
    serde_json::from_str(&raw).map_err(|_| "页面未返回有效内容".into())
}
fn prepare(w: &WebviewWindow, kind: &str) -> R<Value> {
    if !matches!(kind, "apply" | "reply" | "meeting") {
        return Err("不支持的动作".into());
    }
    let value = inspect(w, &json!({"kind":kind}))?;
    if !value.is_object() {
        return Err(if kind == "apply" {
            "请选定站内简历并保持投递确认弹窗打开。无法核实岗位、公司或附件时，请在原页操作。"
        } else {
            "请选中收到来信的会话。若页面无法识别，请复制草稿在原页回复。"
        }
        .into());
    }
    if kind == "apply" {
        let p = profile::read()?;
        if p["resume"].as_str().unwrap_or("").is_empty() || p["resume"] != value["resume"] {
            return Err("站内选中的简历与个人设置不一致，请核对名称".into());
        }
    }
    Ok(value)
}
include!("chat_draft.rs");
include!("limited_chat.rs");
include!("boss_intro.rs");

#[tauri::command]
pub async fn workflow(
    window: WebviewWindow,
    app: AppHandle,
    op: String,
    payload: Value,
) -> R<Value> {
    check(&window)?;
    let epoch=app.state::<Shared>().lock().unwrap().epoch;
    if op=="chat_stop" {
        stop_chat();
        return Ok(json!(true))
    }
    if op=="chat_arm" {
        return arm_chat(&payload,epoch);
    }
    tauri::async_runtime::spawn_blocking(move || dispatch(app, op, payload, epoch))
        .await
        .map_err(|_| "操作未完成，请核对平台记录")?
}
fn dispatch(app: AppHandle, op: String, payload: Value, epoch:u64) -> R<Value> {
    if matches!(op.as_str(),"setup"|"draft"|"pin"|"unpin"){
        let mut args=payload;
        // These commands are sourced by the local feed-card UI, never a
        // receipt ID. Preserve setup's independent profile schema.
        if op!="setup"{args["source"]=json!("feed");}
        return crate::assistant::execute(&op,&args).map_err(|_|"请核对记录和草稿（1 至 240 字）".to_string());
    }
    if op=="queue_record" {
        let source=payload["source"].as_str().ok_or("缺少记录来源")?;
        let id=payload["id"].as_i64().ok_or("无效编号")?;
        let db=store::open().map_err(|_|"本地记录不可用")?;
        return crate::queue::record(&db,source,id).map_err(|_|"该本地记录不存在或已变更".into());
    }
    if op=="profile"{
        let original=payload["original"].as_object().ok_or("请重新打开资料编辑页")?;
        let fields=payload["fields"].as_object().ok_or("资料格式错误")?;
        let prior=Value::Object(original.clone());let mut next=prior.clone();
        for (key,value) in fields{
            if !matches!(key.as_str(),"name"|"target"|"city"|"keywords"|"education"|"facts"|"resume"|"engine"){return Err("不支持的资料字段".into())}
            if !value.is_string(){return Err("资料格式错误".into())}
            next[key]=value.clone();
        }
        profile::save_if_unchanged(&prior,&next)?;
        return Ok(json!(true));
    }
    if op == "receipt" {
        let db = store::open().map_err(|_| "无法打开本地记录")?;
        actions::receipt(
            &db,
            payload["id"].as_i64().ok_or("无效编号")?,
            payload["next"].as_str().ok_or("缺少回执")?,
        )?;
        return Ok(json!(true));
    }
    if op=="chat_tick" {
        return tick_chat(&app,&payload,epoch);
    }
    if op=="confirm" {
        return Err("此版本只登记待本人执行；请在原平台亲自发送或投递".into());
    }
    if !matches!(op.as_str(),"inspect"|"prepare_manual"|"chat_preview"|"place_draft"){return Err("操作无效".into());}
    let state = app.state::<Shared>();
    if state.lock().unwrap().source != "desktop" {
        return Err("当前操作需要切换到内置浏览器。其他入口请在原平台核对后发送。".into());
    }
    let site = payload["site"]
        .as_str()
        .filter(|s| matches!(*s, "boss" | "sxs"))
        .ok_or("请选择平台")?;
    let w = app
        .get_webview_window(&format!("{site}-account"))
        .ok_or("请先在工作台打开对应平台并选择会话或投递弹窗")?;
    let kind = payload["kind"].as_str().ok_or("无效类型")?;
    if matches!(op.as_str(),"chat_preview"|"place_draft") {
        return chat_draft(&app,&w,&op,&payload,epoch);
    }
    let current = prepare(&w, kind)?;
    if op == "inspect" {
        return Ok(current);
    }
    if op != "prepare_manual" || payload["confirmed"] != true || payload["expected"] != current {
        return Err("页面或收件人已变化，请重新确认".into());
    }
    let event =
        json!({"expected":current,"kind":kind,"body":payload["body"],"slot":payload["slot"],"mode":"manual","sent":false});
    if kind == "meeting" {
        let slot = payload["slot"].as_u64().ok_or("缺少面试时间")?;
        let db = store::open().map_err(|_| "无法打开本地记录")?;
        let stamp: String = db
            .query_row(
                "SELECT strftime('%Y-%m-%d %H:%M',?1,'unixepoch','+8 hours')",
                [slot],
                |r| r.get(0),
            )
            .map_err(|_| "时间格式无效")?;
        if !payload["body"].as_str().unwrap_or("").contains(&stamp) {
            return Err("约面话术必须包含选定的北京时间".into());
        }
    }
    // This is deliberately local-only, even if page identity happens to be
    // readable: never fill/submit a site form or click a recruiter action.
    if !w.is_visible().unwrap_or(false){return Err("原页面已关闭，请重新核对".into());}
    let state=state.lock().unwrap();
    if state.epoch!=epoch||state.source!="desktop"||state.stopping{
        return Err("操作状态已变化，请重新核对".into());
    }
    let id=actions::prepare_manual(&event,store::now())?;
    Ok(json!({"id":id,"state":"prepared","sent":false,"requires_user":true}))
}
