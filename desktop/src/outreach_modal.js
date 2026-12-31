/* Read-only BOSS modal/selected-chat adapter. Never click, fill, focus or
   dispatch events; callers pass only an already-confirmed expected binding.
   Candidate selectors come from existing boss_review/action/conversation
   readers and structural diagnostics, not a verified live write adapter.
   No chat text, private names, page URL, raw IDs or arbitrary DOM returned. */
function cmOutreachModal(expected={}) {
  const out={schema:1,site:"boss",state:"unsupported",route:"unknown",write_capable:false,receipt_verified:false,history_complete:false,
    evidence:{job_page:false,recipient_label:false,company_label:false,job_label:false,account_label:false,authenticated:false,stable_job_id:false,stable_account_id:false,stable_recipient_id:false,stable_company_id:false,stable_thread_id:false},
    controls:{modal_scopes:0,editor_count:0,editable_count:0,send_text_count:0,semantic_send_count:0,enabled_semantic_send_count:0},
    messages:{visible_rows:0,own_rows:0,incoming_rows:0,unclassified_rows:0,expected_own_exact:0}};
  if(location.origin!=="https://www.zhipin.com"||location.username||location.password||location.port)return out;
  const job=/^\/job_detail\/([\w~-]+)\.html$/.exec(location.pathname);
  const chat=/^\/web\/geek\/chat\/?$/.test(location.pathname);
  if(!job&&!chat)return out;
  out.route=job?"job_detail":"chat";
  const text=document.body?.innerText||"";
  // Gate first; uncertainty is a stop, not a retry or permission.
  if(/(?:^|\n)\s*(?:人机验证|安全验证|验证后继续|操作频繁|账号异常|访问过于频繁|访问被拒绝|沟通上限|暂不能发送|暂不可发送|当前职位已下线|职位已关闭|已停止招聘)(?:[。！!：:，,\s]|$)/.test(text)
     || /captcha|verify|passport/i.test(location.pathname)){out.state="platform_blocked";return out;}
  let read=null;
  if(typeof cmRead==="function"){
    try{read=cmRead([])}catch{out.state="platform_state_unknown";return out;}
    if(read?.error||read?.guest||read?.closed){out.state=read?.guest?"login_required":"platform_blocked";return out;}
    out.evidence.authenticated=read?.authState==="authenticated";
  }
  const validStr=(x,max)=>typeof x==="string"&&x.trim().length>0&&x.length<=max&&!/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/.test(x);
  const binding=expected&&["recipient","company","job","account"].every(k=>validStr(expected[k],200));
  const id=expected?.job_id;
  const body=validStr(expected?.body,240)?expected.body:null;
  // Use exact trimmed visible label equality; do not compare by substring,
  // and do not strip internal whitespace (different messages can differ).
  const norm=s=>(typeof s==="string"?s.normalize("NFKC").trim():"");
  const txt=e=>e?.innerText||"";
  const visible=e=>{if(!e?.getClientRects?.().length)return false;const s=getComputedStyle(e);return !["hidden","collapse"].includes(s.visibility)&&s.opacity!=="0";};
  const all=(root,s)=>Array.from(root.querySelectorAll(s)).filter(visible);
  const disabled=e=>{let n=e;for(let tries=0;n&&tries<6;tries++,n=n.parentElement){if(n.disabled||n.getAttribute?.("aria-disabled")==="true"||n.matches?.("[disabled],.disabled")||getComputedStyle(n).pointerEvents==="none")return true;}return false;};
  const leaf=arr=>arr.filter(e=>!arr.some(n=>n!==e&&e.contains?.(n)));
  const unique=xs=>[...new Set(xs)];
  const own=e=>!!e.matches?.(".item-myself,.myself,.right,.self");
  const incoming=e=>!!e.matches?.(".item-friend,.friend,.left,.item-other");
  const titles=job?all(document,".job-banner"):[]; // only proof of known detail route, not recipient binding
  if(job&&typeof id==="string"&&/^[\w~-]{3,160}$/.test(id)&&id===job[1])out.evidence.stable_job_id=true;
  if(job&&binding){
    const parts=(document.title||"").match(/^「(.+?)招聘」_(.+?)招聘-BOSS直聘$/);
    out.evidence.job_page=out.evidence.stable_job_id&&titles.length===1&&!!parts&&norm(parts[1])===norm(expected.job)&&norm(parts[2])===norm(expected.company);
  }
  if(binding){
    const ac=unique(leaf(all(document,".user-nav .nav-figure,.user-nav .nav-figure span"))).filter(e=>norm(txt(e))===norm(expected.account));
    out.evidence.account_label=ac.length===1;
  }
  const modal=all(document,".dialog-wrap,[role=dialog],.dialog-container,.chat-dialog");
  out.controls.modal_scopes=modal.length;
  // Keep only maximal relevant modal scopes containing an editor; nested
  // wrappers sharing one textarea are not two modals, independent roots are.
  const withEditor=modal.filter(n=>all(n,"textarea,[contenteditable=true]").length>0);
  const outer=withEditor.filter(n=>!withEditor.some(other=>other!==n&&other.contains?.(n)));
  let scope=null;
  if(job){if(outer.length===1)scope=outer[0];}
  else if(chat&&modal.length===0){
    const boxes=all(document,".chat-conversation,.chat-con");
    const maximal=boxes.filter(n=>!boxes.some(other=>other!==n&&other.contains?.(n)));
    if(maximal.length===1)scope=maximal[0];
  }
  if(!scope){out.state="modal_or_conversation_unverified";return out;}
  // Exact known title blocks. A title may combine visible names separated by
  // newlines or the common middle dot; no arbitrary body-text searching.
  const headers=leaf(all(scope,".dialog-title,.top-info-content,.chat-title,.chat-header,.chat-info"));
  const chunks=headers.map(e=>norm(txt(e)).split(/[\n·•]+/).map(norm).filter(Boolean));
  if(binding&&headers.length===1){
    out.evidence.recipient_label=chunks[0].filter(x=>x===norm(expected.recipient)).length===1;
    out.evidence.company_label=chunks[0].filter(x=>x===norm(expected.company)).length===1;
  }
  const positions=all(scope,".position-name");
  if(binding&&positions.length===1)out.evidence.job_label=norm(txt(positions[0]))===norm(expected.job);
  const editors=all(scope,"textarea,[contenteditable=true]");
  out.controls.editor_count=editors.length;
  const editable=editors.filter(e=>!disabled(e)&&!e.readOnly&&e.getAttribute("aria-readonly")!=="true");
  out.controls.editable_count=editable.length;
  if(body&&editors.length===1&&editable.length===1)out.evidence.editor_exact=(editors[0].value??txt(editors[0]))===body;
  // Actual structural diagnosis saw a send text control, but no known button
  // selector. Diagnostic exact-text leaf includes span/div, without treating
  // a word as clickable. Only an explicit semantic button is distinguished.
  const send=leaf(all(scope,"button,a,[role=button],.btn,span,div").filter(e=>["发送","发送消息"].includes(norm(txt(e)))||["发送","发送消息"].includes(norm(e.getAttribute("aria-label")))));
  out.controls.send_text_count=send.length;
  const semantic=unique(send.map(e=>e.closest?.("button,a,[role=button],.btn")).filter(e=>e&&scope.contains(e)&&visible(e)&&["发送","发送消息"].includes(norm(txt(e))||norm(e.getAttribute("aria-label")))));
  out.controls.semantic_send_count=semantic.length;
  out.controls.enabled_semantic_send_count=semantic.filter(e=>!disabled(e)).length;
  const messages=all(scope,".message-item");
  out.messages.visible_rows=Math.min(messages.length,500);
  for(const row of messages.slice(0,500)){
    const my=own(row),other=incoming(row);
    if(my===other){out.messages.unclassified_rows++;continue;}
    if(my){
      out.messages.own_rows++;
      const texts=all(row,".text,.message-text");
      if(body&&texts.length===1&&txt(texts[0])===body)out.messages.expected_own_exact++;
    }else out.messages.incoming_rows++;
  }
  // Visible bubbles do not prove full history, real message ID, stable thread,
  // sender account or timestamp. Do not infer first contact or sent receipt.
  out.state="read_only_observation";
  out.evidence.labels_match=binding===true&&out.evidence.account_label&&out.evidence.recipient_label&&out.evidence.company_label&&out.evidence.job_label&&(!job||out.evidence.job_page);
  return out;
}
if(typeof module!=="undefined"&&module.exports)module.exports=cmOutreachModal;
