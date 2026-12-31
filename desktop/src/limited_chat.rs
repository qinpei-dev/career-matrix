// Only the trusted main window can arm a short-lived grant. No CLI, model,
// platform page or persisted preference can supply a message body.
use std::sync::atomic::{AtomicU64, Ordering};
static CHAT_GENERATION: AtomicU64 = AtomicU64::new(0);
static CHAT_SCOPE: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);
pub(crate) fn stop_chat() {
    let mut grant = CHAT_SCOPE.lock().unwrap();
    *grant = None;
    CHAT_GENERATION
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |v| Some((v | 1) + 1))
        .ok();
}
fn arm_chat(p: &Value, epoch: u64) -> R<Value> {
    let x = &p["expected"];
    if p["enabled"] != true || !matches!(x["site"].as_str(), Some("boss" | "sxs")) {
        return Err("未开启当前会话权限".into());
    }
    let kind = p["kind"].as_str().ok_or("缺少问候类型")?;
    fixed_chat_body(kind, x)?;
    let mut grant = CHAT_SCOPE.lock().unwrap();
    if grant.is_some() {
        return Err("已有自动问候任务".into());
    }
    let generation = CHAT_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let until = store::now() + 1800;
    *grant = Some(
        json!({"generation":generation,"epoch":epoch,"until":until,"expected":x,"kind":kind,"site":x["site"]}),
    );
    Ok(json!({"generation":generation,"until":until}))
}
fn tick_chat(app: &AppHandle, p: &Value, epoch: u64) -> R<Value> {
    let scope = CHAT_SCOPE.lock().unwrap().clone().ok_or("自动问候已停止")?;
    if scope["generation"] != p["generation"] {
        return Err("授权已变化".into());
    }
    let site = scope["site"].as_str().ok_or("缺少平台")?;
    let result = app
        .get_webview_window(&format!("{site}-account"))
        .ok_or_else(|| "平台窗口已关闭".to_string())
        .and_then(|w| limited_chat(app, &w, &scope, epoch));
    let mut grant = CHAT_SCOPE.lock().unwrap();
    if CHAT_GENERATION.load(Ordering::SeqCst) == scope["generation"].as_u64().unwrap_or(0) {
        match &result {
            Ok(v) if v["state"] == "waiting" || v["state"] == "cooldown" => {}
            Ok(v) if v["state"] == "observed" && scope["kind"] == "greeting" => {
                let mut next = scope;
                next["kind"] = json!("reply");
                next["observed"] = v["observed"].clone();
                *grant = Some(next);
            }
            _ => {
                *grant = None;
                CHAT_GENERATION.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    result
}

const OPENING: &str = "您好，想了解一下这个岗位目前还在招聘吗？";

fn fixed_chat_body(kind: &str, snapshot: &Value) -> R<String> {
    if snapshot["canAuto"] != true {
        return Err("无法唯一核实会话、消息或发送按钮，已转人工".into());
    }
    match kind {
        "greeting" if snapshot["count"] == 0 && snapshot["incoming"] == "" => Ok(OPENING.into()),
        "reply" => {
            let text = snapshot["incoming"].as_str().ok_or("缺少来信")?;
            let info = crate::queue::route_chat(text);
            if info["route"] == "greeting_draft" {
                if let Some(body @ ("在的，您好！" | "您好，很高兴认识您！")) =
                    info["draft"].as_str()
                {
                    return Ok(body.to_owned());
                }
            }
            Err("只自动回复纯问候，当前来信请本人处理".into())
        }
        _ => Err("不在自动问候范围内".into()),
    }
}

fn limited_chat(app: &AppHandle, w: &WebviewWindow, payload: &Value, epoch: u64) -> R<Value> {
    let generation = payload["generation"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or("尚未开启自动问候")?;
    let valid = || -> R<()> {
        if CHAT_GENERATION.load(Ordering::SeqCst) != generation
            || generation % 2 == 0
            || payload["epoch"] != epoch
            || payload["until"]
                .as_u64()
                .is_none_or(|t| t <= store::now() || t > store::now() + 1800)
            || !app
                .get_webview_window("main")
                .is_some_and(|main| main.is_visible().unwrap_or(false))
        {
            return Err("自动问候已停止或过期".into());
        }
        let shared = app.state::<Shared>();
        let s = shared.lock().unwrap();
        if s.stopping || s.busy || s.epoch != epoch || s.source != "desktop" {
            return Err("工作台状态变化，已停止".into());
        }
        Ok(())
    };
    valid()?;
    let gates = app.state::<engine::PageOperations>();
    let _guard = engine::enter_platform(app, &gates)?;
    let kind = payload["kind"].as_str().ok_or("缺少类型")?;
    let watching = payload["observed"].as_str().is_some_and(|v| !v.is_empty());
    if watching && kind != "reply" {
        return Err("只能监听问候回复".into());
    }
    let mut req = json!({"site":payload["site"],"kind":kind,"expected":payload["expected"],
        "observed":payload["observed"],"phase":if watching{"watch"}else{"preview"}});
    let current = chat_page(w, &req)?;
    if watching && current["waiting"] == true {
        return Ok(json!({"state":"waiting"}));
    }
    if !current.is_object()
        || (!watching && current != payload["expected"])
        || (watching && current["openingId"] != payload["observed"])
    {
        return Err("页面、招聘人或消息已变化，已停止自动问候".into());
    }
    let body = fixed_chat_body(kind, &current)?;
    valid()?;
    let event = json!({"expected":current,"kind":kind,"body":body,"slot":0,"mode":"limited_greeting","sent":false});
    let id = match actions::reserve(&event, store::now()) {
        Ok(id) => id,
        Err(e) if e == "距离上次操作不足 150 秒" => {
            return Ok(json!({"state":"cooldown"}))
        }
        Err(e) => return Err(e),
    };
    let pending = json!({"id":id,"state":"unverified"});
    req["expected"] = current;
    req["reservation"] = json!(id);
    req["body"] = json!(body);
    req["deadline"] = json!((store::now() + 6) * 1000);
    req["phase"] = json!("auto_fill");
    if valid().is_err() || !chat_page(w, &req).is_ok_and(|v| v == "placed") {
        return Ok(pending);
    }
    // Re-read the complete page binding after the editor's input handlers run.
    std::thread::sleep(Duration::from_millis(300));
    req["phase"] = json!("dispatch");
    if valid().is_err() || !chat_page(w, &req).is_ok_and(|v| v == "attempted") {
        return Ok(pending);
    }
    req["phase"] = json!("echo");
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(450));
        if valid().is_err() {
            break;
        }
        let Ok(result) = chat_page(w, &req) else {
            break;
        };
        if let Some(message) = result["observed"].as_str() {
            if let Ok(db) = store::open() {
                if actions::note_outgoing(&db, id, message).is_ok() {
                    return Ok(json!({"id":id,"state":"observed","observed":message}));
                }
            }
            break;
        }
    }
    Ok(pending)
}

#[cfg(test)]
#[test]
fn limited_templates_do_not_accept_substantive_messages() {
    let reply = |text: &str| fixed_chat_body("reply", &json!({"canAuto":true,"incoming":text}));
    assert_eq!(reply("在吗？").unwrap(), "在的，您好！");
    for text in [
        "在吗？加微信",
        "你好，明天面试",
        "发份简历",
        "电话联系",
        "在吗？薪资多少",
        "不合适",
        "hello, link",
        "我可以入职吗",
        "请回复你好",
    ] {
        assert!(reply(text).is_err());
    }
    assert!(fixed_chat_body("greeting", &json!({"canAuto":true,"count":1,"incoming":""})).is_err());
}
