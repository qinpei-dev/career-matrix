const tabs={records:'全部动态',greeted:'已打招呼',jobs:'已入库',leads:'待核实',sent:'已投递',stars:'收藏',progress:'面试与登记',history:'已处理',log:'巡检日志'};
const messages={chat:'需要你处理',routine:'其他消息'};
const labels={unavailable:'暂不可投递',available:'可以投递',personal:'请接手',verify:'待核回执',unknown:'待核实',sent:'已投递',requested:'等待确认',blocked:'需检查'};
const intentLabels={contact:'交换联系方式',interview:'协调面试',clarification:'具体问题',greeting:'普通问候',resume_request:'简历请求',risk:'风险提醒',verification:'平台验证',rejection:'已婉拒',unknown:'待确认'};
const intentFor=q=>q.intent||'unknown';
let intents=new Map(),timeline=[],lastTimer,refreshQueued=false;
const personal=item=>!['greeting','rejection'].includes(intents.get(item.id)||item.intent);
const stampFmt=new Intl.DateTimeFormat('zh-CN',{month:'2-digit',day:'2-digit',hour:'2-digit',minute:'2-digit',hour12:false});
function go(tab){
  view=tab;
  const home=tab==='home',chat=tab in messages,platform=tab==='platforms';
  const section=home?'home':chat?'chat':'records';
  document.querySelectorAll('#nav button').forEach(b=>{const on=b.dataset.page===section&&!platform;b.classList.toggle('selected',on);b.setAttribute('aria-current',on?'page':'false')});
  $('homePanel').hidden=!home;$('platformPanel').hidden=!platform;
  $('filters').hidden=home||platform;
  $('filters').replaceChildren();
  if(!home&&!platform)for(const [k,label] of Object.entries(chat?messages:tabs)){
    const b=btn(label,()=>go(k));b.classList.toggle('active',k===tab);b.dataset.filter=k;$('filters').append(b);
  }
  if(platform){
    sites();
    // 登录状态只在用户主动点检查时读取，不因切页自动访问。
  }
  $('moreRecords').hidden=!home;
  $('search').value='';$('search').hidden=home||platform||tab==='log';
  $('subtitle').textContent=home?'最近动态':platform?'':(messages[tab]||tabs[tab]);
  $('subtitle').parentElement.hidden=platform;$('feed').hidden=platform;
  if(!platform)render();
  window.scrollTo(0,0);
}
function dashboard(){
  const checks=data.resumeChecks||{},tracked=data.tracking||{};
  intents=new Map((data.queue?.items||[]).filter(x=>x.kind==='chat').map(x=>[x.id,x.intent]));
  const chats=data.items.filter(x=>x.kind==='chat');
  const needs=chats.filter(x=>!x.done&&personal(x)).length;
  const unique=new Set(tracked.discovered||[]);
  const rows=Object.entries(checks).map(([id,r])=>{
    unique.add(id);
    const split=String(r.title||'岗位待核实').split('招聘」_');
    return {id,title:split[0].replace(/^「/,'').replace(/^"/,''),company:(split[1]||'').replace(/招聘-BOSS直聘$/,''),at:r.state==='sent'?r.at:r.contactAt||r.at,state:r.state,greeted:!!r.greeted,url:'https://www.zhipin.com/job_detail/'+id+'.html'};
  });
  const known=new Set(rows.map(r=>r.id));
  for(const item of data.items){
    if(item.kind!=='job')continue;
    const id=item.url?.match(/zhipin\.com\/job_detail\/([\w~-]+)\.html/)?.[1]||item.url||String(item.id);
    unique.add(id);
    if(!known.has(id)){rows.push({...item,state:item.partial?'unknown':'new'});known.add(id)}
  }
  for(const [id,r] of Object.entries(tracked.listings||{})){
    if(!known.has(id)&&/^[\w~-]+$/.test(id))rows.push({...r,id,state:'found',url:'https://www.zhipin.com/job_detail/'+id+'.html'});
  }
  for(const record of data.history||[]){
    if(record.kind!=='greeting'||!['observed','sent'].includes(record.state))continue;
    const url=record.expected?.url;
    if(!url?.includes('/job_detail/'))continue;
    const item=rows.find(r=>r.url?.split('?')[0]===url);
    if(item){item.greeted=true;item.at=record.created}
  }
  timeline=rows.sort((a,b)=>Number(!!b.greeted)-Number(!!a.greeted)||b.at-a.at);
  $('found').textContent=unique.size;
  $('contacted').textContent=rows.filter(r=>r.greeted).length;
  const outreach=data.outreach;
  if($('outreachStatus'))$('outreachStatus').textContent=outreach?.state==='manual_or_limited_greeting'?'「招呼与回复」可为当前会话开启自动问候。联系方式、约面及其他沟通由本人处理。':'自动招呼状态未核实，不会发消息。';
  $('delivered').textContent=rows.filter(r=>r.state==='sent').length;
  $('replies').textContent=new Set(chats.map(r=>r.thread||r.id)).size;
  $('unread').textContent=needs?' '+needs:'';
  const queue=data.queue?.counts||{};
  const jobs=Number(queue.job_review)||0,verify=Number(queue.verify)||0;
  $('pendingInfo').textContent=jobs+' 个岗位待选 · '+verify+' 项待核实 · '+needs+' 条已采集待处理消息';
  $('attention').classList.toggle('needs',needs+jobs+verify>0);
  const flag=data.login?.[0];
  const base=[data.profile?.city,data.profile?.keywords].filter(Boolean).join('  ·  ');
  $('terms').textContent=base+($('scope').value==='sxs'?'':(flag?.state==='authenticated'?'  ·  BOSS '+(Date.now()/1000-flag.at<300?'已登录':'上次已登录'):'')+'  ·  仅只读巡检');
  $('toggle').title='发起一次只读岗位查找';
  $('scope').disabled=data.enabled.some(Boolean)||!!data.busy||isTaskBlocked();
  if(data.enabled.some(Boolean))$('scope').value=data.enabled.every(Boolean)?'all':data.enabled[0]?'boss':'sxs';
}
function renderSimple(list,q){
  if(!['home','records','sent','greeted'].includes(view))return false;
  const rows=timeline.filter(r=>(view!=='greeted'||r.greeted)&&(view!=='sent'||r.state==='sent')&&[r.title,r.company].join(' ').toLowerCase().includes(q));
  if(!rows.length){list.append(el('div',view==='sent'?'还没有已确认的附件投递。首次招呼单独记录。':q?'没有匹配的记录':'还没有动态','empty'));return true}
  let cursor=0;
  function batch(){
    const frag=document.createDocumentFragment();
    const end=Math.min(rows.length,cursor+(view==='home'?6:30));
    for(;cursor<end;cursor++){
      const r=rows[cursor],line=btn('',()=>command('open',r.url));
      line.className='activity';
      const name=el('span','','roleName');
      name.append(el('strong',r.company||'公司待核实'),el('small',r.title));
      const badge=el('span',r.state==='sent'?'已投递':r.greeted?'已打招呼':r.state==='new'?'已入库':r.state==='found'?'已发现':'待核实','activityTag'+(r.greeted?' success':''));
      const note=el('span',r.state==='new'?'':labels[r.state]||'','activityNote');
      line.append(el('i',Array.from(r.company||'职')[0]),name,badge,note,el('time',stampFmt.format(r.at*1000)));
      frag.append(line);
    }
    if(cursor<rows.length&&view!=='home'){const more=btn('加载更多',()=>{more.remove();batch()});frag.append(more)}
    list.append(frag);
  }
  batch();return true;
}
function timer(){
  const on=data.enabled.some(Boolean);
  $('run').textContent=!loaded?'连接中':data.busy?'处理任务中':on?'巡检中':hasActiveTask()?'任务排队中':'已待命';
  $('pulse').classList.toggle('live',on);
  $('clock').hidden=!on;
  $('clock').textContent=data.busy?'正在核实岗位与消息':'下次检查约 '+Math.max(0,Math.ceil((data.next-Date.now()/1000)/60))+' 分钟后';
}
$('scope').value=localStorage.getItem('platform')||'boss';
if(!$('scope').value)$('scope').value='boss';
$('scope').onchange=()=>{localStorage.setItem('platform',$('scope').value);dashboard()};
$('targetEdit').onclick=()=>editProfile();
$('nav').onclick=e=>{const b=e.target.closest('button');if(b)go(b.dataset.page)};
$('options').addEventListener('click',e=>{if(e.target.closest('button'))$('options').hidePopover()},true);
function startUpdates(){
  let dirty=false;
  const signal=()=>{dirty=true;if(!document.hidden&&!lastTimer)lastTimer=setTimeout(()=>{lastTimer=0;dirty=false;refresh()},100)};
  window.addEventListener('matrix-change',signal);
  document.addEventListener('visibilitychange',()=>{if(!document.hidden)signal()});
  window.addEventListener('focus',()=>{signal();refreshTasks()});
  setInterval(()=>{if(document.hidden)return;if(data.enabled.some(Boolean))timer();if(dirty||!loaded||data.enabled.some(Boolean))signal()},30000);
  updateActions();go('home');refresh();startTaskUpdates();
}
startUpdates();
