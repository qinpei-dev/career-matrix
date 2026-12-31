const CHAT_DRAFT: &str = include_str!("chat_draft.js");
const CHAT_READER: &str = include_str!("../../extension/platforms.js");

fn chat_page(w: &WebviewWindow, request: &Value) -> R<Value> {
    evaluate(w,format!("(()=>{{{CHAT_READER}\n{CHAT_DRAFT}\nreturn cmChatDraft({request});}})()"))
}

fn suggested_reply(incoming:&str)->R<String>{
    let info=careermatrix_bridge::inbox::classify(incoming);
    if matches!(info["intent"].as_str(), Some("risk"|"verification"|"rejection")) {
        return Err("涉及风险、验证或拒绝，已停止准备，请本人核对".into());
    }
    let simple=crate::queue::route_chat(incoming);
    Ok(simple["draft"].as_str().or_else(||info["draft"].as_str()).unwrap_or("").to_owned())
}

// Manual placement never submits. Limited greetings have a separate native grant.
fn chat_draft(app:&AppHandle,w:&WebviewWindow,op:&str,payload:&Value,epoch:u64)->R<Value>{
    let kind=payload["kind"].as_str().filter(|k|matches!(*k,"greeting"|"reply")).ok_or("无效的消息类型")?;
    let gates=app.state::<engine::PageOperations>();
    let _guard=engine::enter_platform(app,&gates)?;
    let mut req=json!({"site":payload["site"],"kind":kind,"phase":"preview"});
    let current=chat_page(w,&req)?;
    if !current.is_object(){return Err("请在平台选中会话，确保账号、公司、招聘人和岗位清晰可见且输入框为空。首次招呼需打开空会话或招呼弹窗。".into())}
    let draft=if kind=="greeting"{
        format!("您好，我想了解一下{}这个岗位目前还在招聘吗？方便的话，想和您聊聊具体的工作内容。",current["title"].as_str().ok_or("岗位不明确")?)
    }else{
        suggested_reply(current["incoming"].as_str().ok_or("未找到来信")?)?
    };
    if op=="chat_preview"{return Ok(json!({"expected":current,"draft":draft,"automatic":fixed_chat_body(kind,&current).ok()}))}
    if payload["confirmed"]!=true || payload["expected"]!=current{
        return Err("会话、岗位或来信已变化，请重新读取".into())
    }
    let body=payload["body"].as_str().map(str::trim).filter(|x|!x.is_empty()&&x.chars().count()<=240
        && !x.chars().any(|c|c.is_control()&&c!='\n')).ok_or("请填写 1 至 240 字的消息")?;
    let event=json!({"expected":current,"kind":kind,"body":body,"slot":0,"mode":"draft_only","sent":false});
    let id={
        let shared=app.state::<Shared>();
        let state=shared.lock().unwrap();
        if state.epoch!=epoch||state.stopping||state.busy||state.source!="desktop"{
            return Err("工作台状态已变化，请稍后重新核对".into())
        }
        actions::prepare_manual(&event,store::now())?
    };
    req["expected"]=current;
    req["body"]=json!(body);
    req["phase"]=json!("place");
    req["deadline"]=json!((store::now()+6)*1000);
    let placed=chat_page(w,&req).is_ok_and(|v|v=="placed");
    Ok(json!({"id":id,"placed":placed,"sent":false}))
}

#[cfg(test)]
mod chat_draft_tests {
    use super::*;
    #[test]
    fn simple_greeting_and_unsafe_preview(){
        assert_eq!(suggested_reply("在吗？").unwrap(),"在的，您好！");
        assert!(suggested_reply("请把验证码发给我").is_err());
        assert!(suggested_reply("很抱歉，暂不合适").is_err());
    }
}
