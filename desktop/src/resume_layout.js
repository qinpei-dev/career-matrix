/* Read-only structural diagnostic. Never emit text values, URLs, raw DOM or
   arbitrary attributes. Only known labels and bounded structural markers. */
(() => {
  const host=location.hostname, site=host==="www.zhipin.com"?"boss":host==="resume.shixiseng.com" || host==="www.shixiseng.com"?"sxs":null;
  const out={schema:1,site,state:"unsupported",route:site==="boss"&&/^\/web\/geek\/resume(?:\/|$)/.test(location.pathname)?"boss_resume":host==="resume.shixiseng.com"?"sxs_resume_host":site?"platform_page":"unknown",labels:{},markers:{},controls:{},field_controls:{}};
  if(!site||location.protocol!=="https:"||location.username||location.password||location.port)return out;
  const text=document.body?.innerText||"";
  if(/人机验证|安全验证|验证后继续|访问过于频繁|访问被拒绝|验证您的身份|Access Denied|403 Forbidden/i.test(text)||/captcha|verify|passport/i.test(location.pathname)){out.state="verification";return out;}
  if(/登录后继续|登录后查看|请先登录/.test(text)||/login|signin|register/i.test(location.pathname)){out.state="guest";return out;}
  const visible=e=>!!e?.getClientRects?.().length&&!["hidden","collapse"].includes(getComputedStyle(e).visibility)&&getComputedStyle(e).opacity!=="0";
  const norm=s=>(s||"").normalize("NFKC").trim().replace(/[\s:：]/g,"");
  const labels=["在线简历","我的简历","简历管理","个人信息","基本信息","姓名","个人优势","自我评价","自我介绍","求职意向","期望职位","期望行业","期望薪资","期望城市","工作城市","教育经历","教育背景","学校名称","学校","学历","专业","项目经历","项目名称","项目描述","工作经历","实习经历","技能","专业技能","编辑","添加","新增","保存","取消"];
  const known=new Set(labels);
  const tags=new Set(["H1","H2","H3","H4","H5","DIV","SPAN","P","LABEL","BUTTON","A","SECTION","ARTICLE","LI","UL","DL","DT","DD","INPUT","TEXTAREA","SELECT"]);
  const safeTag=e=>tags.has(e?.tagName)?e.tagName.toLowerCase():"other";
  // Fixed vocabulary only, never output arbitrary class names. This avoids
  // class tokens generated from an account or secret.
  const markerList=["resume","resume-item","resume-section","resume-info","resume-content","resume-box","resume-module","resume-title","resume-edit","resume-item-title","resume-item-content","resume-info-item","resume-name","resume-text","resume-user","resume-detail","resume-preview","resume-left","resume-right","item","item-title","item-content","item-header","item-body","item-info","title","sub-title","section-title","section-content","section-header","content","content-wrap","text","name","edit","add","item-edit","form-item","form-label","form-content","label","value","input","input-wrap","dialog","dialog-wrap","dialog-content","el-dialog","el-form-item","el-form-item__label","el-form-item__content","form-group","info","info-item","info-title","info-content","user-info","user-name","user-detail","education","project","skill","education-item","project-item","skill-item","education-list","project-list","skill-list"];
  const markers=new Set(markerList);
  const structure=e=>({tag:safeTag(e),markers:Array.from(e?.classList||[]).filter(v=>markers.has(v)).slice(0,8)});
  const pool=Array.from(document.querySelectorAll("h1,h2,h3,h4,h5,[role=heading],div,span,p,label,button,a,dt,dd")).filter(visible);
  // Leafmost exact label avoids counting all wrapper ancestors.
  for(const e of pool){
    const l=norm(e.innerText);
    if(!known.has(l))continue;
    if(Array.from(e.children||[]).some(c=>visible(c)&&norm(c.innerText)===l))continue;
    const b=out.labels[l]||(out.labels[l]={count:0,samples:[]});b.count++;
    if(b.samples.length<3)b.samples.push({self:structure(e),parent:structure(e.parentElement),grandparent:structure(e.parentElement?.parentElement),siblings:Array.from(e.parentElement?.children||[]).filter(visible).slice(0,8).map(structure)});
  }
  for(const m of markerList){const count=Array.from(document.getElementsByClassName(m)).filter(visible).length;if(count)out.markers[m]=Math.min(count,1000);}
  for(const e of Array.from(document.querySelectorAll("input,textarea,select,[contenteditable=true]")).filter(visible)){
    const t=e.tagName==="INPUT"?(["text","search","month","date","radio","checkbox","number","password","email","tel"].includes(e.type)?e.type:"other_input"):e.tagName==="TEXTAREA"?"textarea":e.tagName==="SELECT"?"select":"contenteditable";
    const b=out.controls[t]||(out.controls[t]={count:0,labels:[]});b.count++;
    for(const l of new Set([e.getAttribute("aria-label"),e.getAttribute("placeholder"),...Array.from(e.labels||[],x=>x.innerText)].map(norm))){
      if(known.has(l)){
        if(!b.labels.includes(l))b.labels.push(l);
        const f=out.field_controls[l]||(out.field_controls[l]={visible_count:0,editable_count:0,readonly_count:0,disabled_count:0,types:[]});
        f.visible_count++;if(!f.types.includes(t))f.types.push(t);
        const disabled=!!e.disabled||e.getAttribute("aria-disabled")==="true";
        const readonly=!!e.readOnly||e.getAttribute("aria-readonly")==="true";
        if(disabled)f.disabled_count++;if(readonly)f.readonly_count++;if(!disabled&&!readonly)f.editable_count++;
      }
    }
  }
  const validLink=a=>{
    try{const u=new URL(a.href);return u.origin===location.origin&&u.protocol==="https:"&&!u.username&&!u.password&&!u.port&&(site==="boss"?/^\/job_detail\/[\w~-]+\.html$/:/^\/intern\/inn_[a-z0-9_-]+\/?$/i).test(u.pathname)?u.pathname:null}catch{return null}
  };
  const allVisible=s=>Array.from(document.querySelectorAll(s)).filter(visible);
  const countLabels=(labels)=>allVisible("a,button,[role=button]").filter(e=>labels.includes(norm(e.innerText))||labels.includes(norm(e.getAttribute("aria-label")))).length;
  out.jobs={
    candidate_links:new Set(allVisible("a[href]").map(validLink).filter(Boolean)).size,
    list_items:allVisible(".job-card-wrapper,.intern_item,.job-card").length,
    search_controls:countLabels(["搜索","查找职位","搜索职位"]),
    next_controls:countLabels(["下一页","下页","下一页>"]),
    headings:allVisible("h1,h2,h3,[role=heading]").length
  };
  out.resume_sections={};
  if(site==="boss"&&out.route==="boss_resume"){
    const headings=allVisible(".resume-item h3.title");
    for(const l of ["个人优势","期望职位","教育经历","项目经历","专业技能"]){
      const hits=headings.filter(h=>norm(h.innerText)===l);if(hits.length!==1)continue;
      const h=hits[0],scope=h.closest?.(".resume-item");if(!scope||!h.parentElement||!scope.contains(h.parentElement))continue;
      const lists=Array.from(h.parentElement.children||[]).filter(e=>e.tagName==="UL"&&visible(e));
      const ctrls=Array.from(scope.querySelectorAll("button,a,[role=button],.edit,.add,.item-edit")).filter(visible);
      const actions={edit:0,add:0,save:0,cancel:0,other:0};
      for(const c of ctrls){
        const label=[c.innerText,c.getAttribute("aria-label"),c.getAttribute("title")].map(norm).find(x=>["编辑","添加","新增","保存","取消"].includes(x));
        const key=label==="编辑"?"edit":label==="添加"||label==="新增"?"add":label==="保存"?"save":label==="取消"?"cancel":"other";
        actions[key]++;
      }
      out.resume_sections[l]={list_count:lists.length,display_rows:lists.length===1?Array.from(lists[0].children||[]).filter(e=>e.tagName==="LI"&&visible(e)).length:0,actions};
    }
  }
  // Outreach controls are observed, never clicked, focused or populated.
  if(site==="boss"){
    const leaf=(arr)=>arr.filter(e=>!arr.some(n=>n!==e&&e.contains?.(n)));
    const exact=(root,words,selector="a,button,[role=button]")=>leaf(Array.from(root.querySelectorAll?.(selector)||[]).filter(e=>visible(e)&&words.includes(norm(e.innerText||e.getAttribute("aria-label")||e.getAttribute("title")))));
    const disabled=e=>[e,e.parentElement,e.parentElement?.parentElement].some(n=>!!n&&(n.disabled||n.getAttribute?.("aria-disabled")==="true"||n.matches?.("[disabled],.disabled")||getComputedStyle(n).pointerEvents==="none"));
    const starts=exact(document,["立即沟通"],"a,button,[role=button],.btn-startchat");
    const continues=exact(document,["继续沟通"],"a,button,[role=button],.btn-startchat");
    const greeting=exact(document,["打招呼","发消息"]);
    const boxes=allVisible(".chat-conversation");
    const modal=allVisible(".dialog-wrap,[role=dialog],.dialog-container,.chat-dialog");
    const scopes=[...new Set([...boxes,...modal])];
    const editors=[...new Set(scopes.flatMap(x=>Array.from(x.querySelectorAll?.("textarea,[contenteditable=true]")||[]).filter(e=>visible(e)&&!disabled(e)&&!e.readOnly&&e.getAttribute("aria-readonly")!=="true")))];
    const send=[...new Set(scopes.flatMap(x=>exact(x,["发送","发送消息"],"a,button,[role=button],.btn")))];
    const enabledSend=send.filter(e=>!disabled(e));
    const blocked=/操作频繁|账号异常|沟通上限|沟通次数.*上限|暂不能发送|暂不可发送|暂时无法发送|访问过于频繁|访问被拒绝|人机验证|安全验证/.test(text);
    const isChat=/^\/web\/geek\/chat(?:\/|$)/.test(location.pathname);
    // An editor seen on an existing conversation isn't proof it is the first
    // greeting or that its recipient matches an approved job. Never assert
    // write capability, and never claim that a click on start is navigation.
    const prefillCandidate=isChat&&boxes.length===1&&editors.length===1&&enabledSend.length===1&&modal.length===0&&!blocked;
    out.outreach={
      start_controls:starts.length,start_enabled:starts.filter(e=>!disabled(e)).length,
      continue_controls:continues.length,continue_enabled:continues.filter(e=>!disabled(e)).length,
      greeting_controls:greeting.length,conversation_scopes:boxes.length,modal_scopes:modal.length,
      scoped_editors:editors.length,scoped_send_controls:send.length,scoped_send_enabled:enabledSend.length,
      blocked_signal:blocked,existing_chat_route:isChat,prefill_candidate:prefillCandidate,
      first_contact_preview_verified:false,write_capable:false,
      state:blocked?"blocked":prefillCandidate?"existing_chat_editor_observed":starts.length>0?"start_action_requires_confirmation":continues.length>0?"existing_conversation_link":"no_verified_editor"
    };
  }
  out.state="observed_structure_only";return out;
})()
