/* Read-only resume inspection. No clicks, inputs, network or raw DOM output.
   Only explicitly labelled, unambiguous controls are read; unverified layout
   is reported, never inferred as an empty field. */
(() => {
  const host=location.hostname;
  const site=host==="www.zhipin.com"?"boss":host==="resume.shixiseng.com"?"sxs":null;
  const text=document.body?.innerText||"";
  const routeGate=/captcha|verify|passport/i.test(location.pathname);
  const gateLines=text.split(/\n/).map(s=>s.trim()).filter(Boolean);
  const blocked=routeGate||gateLines.some(s=>/^(?:人机验证|安全验证|验证后继续|访问过于频繁|访问被拒绝|验证您的身份|Access Denied|403 Forbidden)(?:[。！!.…]|$)/i.test(s));
  const out={schema:1,captured_at:Math.floor(Date.now()/1000),site,state:"unavailable",account_verified:false,fields:{},field_sources:{},sections:{},unavailable:[],write_capable:false};
  if(blocked){out.state="verification";return out;}
  if(!site || location.protocol!=="https:" || location.username || location.password || location.port || site==="boss"&&!/^\/web\/geek\/resume(?:\/|$)/.test(location.pathname) || site==="sxs"&&!/^\/(?:resume(?:\/|$)|(?:index(?:\.html)?\/?)?$)/i.test(location.pathname))return out;
  if(/登录后继续|登录后查看|请先登录/.test(text)||/login|signin|register/i.test(location.pathname)){out.state="guest";return out;}
  const visible=e=>!!e?.getClientRects?.().length && !["hidden","collapse"].includes(getComputedStyle(e).visibility) && getComputedStyle(e).opacity!=="0";
  const norm=s=>(s||"").normalize("NFKC").replace(/[\s:：]/g,"").trim();
  const safe=s=>(s||"").normalize("NFKC").replace(/(?:https?:\/\/|www\.)[^\s，。；！？、<>"']+/gi,"[链接已隐藏]").replace(/[\w.+-]+@[\w.-]+\.[a-z]+/gi,"[联系方式已隐藏]").replace(/((?:微信号?|wechat|weixin|vx|wx|qq|电话|手机号|邮箱|联系方式)\s*[:：]?\s*)([a-z0-9_][\w.+-]{2,})/gi,"$1[联系方式已隐藏]").replace(/\+?\d(?:[\d(). -]*\d)?/g,v=>(v.match(/\d/g)||[]).length>=7?"[号码已隐藏]":v).trim();
  const fieldNames={name:["姓名"],school:["学校名称","学校"],degree:["学历"],major:["专业"],city:["期望城市","工作城市"],industry:["期望行业"],advantage:["个人优势"],self_evaluation:["自我评价","自我介绍"],intention:["求职意向","期望职位"],skills:["技能","专业技能"]};
  const sectionNames={projects:["项目经历"],education:["教育经历","教育背景"]};
  const labelFor=e=>{
    const direct=[e.getAttribute("aria-label"),e.getAttribute("placeholder"),...Array.from(e.labels||[],x=>x.innerText)];
    return direct.map(norm).filter(Boolean);
  };
  const controls=Array.from(document.querySelectorAll('input:not([type]),input[type=text],input[type=search],textarea,select,[contenteditable=true]')).filter(visible);
  for(const [k,names] of Object.entries(fieldNames)){
    const found=controls.filter(e=>labelFor(e).some(x=>names.includes(x)) && Object.values(fieldNames).filter(other=>labelFor(e).some(x=>other.includes(x))).length===1);
    // Read-only display views often use semantic definition-list entries.
    // Accept a uniquely labelled DT followed immediately by a visible DD;
    // no arbitrary parent text, no label-value heuristics outside this pair.
    const terms=Array.from(document.querySelectorAll("dt")).filter(e=>visible(e)&&names.includes(norm(e.innerText)));
    const displays=terms.filter(e=>e.nextElementSibling?.tagName==="DD"&&visible(e.nextElementSibling)).map(e=>e.nextElementSibling);
    if(found.length===0&&terms.length===1&&displays.length===1){
      const val=safe(displays[0].innerText);
      if(val.length<=2000&&val.trim()){out.fields[k]=val;out.field_sources[k]="definition_pair";continue;}
    }
    if(found.length===1){
      const e=found[0];
      const raw=e.tagName==="SELECT" ? (e.selectedOptions?.length===1?e.selectedOptions[0].textContent:null) : e.value??e.innerText;
      if(typeof raw!=="string"){out.unavailable.push(k);continue;}
      const val=safe(raw);
      if(terms.length>0 && (terms.length!==1 || displays.length!==1 || safe(displays[0].innerText)!==val)){out.unavailable.push(k);continue;}
      if(val.length<=2000){out.fields[k]=val;out.field_sources[k]="labelled_control";continue;}
    }
    out.unavailable.push(k);
  }
  // Read only explicitly named semantic sections, and only record rows if a
  // dedicated data attribute/heading scope exists. Never convert display text
  // to structured projects; absent verified rows remain unknown.
  for(const [k,names] of Object.entries(sectionNames)){
    const heads=Array.from(document.querySelectorAll("h1,h2,h3,h4,[role=heading]")).filter(e=>visible(e)&&names.includes(norm(e.innerText)));
    if(heads.length===1){out.sections[k]={present:true,structured:false};}
    out.unavailable.push(k);
  }
  // Observed BOSS display view (not inferred from navigation labels):
  // per-resume-item h3.title and direct sibling UL. We can count display
  // rows and read one unambiguous advantage paragraph; list row structure
  // for education, projects and intentions is not yet verified.
  if(site==="boss"){
    const labels={advantage:"个人优势",intention:"期望职位",education:"教育经历",projects:"项目经历",skills:"专业技能"};
    const headings=Array.from(document.querySelectorAll(".resume-item h3.title")).filter(visible);
    for(const [k,label] of Object.entries(labels)){
      const hits=headings.filter(h=>norm(h.innerText)===label);
      if(hits.length!==1)continue;
      const h=hits[0], scope=h.closest?.(".resume-item");
      if(!scope||!h.parentElement||!scope.contains(h.parentElement))continue;
      const lists=Array.from(h.parentElement.children||[]).filter(e=>e.tagName==="UL"&&visible(e));
      if(lists.length!==1){out.sections[k]={present:true,structured:false,state:"ambiguous_list"};continue;}
      const ul=lists[0], entries=Array.from(ul.children||[]).filter(e=>e.tagName==="LI"&&visible(e));
      const rows=entries.filter(e=>norm(e.innerText)&&!Array.from(e.querySelectorAll("button,a,[role=button]")).filter(visible).some(x=>/^(?:编辑|添加|新增|删除|保存|取消)$/.test(norm(x.innerText))));
      const empty=entries.length===0||entries.every(e=>/^(?:暂无|尚无|请添加|添加)(?:个人优势|期望职位|教育经历|项目经历|专业技能)?[。！!]*$/.test(norm(e.innerText)));
      out.sections[k]={present:true,structured:false,state:empty?"empty_display":entries.length?"unstructured_display":"unknown",display_rows:Math.min(entries.length,100)};
      if(k!=="advantage"||empty||entries.length!==1||rows.length!==1)continue;
      const row=rows[0], value=safe(row.innerText);
      const actions=Array.from(row.querySelectorAll("button,a,[role=button],input,textarea,select,[contenteditable=true]")).filter(visible);
      if(actions.length||!value||value.length>1500||/^(?:编辑|添加|新增|删除|保存|取消|暂无|请完善)/.test(norm(value)))continue;
      if(Object.hasOwn(out.fields,k)&&out.fields[k]!==value){
        delete out.fields[k];delete out.field_sources[k];if(!out.unavailable.includes(k))out.unavailable.push(k);continue;
      }
      out.fields[k]=value;out.field_sources[k]="boss_scoped_display";
      out.unavailable=out.unavailable.filter(x=>x!==k);
    }
  }
  out.state=Object.keys(out.fields).length||Object.keys(out.sections).length?"partial":"unsupported_layout";
  return out;
})()
