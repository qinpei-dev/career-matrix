// Only a reserved, explicitly enabled fixed greeting may use the platform
// send control. Manual drafts never submit. Never open chats or retry.
function cmChatDraft(request) {
  const {site,kind}=request;
  const boss=site==='boss';
  const host=boss?'https://www.zhipin.com':'https://www.shixiseng.com';
  if(!['boss','sxs'].includes(site)||location.origin!==host||
    !['greeting','reply'].includes(kind))return null;
  const modal=boss&&/^\/job_detail\/[\w~-]+\.html\/?$/.test(location.pathname);
  const chat=boss?/^\/web\/geek\/chat\/?$/.test(location.pathname):/^\/(message|chat|im)\/?$/.test(location.pathname);
  if(!chat&&!(modal&&kind==='greeting'))return null;
  const page=cmRead([]);
  if(page.error||page.closed||page.authState!=='authenticated')return null;
  const shown=e=>e.getClientRects().length&&getComputedStyle(e).visibility==='visible'&&
    getComputedStyle(e).opacity!=='0'&&!e.closest('[hidden],[inert],[aria-hidden=true]');
  const all=(base,q)=>[...base.querySelectorAll(q)].filter(shown);
  const one=(base,q)=>{const a=all(base,q);return a.length===1?a[0]:null};
  const text=e=>e?.innerText?.trim()||'';
  const account=text(one(document,'.user-nav .nav-figure span,.header .login-status .logined .nickname,header .user-info .user-name,.user-menu .user-name,.account-menu .account-name'))||
    text(one(document,'.user-nav .nav-figure'));
  const dialogs=all(document,'.dialog-wrap,[role=dialog],.dialog-container,.chat-dialog,.el-dialog');
  const roots=dialogs.filter(e=>!dialogs.some(other=>other!==e&&other.contains(e)));
  if(!account||roots.length!==(modal?1:0))return null;
  const box=modal?roots[0]:one(document,'.chat-con,.conversation-panel,.message-panel');
  const row=modal?box:one(document,'.user-list .user-item.active,.user-list li.selected,.user-list li.active,.session-item.active,.conversation-item.active,.chat-list li.active');
  if(!box||!row)return null;
  const header=one(box,'.dialog-title,.top-info-content,.chat-title,.chat-header,.chat-info,.conversation-header');
  const parts=text(header).split(/[\n·•｜|]+/).map(x=>x.trim()).filter(Boolean);
  const name=text(one(row,'.name,.user-name,.boss-name,.recruiter-name'))||(modal?parts[0]:'');
  const company=text(one(row,'.company,.company-name'))||(modal?parts[1]:'');
  const title=text(one(box,'.position-name,.job-name,.job-title'))||text(one(row,'.position-name,.job-name,.job-title'));
  if(![account,name,company,title].every(x=>x&&x.length<=100&&!/[\r\n\u202a-\u202e\u2066-\u2069]/.test(x))||
     name===company||!parts.includes(name)||!parts.includes(company))return null;
  if(modal){
    const match=document.title.match(/^「(.+?)招聘」_(.+?)招聘-BOSS直聘$/);
    if(!match||match[1]!==title||match[2]!==company)return null;
  }
  const editor=one(box,'textarea,[contenteditable=true]');
  if(!editor||editor.disabled||editor.readOnly||editor.closest('[aria-disabled=true],.disabled'))return null;
  const read=()=>editor.tagName==='TEXTAREA'?editor.value:editor.innerText;
  const dispatch=request.phase==='dispatch';
  if(!dispatch&&read().trim())return null;
  const messages=all(box,'.message-item,.chat-message,.msg-item');
  const last=messages.at(-1);
  const opening='您好，想了解一下这个岗位目前还在招聘吗？';
  const msgText=e=>text(one(e,'.text,.message-text,.message-content'));
  const messageId=e=>e?.getAttribute('data-message-id')||e?.getAttribute('data-msg-id')||e?.getAttribute('data-id')||'';
  const outgoing=e=>e.matches('.item-myself,.myself,.right,.self')&&
    !e.matches('.pending,.failed,.sending,.error')&&!e.querySelector('.retry,.failed,.sending,.error');
  const thread=row.getAttribute('data-session-id')||row.getAttribute('data-user-id')||row.getAttribute('data-id')||'';
  const identity={url:location.origin+location.pathname,site,account,name,company,title,thread,documentTime:String(performance.timeOrigin)};
  if(request.phase==='watch'||request.phase==='echo'){
    if(!Object.keys(identity).every(k=>request.expected?.[k]===identity[k]))return null;
    if(request.phase==='echo'){
      if(!last||messages.length!==request.expected.count+1||!outgoing(last)||!messageId(last)||
        msgText(last)!==request.body||messageId(last)===request.expected.last)return null;
      return {observed:messageId(last)};
    }
    if(messages.length===1&&outgoing(last)&&msgText(last)===opening&&
       messageId(last)&&messageId(last)===request.observed)return {waiting:true};
  }
  let incoming='';
  if(kind==='greeting'){
    if(messages.length||(!modal&&!one(box,'.empty-chat,.chat-empty,.no-message,.empty-message')))return null;
    if(modal&&!/打招呼|首次沟通|发送招呼语/.test(text(box)))return null;
  }else{
    if(!last||!last.matches('.item-friend,.friend,.left,.item-other')||last.matches('.item-myself,.myself,.right,.self'))return null;
    incoming=text(one(last,'.text,.message-text,.message-content'));
    if(!incoming||incoming.length>1000||/不合适|暂不考虑|请勿联系|别再发|岗位已满|不再招聘|验证码|转账|保证金/.test(incoming))return null;
  }
  const binding={...identity,incoming,last:messageId(last),count:messages.length,
    openingId:messages.length===2?messageId(messages[0]):''};
  // Compare a previously observed default opener locally before allowing a reply.
  if(messages.length===2&&outgoing(messages[0])){
    binding.priorOpening=msgText(messages[0]).slice(0,241);
  }
  const pure=/^(你好|您好|在吗|您好，在吗|你好，在吗|嗨|哈喽|hello|hi|早上好|下午好|晚上好)[！!？?。~～.]*$/i;
  const fixed=kind==='greeting'?opening:
    pure.test(incoming)?(incoming.includes('在吗')?'在的，您好！':'您好，很高兴认识您！'):'';
  const simpleHistory=messages.length===1||(messages.length===2&&
    outgoing(messages[0])&&binding.openingId&&binding.priorOpening&&binding.priorOpening.length<=240);
  const controls=all(box,'button,[role=button],.btn-send,.send-btn').filter(e=>
    ['发送','发送消息'].includes(text(e))&&!e.closest('form')&&!e.contains(editor));
  binding.canAuto=Boolean(fixed&&controls.length===1&&
    (modal||binding.thread)&&(kind==='greeting'||(simpleHistory&&binding.last)));
  if(request.phase==='preview'||request.phase==='watch')return binding;
  if(request.phase==='auto_fill'||dispatch){
    if(!binding.canAuto||!Number.isSafeInteger(request.reservation)||request.reservation<=0||
       request.body!==fixed||!Number.isFinite(request.deadline)||Date.now()>request.deadline||
       !Object.keys(binding).every(k=>request.expected?.[k]===binding[k]))return null;
    if(dispatch){
      const send=controls[0];
      if(read()!==fixed||send.disabled||send.closest('[aria-disabled=true],.disabled')||
         getComputedStyle(send).pointerEvents==='none')return null;
      send.click();
      return 'attempted';
    }
  }
  if(!['place','auto_fill'].includes(request.phase)||!Object.keys(binding).every(k=>request.expected?.[k]===binding[k])||
     typeof request.body!=='string'||!request.body.trim()||[...request.body].length>240||
     !Number.isFinite(request.deadline)||Date.now()>request.deadline)return null;
  if(editor.tagName==='TEXTAREA')Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype,'value').set.call(editor,request.body);
  else editor.textContent=request.body;
  editor.dispatchEvent(new InputEvent('input',{bubbles:true,inputType:'insertText',data:request.body}));
  return read()===request.body?'placed':null;
}
