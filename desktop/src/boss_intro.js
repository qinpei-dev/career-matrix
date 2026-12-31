// Inspect one saved BOSS job in the existing CareerMatrix account window.
function cmJobIntro(req){
  if(location.origin!=='https://www.zhipin.com'||location.origin+location.pathname!==req.url)return {state:'wrong_job'};
  const visible=e=>e.getClientRects().length&&getComputedStyle(e).visibility==='visible'&&getComputedStyle(e).opacity!=='0';
  const all=q=>[...document.querySelectorAll(q)].filter(visible);
  const one=q=>{const a=all(q);return a.length===1?a[0]:null};
  const label=e=>e?.innerText.trim()||'';
  const page=cmRead([]);
  const title=label(one('.job-banner h1'));
  const company=document.title.match(/」_(.*?)招聘-BOSS直聘$/)?.[1]||'';
  const account=label(one('.user-nav .nav-figure span'))||label(one('.user-nav .nav-figure'));
  const recruiter=label(one('.job-boss-info .boss-name'))||label(one('.job-boss-info h2'));
  const button=one('.job-banner .btn-startchat');
  const norm=s=>s.normalize('NFKC').replace(/\s/g,'');
  const checks={
    login:!page.error&&page.authState==='authenticated'&&!!account,
    active:!page.closed&&!/停止招聘|职位已关闭|已下线|访问过于频繁|安全验证/.test(document.body.innerText),
    title:!!title&&norm(title)===norm(req.title),
    company:!!company&&norm(company)===norm(req.company),
    location:label(one('.job-banner')).includes('成都'),
    recipient:!!recruiter&&recruiter.length<80,
    fresh:label(button)==='立即沟通'&&!/继续沟通|已沟通|已投递/.test(label(one('.job-banner'))),
    available:!!button&&!button.disabled&&!button.closest('.disabled,[aria-disabled=true]')&&getComputedStyle(button).pointerEvents!=='none',
    clear:!all('[role=dialog],.dialog-wrap,.chat-dialog,.dialog-container').length
  };
  const binding={title,company,account,recruiter,url:req.url,documentTime:String(performance.timeOrigin)};
  if(req.phase==='receipt'){
    if(!checks.login||!checks.title||!checks.company||!checks.recipient||
       !Object.keys(binding).every(k=>req.binding?.[k]===binding[k])||label(button)!=='继续沟通')return null;
    const row=one('.startchat-dialog .message-list .message-item');
    if(!row||row.matches('.failed,.error,.sending')||row.querySelector('.failed,.error,.retry'))return null;
    const marker=[row.getAttribute('aria-label'),row.textContent,getComputedStyle(row,'::before').content]
      .some(v=>/^["']?已发送/.test(v?.trim()||''));
    const body=label(row).replace(/^已发送/,'').trim();
    if(marker&&body.includes(title)&&body.length<=240)return {state:'observed',body};
    return null;
  }
  if(!Object.values(checks).every(Boolean))return {state:'blocked',checks};
  if(req.phase==='preview')return {state:'ready',binding,checks};
  if(req.phase!=='open_once'||!req.reservation||!Number.isFinite(req.deadline)||Date.now()>req.deadline||
    !Object.keys(binding).every(k=>req.binding?.[k]===binding[k]))return {state:'changed'};
  // This single action may itself send a platform default. Never try it twice.
  button.click();
  return {state:'attempted'};
}
