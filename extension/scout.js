// Extension worker: read or preview only. Never fill, send, submit, or mark a
// platform action as successful. All external navigation is lease-bound.
const CM_SITE = "https://www.zhipin.com";
const CM_SXS = "https://www.shixiseng.com";
const CM_ALARM = "career-scout";
const CM_INTERVAL = 150000;
const CM_PAGE_GAP = 5000;
const CM_DRAIN_TIMEOUT = 20000;
const cmSet = patch => chrome.storage.local.set(patch);
const cmGet = () => chrome.storage.local.get({
  cmOn:false, cmItems:[], cmSeen:[], cmTurn:0, cmLast:0, cmNote:"尚未开始", cmReplies:[],
  cmBlocked:{}, cmPausing:false,
});
const cmRun = async (tabId,func,...args) =>
  (await chrome.scripting.executeScript({target:{tabId},func,args}))[0]?.result;
let cmBusy=false;
let cmEpoch=0;
let cmStopping=false;
let cmWrites=Promise.resolve();
function cmWrite(task){const job=cmWrites.then(task);cmWrites=job.catch(()=>{});return job;}
// Synchronous activation notice stops using a user-taken tab even if the
// user immediately switches away. Ownership is also removed from session.
const cmTaken=new Set();
const cmInflight=new Set();
let cmUnknown=false;
function cmTrack(run,work) {
  // Start synchronously after the caller's final generation check.
  const promise=Promise.resolve(work());
  if(!run)return promise;
  cmInflight.add(promise);
  promise.then(()=>cmInflight.delete(promise),error=>{
    cmInflight.delete(promise);
    if(error?.uncertain)cmUnknown=true;
  });
  return promise;
}
async function cmDrain() {
  if(!cmInflight.size)return !cmUnknown;
  const pending=Promise.allSettled([...cmInflight]);
  let timer;
  try {
    const completed=await Promise.race([
      pending.then(()=>true),
      new Promise(resolve=>{timer=setTimeout(()=>resolve(false),CM_DRAIN_TIMEOUT);})
    ]);
    return completed&&!cmUnknown;
  } finally {if(timer!==undefined)clearTimeout(timer);}
}

