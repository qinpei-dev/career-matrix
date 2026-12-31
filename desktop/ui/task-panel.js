/* The task panel calls only the bounded local IPC API via Tauri. No webpage text
 * is interpreted as markup, a command, or a reason to access a platform. */
let cmTasks=[],taskLoaded=false,taskLoading=false,taskMutating=false,taskIssue='',taskKey='',accountKey='',lastTaskPoll=0;
const taskStates={queued:'排队中',running:'正在查找',pause_requested:'正在暂停',paused:'已暂停',partial:'部分完成',interrupted:'已中断',cancel_requested:'正在取消',cancelled:'已取消',complete:'已结束',failed:'未完成'};
const siteStates={local_cooldown:'等待本地访问间隔',batch_limit:'本批已完成',exhausted:'已查完可用列表',page_scope_changed:'页面已切换',resume_open:'简历窗口已打开',existing_resume_open:'已有简历窗口',complete:'已检查',limit_reached:'达到本次数量上限',partial:'部分完成',verification:'需要本人验证',verification_possible:'可能触发验证，待核实',login_required:'需要登录',guest:'需要登录',login_unknown:'登录状态未知',authenticated:'已登录',unknown:'状态未知',rate_limited:'访问间隔未到，已停止',pagination_unverified:'未能确认下一页',unsupported_list:'无法确认列表结构',unsupported_detail:'无法确认详情结构',page_unavailable:'页面暂不可用',account_open:'平台窗口已打开',existing_account_open:'已有平台窗口',other_account_open:'另一个平台窗口已打开',blocked:'平台限制，已停止',ready:'已读取',unsupported_or_logged_out:'入口或登录状态未核实'};
const taskOps={jobs_scan:'查找岗位',login_refresh:'登录检查',login_open:'打开平台',resume_inspect:'简历检查',resume_open:'打开简历页',page_layout:'页面结构检查'};
const activeTaskStates=new Set(['queued','running','pause_requested','cancel_requested']);
const resumableTaskStates=new Set(['paused','partial','interrupted']);
function countTask(x){return Number.isSafeInteger(x)&&x>=0?x:0}
function hasActiveTask(){return cmTasks.some(t=>activeTaskStates.has(t.state))}
function hasPausedTask(){return cmTasks.some(t=>t.op==='jobs_scan'&&resumableTaskStates.has(t.state))}
function isTaskBlocked(){return !taskLoaded||taskMutating||hasActiveTask()}
function siteLabel(site){return site==='boss'?names[0]:site==='sxs'?names[1]:site==='all'?'两个平台':''}
function safeTask(t){
 if(!t||!Number.isSafeInteger(t.request_id)||t.request_id<1||!Object.hasOwn(taskOps,t.op)||!Object.hasOwn(taskStates,t.state))return null;
 const countKeys=['checked','listed','inserted','review','skipped','closed','requested_limit','next_batch_at'];
 const copyCounts=(x)=>Object.fromEntries(countKeys.filter(k=>Number.isSafeInteger(x?.[k])&&x[k]>=0).map(k=>[k,x[k]]));
 const result=copyCounts(t.result),progress=copyCounts(t.progress);
 result.outcome=['partial','limit_reached','exhausted'].includes(t.result?.outcome)?t.result.outcome:'';
 result.limit_reached=t.result?.limit_reached===true;
 const knownSite=['boss','sxs','all'];
 const site=knownSite.includes(t.site)?t.site:knownSite.includes(t.args?.site)?t.args.site:knownSite.includes(t.progress?.site)?t.progress.site:knownSite.includes(t.result?.site)?t.result.site:'';
 const limit=countTask(t.limit??t.args?.limit??t.result?.requested_limit??t.progress?.requested_limit);
 const sites={};
 for(const key of ['boss','sxs']){
  const raw=t.result?.sites?.[key]??t.result?.[key]??t.progress?.sites?.[key];
  const state=typeof raw==='string'?raw:raw?.state;
  if(Object.hasOwn(siteStates,state))sites[key]=state;
 }
 const single=t.result?.state;
 if((site==='boss'||site==='sxs')&&Object.hasOwn(siteStates,single))sites[site]=single;
 return {request_id:t.request_id,op:t.op,state:t.state,site,limit,progress,result,sites,updated:countTask(t.updated)};
}
function taskStatus(t){
 if(t.state==='complete'&&t.op==='jobs_scan'){
  if(t.result.outcome==='exhausted')return '已查完可用列表';
  if(t.result.limit_reached)return '本次数量目标已达到';
  if(t.result.outcome==='partial')return '部分完成';
  return '已结束，核对结果';
 }
 return taskStates[t.state];
}
function taskButton(text,action,disabled=false){
 const b=btn(text,action);b.disabled=disabled;return b;
}
function renderTaskPanel(force=false){
 const sig=JSON.stringify([taskLoaded,taskIssue,taskMutating,cmTasks,data.busy,data.enabled,data.source]);
 if(!force&&sig===taskKey)return;taskKey=sig;
 const list=$('taskList'),focused=document.activeElement?.dataset?.taskAction;
 $('taskNotice').textContent=taskIssue?taskIssue:taskMutating?'正在提交本地操作…':hasPausedTask()?'可继续旧任务，也可用不同条件查找。':'';
 $('taskRefresh').disabled=taskLoading||taskMutating;
 list.replaceChildren();
 if(!taskLoaded){list.append(el('p','暂时无法读取任务。点击刷新记录后重试。','taskEmpty'));return;}
 if(!cmTasks.length){list.append(el('p','还没有查找任务。选好平台和数量，点击「查找岗位」。','taskEmpty'));return;}
 const active=cmTasks.filter(t=>activeTaskStates.has(t.state)||resumableTaskStates.has(t.state));
 const terminal=cmTasks.filter(t=>!active.includes(t));
 const visible=[...active,...terminal.slice(0,3)];
 function makeRow(t){
  const row=el('article','','taskRow');
  const info=el('div','','taskInfo'),title=el('div','','taskTitle');
  title.append(el('strong',taskOps[t.op]+' #'+t.request_id),el('span',siteLabel(t.site),'taskSite'));
  const status=el('span',taskStatus(t),'taskState '+(activeTaskStates.has(t.state)?'active':resumableTaskStates.has(t.state)||t.state==='failed'||t.result.outcome==='partial'?'attention':''));
  const result=t.result,progress=t.progress;
  const checked=Math.max(countTask(progress.checked),countTask(result.checked));
  const inserted=Math.max(countTask(progress.inserted),countTask(result.inserted));
  const review=Math.max(countTask(progress.review),countTask(result.review));
  info.append(title);
  if(t.op==='jobs_scan'){
   info.append(el('p','已核实 '+checked+(t.limit?' / '+t.limit:'')+' · 新入库 '+inserted+' · 待核实 '+review,'taskNumbers'));
   if(t.limit&&activeTaskStates.has(t.state)){
    const bar=el('progress','');bar.max=t.limit;bar.value=Math.min(checked,t.limit);bar.setAttribute('aria-label','已核实岗位进度');info.append(bar);
   }
   if(t.state==='failed')info.append(el('p','未完成。已入库和已核实的记录仍保留。','taskHint'));
  }
  if(t.state==='queued'&&t.result.next_batch_at)info.append(el('p','下批最早开始时间 '+new Date(t.result.next_batch_at*1000).toLocaleTimeString(),'taskHint'));
  for(const key of ['boss','sxs'])if(t.sites[key])info.append(el('p',siteLabel(key)+'：'+siteStates[t.sites[key]],'taskHint'));
  if(t.op==='resume_inspect'&&t.state==='complete')info.append(el('p','只读检查，未修改在线简历。','taskHint'));
  row.append(info,status);
  const actions=el('div','','taskActions');
  const add=(label,op)=>{
   const b=taskButton(label,()=>mutateTask(op,t.request_id),taskMutating);
   b.dataset.taskAction=op+':'+t.request_id;actions.append(b);
  };
  if(t.op==='jobs_scan'&&['queued','running'].includes(t.state))add('暂停','pause');
  if(t.op==='jobs_scan'&&resumableTaskStates.has(t.state))add('继续','resume');
  if(t.op==='jobs_scan'&&['queued','running','paused','partial','pause_requested','interrupted'].includes(t.state))add('取消','cancel');
  if(t.op==='jobs_scan'&&['complete','failed','paused','partial','cancelled','interrupted'].includes(t.state))actions.append(taskButton('查看岗位',()=>go('jobs')));
  row.append(actions);
  return row;
 }
 visible.forEach(t=>list.append(makeRow(t)));
 if(terminal.length>3){
  const more=el('details','','taskPast');
  more.open=false;more.append(el('summary','更早的任务（'+(terminal.length-3)+'）'));
  terminal.slice(3).forEach(t=>more.append(makeRow(t)));list.append(more);
 }
 if(focused){const b=[...list.querySelectorAll('button')].find(x=>x.dataset.taskAction===focused&&!x.disabled);if(b)b.focus({preventScroll:true})}
}
function renderAccountBrief(){
 const sig=JSON.stringify([data.login,data.accounts,data.source,loaded,data.notes]);
 if(sig===accountKey)return;accountKey=sig;
 const box=$('accountBrief');box.replaceChildren();
 if(!loaded||data.source!=='desktop')return;
 for(let i=0;i<2;i++){
  const access=siteAccess(i,String(data.notes?.[i]||''));
  const row=el('div','','accountBriefRow');
  row.append(el('strong',names[i]),el('span',access.label,'accountStatus '+access.state));
  const b=taskButton(access.state==='warning'?'处理登录 / 验证':'管理登录',()=>go('platforms'));
  row.append(b);box.append(row);
 }
}
function requiresLogin(site){
 const blocking=['guest','login_required','verification','verification_possible'];
 const states=(data.login||[]).map(v=>blocking.includes(v?.state));
 return site==='all'?(states[0]&&states[1]):states[site==='sxs'?1:0];
}
function updateTaskControls(){
 const ready=loaded&&!!data.profile?.target,legacy=data.enabled.some(Boolean);
 const globalPending=[...pending].some(k=>/^(start|stop|source):/.test(k));
 const blocked=isTaskBlocked();
 $('toggle').disabled=!loaded||globalPending||(!legacy&&ready&&!plugin()&&(blocked||data.busy||data.source!=='desktop'));
 $('toggle').textContent=!loaded?'等待本地服务':!ready?'填写求职资料':plugin()?'打开插件目录':legacy?'暂停巡检':taskMutating?'正在提交…':hasActiveTask()?'任务进行中':!taskLoaded?'等待读取任务':'查找岗位';
 $('scope').disabled=legacy||!!data.busy||blocked;
 $('batchLimit').disabled=legacy||!!data.busy||blocked;
 $('quickStart').disabled=!loaded||legacy||!!data.busy||blocked||data.source!=='desktop';
}
async function refreshTasks(){
 if(taskLoading||document.hidden)return;taskLoading=true;lastTaskPoll=Date.now();
 const hadActive=hasActiveTask();
 try{
  const response=await invoke('cm_task',{op:'list',payload:{}});
  if(!Array.isArray(response?.tasks))throw new Error('invalid task list');
  cmTasks=response.tasks.slice(0,30).map(safeTask).filter(Boolean);
  taskLoaded=true;taskIssue='';
 }catch{
  taskLoaded=false;taskIssue='任务连接失败。可以刷新记录；不会自动重试平台访问。';
 }finally{
  taskLoading=false;updateTaskControls();renderTaskPanel();if(view==='platforms')sites();if(loaded){timer();if(hadActive&&!hasActiveTask()&&taskLoaded)refresh();}
 }
}
async function mutateTask(action,id){
 if(taskMutating)return;
 if(!['pause','resume','cancel'].includes(action)||!Number.isSafeInteger(id)||id<=0)return;
 const existing=cmTasks.find(t=>t.request_id===id&&t.op==='jobs_scan');
 if(!existing)return;
 if(action==='resume'&&existing.site&&requiresLogin(existing.site)){go('platforms');return toast('请先本人完成登录或验证并手动检测登录，再继续任务。');}
 taskMutating=true;updateTaskControls();renderTaskPanel();
 try{
  const receipt=await invoke('cm_task',{op:action,payload:{request_id:id}});
  if(receipt?.request_id===id&&Object.hasOwn(taskStates,receipt.state))existing.state=receipt.state;
  await refreshTasks();await refresh();
  toast(({pause:'已请求暂停',resume:'已请求继续',cancel:'已请求取消'})[action]+' #'+id+'，请查看实际任务状态。');
 }catch{
  toast('没有确认操作成功。请刷新任务记录，再根据当前状态处理。');
 }finally{taskMutating=false;updateTaskControls();renderTaskPanel();}
}
async function startTask(site){
 if(!loaded||!taskLoaded||taskMutating)return;
 if(!data.profile?.target)return editProfile();
 if(!['boss','sxs','all'].includes(site)||data.source!=='desktop')return toast('请使用内置浏览器。');
 if(data.busy||data.enabled.some(Boolean)||isTaskBlocked())return toast('请先处理现有任务，避免重复访问。');
 if(requiresLogin(site)){go('platforms');return toast('所选平台需先由本人完成登录或验证，再手动检测登录。');}
 const limit=Number($('batchLimit').value);
 if(![10,20,50].includes(limit))return toast('请选择本次数量。');
 taskMutating=true;updateTaskControls();renderTaskPanel();
 try{
  const r=await invoke('cm_task',{op:'start',payload:{site,limit}});
  if(!Number.isSafeInteger(r?.request_id)||r.request_id<=0)throw new Error('missing task receipt');
  if(r.state==='existing_task'){await refreshTasks();return toast('任务 #'+r.request_id+' 已存在，请继续或取消。');}
  toast('任务 #'+r.request_id+' 已受理，请查看进度。');
  if(!cmTasks.some(t=>t.request_id===r.request_id))cmTasks.unshift({request_id:r.request_id,op:'jobs_scan',state:'queued',site,limit,progress:{},result:{},sites:{},updated:0});
  await refreshTasks();await refresh();if(view!=='home')go('home');
 }catch{toast('未确认创建新任务。请先刷新任务记录，不要连续重试。');await refreshTasks();}
 finally{taskMutating=false;updateTaskControls();renderTaskPanel();}
}
function startTaskUpdates(){
 $('taskRefresh').onclick=refreshTasks;
 refreshTasks();
 setInterval(()=>{
  if(!document.hidden&&!taskMutating&&(hasActiveTask()||Date.now()-lastTaskPoll>=15000))refreshTasks();
 },5000);
}

$('privacyOpen').onclick=()=>{$('privacyDialog').showModal();$('privacyStatus').textContent='点击检查保护状态，仅读取本机保护状态。';};
$('privacyCheck').onclick=async()=>{
 const b=$('privacyCheck');b.disabled=true;
 try{
  const v=await invoke('cm_task',{op:'privacy',payload:{}});
  if(!v||typeof v!=='object')throw new Error('invalid privacy status');
  const labels={private:'访问权限已收敛',not_private:'访问权限未收敛',unverified:'尚未确认',absent:'目录尚不存在'};
  const state=Object.hasOwn(labels,v.data_directory)?labels[v.data_directory]:'尚未确认';
  const summaries=[['数据库文件',v.sqlite_files],['敏感文件',v.sensitive_root_files],['简历相关目录',v.review_directories_only],['备份目录',v.backup_directories_only]].filter(([,x])=>x&&typeof x==='object').map(([label,x])=>label+'：已保护 '+countTask(x.private)+'；未保护 '+countTask(x.not_private)+'；未确认 '+countTask(x.unverified));
  $('privacyStatus').textContent=['数据目录：'+state,...summaries,v.application_encryption===true?'应用级加密：已启用（仅当前检查范围）':'应用级加密：未启用；权限保护不等于加密。'].join('\n');
 }catch{$('privacyStatus').textContent='未能确认本机保护状态。请先不要共享本地文件或备份。';}
 finally{b.disabled=false}
};