function cmClean(text) {
  return String(text??"").normalize("NFKC")
    .replace(/[\u200b-\u200f\u202a-\u202e\u2060\ufeff]/g,"")
    .replace(/(?:https?:\/\/|www\.)[^\s,，。；;!！？、<>"'（）()【】\[\]]+/gi,"[链接已隐藏]")
    .replace(/[\w.+-]+@[\w.-]+/gi,"[联系方式已隐藏]")
    .replace(/\+?\d[\d ()+\-/]{5,}\d/g,m=>m.replace(/\D/g,"").length>=7?"[号码已隐藏]":m)
    .replace(/(微信号|微信|wechat|weixin|vx|wx|qq|邮箱|手机号|电话号码|电话|联系方式)[:：\s]*([a-z\d_.+-]{3,})/gi,"$1 [联系方式已隐藏]")
    .slice(0,2600);
}
function cmNative(request) {
  return new Promise((resolve,reject)=>chrome.runtime.sendNativeMessage(NATIVE_HOST_NAME,request,res=>{
    if(chrome.runtime.lastError||!res||typeof res.ok!=="boolean"){
      const error=Error("本地连接器回执未核实，已停止新操作");
      error.uncertain=true;
      reject(error);
    }else if(!res.ok)reject(Error("本地连接器未确认操作，已停止"));
    else resolve(res);
  }));
}
function cmUrl(raw,site,job=false) {
  try {
    const u=new URL(raw);
    const origin=site==="boss"?CM_SITE:site==="sxs"?CM_SXS:null;
    if(!origin || u.origin!==origin || u.username || u.password || u.protocol!=="https:")return null;
    if(job && !(site==="boss"?/^\/job_detail\/[\w~-]+\.html$/.test(u.pathname):/^\/intern\/inn_[a-z0-9_-]+\/?$/i.test(u.pathname)))return null;
    if(job){u.search="";u.hash="";}
    return u;
  } catch {return null;}
}
function cmLeaseValid(lease) {
  return Number.isSafeInteger(lease?.lease_until)&&lease.lease_until>Math.floor(Date.now()/1000);
}
function cmCancelled() {return Error("已暂停");}
function cmQuickGuard(run,lease) {
  if(run&&(cmStopping||run.epoch!==cmEpoch)) throw cmCancelled();
  if(lease&&!cmLeaseValid(lease))throw Error("巡检租约已过期，请手动恢复");
}
async function cmGuard(run,lease) {
  cmQuickGuard(run,lease);
  if(run&&!(await cmGet()).cmOn)throw cmCancelled();
  cmQuickGuard(run,lease);
}
async function cmSetCurrent(run,patch,lease) {
  return cmWrite(async()=>{
  await cmGuard(run,lease);
  // No await between the final synchronous check and starting the write.
  cmQuickGuard(run,lease);
  await cmSet(patch);
  cmQuickGuard(run,lease);
  });
}
async function cmRenew(site,lease,run) {
  await cmGuard(run,lease);
  cmQuickGuard(run,lease);
  const result=await cmNative({action:"scout_renew",site,lease_until:lease.lease_until});
  await cmGuard(run);
  if(!result.claimed||!cmLeaseValid(result))throw Error("巡检租约续期失败，已停止");
  lease.lease_until=result.lease_until;
}
async function cmNavigationGate(site,lease,run) {
  await cmGuard(run,lease);
  if(run.lastNavigation!==null){
    const remaining=CM_PAGE_GAP-(Date.now()-run.lastNavigation);
    if(remaining>0)await new Promise(r=>setTimeout(r,remaining));
    await cmGuard(run,lease);
    // Timer implementations or sleep/resume must not shorten the minimum gap.
    if(Date.now()-run.lastNavigation<CM_PAGE_GAP)throw Error("页面访问间隔尚未结束");
  }
  await cmRenew(site,lease,run);
}
async function cmObserve(id,terms=[],run=null,lease=null) {
  await cmGuard(run,lease);
  cmQuickGuard(run,lease);
  const page=await cmRun(id,cmRead,terms);
  await cmGuard(run,lease);
  if(!page||page.error)throw Error(page?.error||"页面读取失败");
  return page;
}
// We intentionally never close tabs: tabs.remove cannot atomically prove that
// the user hasn't just activated them. Only re-use explicitly owned inactive
// tabs that have not been taken over, and never re-use a redirected page.
async function cmVisit(url,site,lease,run,detail=false,terms=[]) {
  const key="cmOwned"+site;
  const target=cmUrl(url,site,detail);
  if(!target)throw Error("非招聘平台地址");
  await cmNavigationGate(site,lease,run);
  if(cmTaken.has(run.tabs[site]))throw Error("你已接手巡检页");
  const stored=(await chrome.storage.session.get(key))[key];
  const owner=stored?.version===2?stored:null;
  await cmGuard(run,lease);
  let tab=owner&&await chrome.tabs.get(owner.id).catch(()=>null);
  await cmGuard(run,lease);
  if(run.tabs[site]&&!tab)throw Error("巡检页已关闭或被接手");
  if(tab){
    if(cmTaken.has(tab.id)||tab.active||!tab.url||tab.url!==owner.url){
      await chrome.storage.session.remove(key);
      throw Error("巡检标签已被接手，请重新开始");
    }
    cmQuickGuard(run,lease);
    if(cmTaken.has(tab.id))throw Error("巡检标签已被接手");
    run.lastNavigation=Date.now();
    tab=await cmTrack(run,()=>chrome.tabs.update(tab.id,{url:target.href}));
  }else{
    cmQuickGuard(run,lease);
    run.lastNavigation=Date.now();
    tab=await cmTrack(run,()=>chrome.tabs.create({url:target.href,active:false}));
  }
  await cmGuard(run,lease);
  if(!tab?.id||cmTaken.has(tab.id)||tab.active)throw Error("巡检标签已被接手");
  run.tabs[site]=tab.id;
  cmQuickGuard(run,lease);
  await chrome.storage.session.set({[key]:{version:2,id:tab.id,url:target.href}});
  for(let i=0;i<24;i++){
    await new Promise(r=>setTimeout(r,500));
    await cmGuard(run,lease);
    const live=await chrome.tabs.get(tab.id);
    await cmGuard(run,lease);
    if(cmTaken.has(tab.id)||live.active)throw Error("你已接手巡检页");
    if(live.status!=="complete")continue;
    const here=cmUrl(live.url,site,detail);
    if(!here||here.pathname!==target.pathname)throw Error("页面已跳转，请检查登录或验证");
    if(!detail&&!Array.from(target.searchParams).every(([k,v])=>here.searchParams.getAll(k).includes(v))) {
      throw Error("搜索条件与预计不一致，请在原页面核对");
    }
    const page=await cmObserve(tab.id,terms,run,lease);
    if(detail?(page.job||page.closed||page.lead):page.knownList){
      await cmGuard(run,lease);
      if(cmTaken.has(tab.id))throw Error("你已接手巡检页");
      await chrome.storage.session.set({[key]:{version:2,id:tab.id,url:live.url}});
      return page;
    }
  }
  throw Error(detail?"未识别完整职位详情":"未识别岗位列表");
}
function cmSafeChat(result) {
  if(result?.can_execute!==false||typeof result.reason!=="string"||typeof result.intent!=="string")
    throw Error("连接器未返回有效的只读来信分类");
  const blocked=result.blocked===true||["risk","verification","unknown"].includes(result.intent);
  const body=!blocked&&result.match===true&&typeof result.body==="string"?cmClean(result.body).slice(0,180):"";
  return {intent:result.intent,reason:cmClean(result.reason).slice(0,300),body,match:Boolean(body),can_execute:false};
}
async function cmDraftChat(text) {
  const preview=cmClean(text);
  if(!preview.trim())throw Error("来信文本为空，请先查看原平台");
  return cmSafeChat(await cmNative({action:"scout_draft",kind:"chat",text:preview}));
}
function cmJobPayload(job){
  return {title:cmClean(job.title).slice(0,100),company:cmClean(job.company).slice(0,100),
    description:cmClean(job.description).slice(0,2300),location:cmClean(job.location).slice(0,120),
    education:cmClean(job.education).slice(0,80),source_url:job.source_url};
}
async function cmDraftJob(job,run,lease) {
  const clean=cmJobPayload(job);
  await cmGuard(run,lease);
  cmQuickGuard(run,lease);
  const result=await cmNative({action:"scout_draft",kind:"job",job:clean});
  await cmGuard(run,lease);
  const status=result.match_status;
  if(!["matched","review","rejected"].includes(status)||result.match!==(status==="matched"))
    throw Error("连接器未返回结构化匹配结果，已停止");
  return {reason:cmClean(result.reason).slice(0,300),match_status:status,match:status==="matched",
    partial:status==="review",body:status==="matched"?cmClean(result.body).slice(0,180):""};
}
async function cmAdd(item,run=null,lease=null,site=null) {
  await cmGuard(run,lease);
  const {cmItems}=await cmGet();
  await cmGuard(run,lease);
  const entry={...item,at:Date.now(),source:"extension"};
  const request={action:"scout_record",item:entry};
  if(run){if(!site||!lease)throw Error("缺少巡检租约");request.site=site;request.lease_until=lease.lease_until;}
  else request.manual=true;
  cmQuickGuard(run,lease);
  const saved=await cmTrack(run,()=>cmNative(request));
  await cmGuard(run,lease);
  if(saved.recorded!==true)return null;
  const row=saved.item;
  if(!row||row.kind!==entry.kind||row.url!==entry.url||typeof row.title!=="string")
    throw Error("连接器未返回已重评记录，不能确认本地卡片");
  const mirror={...row,at:entry.at,source:"extension"};
  if(row.kind==="job"){
    if(!["matched","review"].includes(row.match_status)||row.match!==(row.match_status==="matched"))
      throw Error("连接器返回匹配状态无效");
    mirror.partial=row.match_status==="review";
    mirror.body=mirror.partial?"":cmClean(row.body).slice(0,180);
  }else Object.assign(mirror,cmSafeChat(row));
  await cmSetCurrent(run,{cmItems:[mirror,...cmItems.filter(x=>x.kind!==mirror.kind||
    (mirror.kind==="job"?x.url!==mirror.url:x.title!==mirror.title||x.url!==mirror.url))].slice(0,80)},lease);
  return mirror;
}
async function cmJob(job,manual=false,run=null,lease=null,site=null) {
  if(!job||job.truncated||!job.company||!job.title||!job.source_url)throw Error("请打开完整职位详情后再试");
  const actualSite=cmUrl(job.source_url,"boss",true)?"boss":cmUrl(job.source_url,"sxs",true)?"sxs":null;
  if(!actualSite||(site&&actualSite!==site))throw Error("岗位来源无法核实");
  const url=cmUrl(job.source_url,actualSite,true).href;
  const result=await cmDraftJob({...job,source_url:url},run,lease);
  if(!manual&&result.match_status==="rejected")return "rejected";
  const review=result.match_status!=="matched";
  const saved=await cmAdd({...cmJobPayload({...job,source_url:url}),...result,partial:review,body:review?"":result.body,kind:"job",title:cmClean(job.title).slice(0,100),
    company:cmClean(job.company).slice(0,100),url},run,lease,site);
  return saved?saved.match_status:"duplicate";
}
async function cmPause(note) {
  // Revoke all new automatic operations synchronously. Already-dispatched
  // calls cannot be cancelled atomically: drain their actual results first.
  const epoch=++cmEpoch;
  cmStopping=true;
  await cmWrite(async()=>{
    await cmSet({cmOn:false,cmPausing:true,cmNote:"正在暂停 · 等待已发出的请求结清"});
    await chrome.alarms.clear(CM_ALARM);
    await chrome.action.setBadgeText({text:""});
  });
  const complete=await cmDrain();
  if(epoch!==cmEpoch)return;
  if(!complete){
    await cmWrite(async()=>{
      if(epoch===cmEpoch)await cmSet({cmOn:false,cmPausing:true,cmNote:"已停止新巡检；先前请求回执尚未核实，请勿重启或重复处理"});
    });
    throw Error("已停止新巡检，但先前请求的结果尚未核实");
  }
  await cmWrite(async()=>{
    if(epoch===cmEpoch)await cmSet({cmOn:false,cmPausing:false,cmNote:note});
  });
}
async function cmSite(site,run) {
  await cmGuard(run);
  const response=await cmNative({action:"scout_claim",site});
  await cmGuard(run);
  if(!response.claimed)return "本轮其他入口已检查";
  const lease={lease_until:response.lease_until};
  if(!cmLeaseValid(lease))throw Error("连接器未提供有效巡检租约");
  const {search}=response;
  if(!Array.isArray(search?.terms)||!search.terms.length||search.terms.some(x=>typeof x!=="string"||!x.trim()))
    throw Error("请先设置有效求职目标");
  const terms=[...new Set(search.terms.map(t=>t.trim()))];
  const state=await cmGet();
  await cmGuard(run,lease);
  const term=terms[(state.cmTurn-1)%terms.length];
  const boss=site==="boss",origin=boss?CM_SITE:CM_SXS;
  let added=0,chatNote="请打开消息页";
  const pages=await chrome.tabs.query({url:origin+"/*"});
  await cmGuard(run,lease);
  const chat=pages.find(t=>t.url&&cmUrl(t.url,site)&&/chat|message|notice|\/im\b/i.test(new URL(t.url).pathname));
  if(chat){
    const inbox=await cmObserve(chat.id,terms,run,lease);
    if(inbox.guest===false&&inbox.knownChat===true){
      chatNote="已查消息";
      const url=origin+new URL(chat.url).pathname;
      const seenMessages=new Set(state.cmItems.filter(x=>x.kind==="chat"&&x.url===url).map(x=>x.title));
      for(const raw of (inbox.messages||[]).slice(0,8)){
        await cmGuard(run,lease);
        const title=cmClean(raw).slice(0,420);
        if(!title||seenMessages.has(title))continue;
        seenMessages.add(title);
        if(await cmAdd({kind:"chat",title,url},run,lease,site))added++;
      }
    }else chatNote="登录或会话未核实，跳过消息";
  }
  const searchUrl=new URL(boss?"/web/geek/jobs":"/interns",origin);
  if(search.city!=="全国"){
    const city=boss?search.code:search.city;
    if(typeof city!=="string"||!city)throw Error("搜索地点未设置");
    searchUrl.searchParams.set("city",city);
  }
  searchUrl.searchParams.set(boss?"query":"keyword",boss&&!term.includes("实习")?term+" 实习":term);
  const page=await cmVisit(searchUrl.href,site,lease,run,false,terms);
  const profileKey=JSON.stringify([search.city,terms,search.profile_version??""]);
  const seen=state.cmSeen.filter(x=>x&&typeof x==="object"&&Date.now()-x.at<86400000);
  const card=(page.cards||[]).find(x=>{
    const safe=cmUrl(x.url,site,true);
    return safe&&!seen.some(y=>y.url===safe.href&&y.profileKey===profileKey);
  });
  if(card){
    const cardUrl=cmUrl(card.url,site,true).href;
    const detail=await cmVisit(cardUrl,site,lease,run,true,terms);
    let resolution;
    if(detail.closed===true){resolution="closed";}
    else if(detail.job&&cmUrl(detail.job.source_url,site,true)?.href===cardUrl){
      resolution=await cmJob(detail.job,false,run,lease,site);
      if(resolution==="matched"||resolution==="review")added++;
    }else if(!detail.job&&detail.lead&&cmUrl(detail.lead.source_url,site,true)?.href===cardUrl){
      const saved=await cmAdd({kind:"job",partial:true,match:false,match_status:"review",url:cardUrl,
        title:cmClean(detail.lead.title).slice(0,100),company:cmClean(detail.lead.company).slice(0,100),body:"",
        reason:"待核实 · 信息不完整，请在原页面核对。"},run,lease,site);
      resolution="review";if(saved)added++;
    }else throw Error("职位详情未核实，已暂停此平台");
    await cmSetCurrent(run,{cmSeen:[{url:cardUrl,profileKey,at:Date.now(),resolution},...seen].slice(0,500)},lease);
  }
  return "新增 "+added+" · "+chatNote;
}
async function cmCycle() {
  if(cmBusy||cmStopping)return;
  cmBusy=true;
  const run={epoch:cmEpoch,lastNavigation:null,tabs:{}};
  try{
    const state=await cmGet();
    if(!state.cmOn||Date.now()-state.cmLast<CM_INTERVAL)return;
    if(!chrome.tabs.onActivated?.addListener||!chrome.storage.session?.get||!chrome.storage.session?.set)throw Error("当前浏览器不支持安全的巡检标签接管检查");
    await cmSetCurrent(run,{cmLast:Date.now(),cmTurn:state.cmTurn+1,cmNote:"正在检查"});
    const blocked={...state.cmBlocked};
    const results=[];
    for(const site of ["boss","sxs"]){
      await cmGuard(run);
      let note=blocked[site];
      if(!note){
        try{note=await cmSite(site,run);}
        catch(e){
          cmQuickGuard(run);
          note=blocked[site]=String(e.message||"巡检失败").slice(0,60);
          await cmSetCurrent(run,{cmBlocked:blocked});
        }
      }
      results.push((site==="boss"?"BOSS ":"实习僧 ")+note);
    }
    await cmSetCurrent(run,{cmBlocked:blocked,cmNote:results.join(" / ")});
    if(blocked.boss&&blocked.sxs)await cmPause(results.join(" / ")).catch(()=>{});
  }catch(e){
    if(run.epoch===cmEpoch&&!cmStopping)await cmPause(String(e.message||"巡检失败").slice(0,90)).catch(()=>{});
  }finally{cmBusy=false;}
}
async function cmActive() {
  const [tab]=await chrome.tabs.query({active:true,lastFocusedWindow:true,windowType:"normal"});
  if(!cmUrl(tab?.url,"boss")&&!cmUrl(tab?.url,"sxs"))throw Error("请先打开 BOSS 直聘或实习僧标签页");
  const page=await cmObserve(tab.id);
  return {id:tab.id,page};
}
async function cmCommand(m) {
  if(m.op==="send"||m.op==="receipt"||m.op==="apply")throw Error("请在原平台本人发送、投递和核实；扩展不代为确认回执。");
  if(m.op==="pause")return cmPause("已暂停");
  if(m.op==="status")return cmNative({action:"scout_status"});
  if(cmBusy)throw Error("正在检查，请等本轮结束");
  if(m.op==="start"){
    cmBusy=true;
    const previous=cmEpoch;
    let epoch=null;
    try{
      const state=await cmGet();
      if(previous!==cmEpoch||cmInflight.size||cmUnknown||state.cmPausing)
        throw Error("上次巡检的在途请求尚未核实，请先完成暂停");
      epoch=++cmEpoch;
      cmStopping=false;
      await cmNative({action:"scout_status"});
      if(epoch!==cmEpoch||cmStopping)return;
      await cmWrite(async()=>{
        if(epoch!==cmEpoch||cmStopping)return;
        await cmSet({cmOn:true,cmBlocked:{},cmPausing:false,cmNote:"等待下一轮巡检"});
        if(epoch!==cmEpoch||cmStopping)return;
        await chrome.alarms.create(CM_ALARM,{periodInMinutes:2.5});
      });
    }finally{cmBusy=false;}
    if(epoch===cmEpoch&&!cmStopping)void cmCycle();
    return;
  }
  cmBusy=true;
  try{
    const {id,page}=await cmActive();
    if(m.op==="job")return cmJob(page.job,true);
    if(m.op==="legacy"){
      await chrome.scripting.executeScript({target:{tabId:id},files:["floating.js"]});
      return cmRun(id,()=>window.__careerMatrixFloating.toggle());
    }
    if(m.op!=="review")throw Error("操作无效");
    if(page.guest!==false||page.knownChat!==true)throw Error("登录或会话未核实，请在原平台本人查看");
    const current=await cmRun(id,conversation,{});
    if(!current)throw Error("未能核实收件人和最新来信，请选中具体会话");
    const draft=await cmDraftChat(current.incoming);
    return {draft,current:{header:cmClean(current.header)},id};
  }finally{cmBusy=false;}
}
// Browser-owned pages are never closed. Session ownership only allows reuse;
// an activated/removed page is invalid for background operation.
chrome.tabs.onActivated?.addListener(({tabId})=>{
  cmTaken.add(tabId);
  void (async()=>{
    for(const site of ["boss","sxs"]){
      const key="cmOwned"+site;
      const owner=(await chrome.storage.session.get(key))[key];
      if(owner?.id===tabId)await chrome.storage.session.remove(key);
    }
  })();
});
chrome.tabs.onRemoved?.addListener(tabId=>cmTaken.delete(tabId));
chrome.alarms.onAlarm.addListener(a=>{if(a.name===CM_ALARM)void cmCycle();});
chrome.runtime.onStartup.addListener(()=>cmPause("浏览器重开，请手动开始").catch(()=>{}));
chrome.runtime.onInstalled.addListener(()=>cmPause("准备就绪").catch(()=>{}));
chrome.runtime.onMessage.addListener((m,s,reply)=>{
  if(m?.type!=="cm-panel"||s.id!==chrome.runtime.id||s.url!==chrome.runtime.getURL("panel.html"))return false;
  cmCommand(m).then(data=>reply({ok:true,data}),e=>reply({ok:false,error:e.message}));
  return true;
});
