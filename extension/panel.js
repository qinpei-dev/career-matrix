const $=id=>document.getElementById(id);
let mode="job",state={};
const node=(tag,text,cls="")=>{
  const el=document.createElement(tag);
  el.className=cls; el.textContent=text; return el;
};
const button=(label,run,cls="")=>{
  const b=node("button",label,cls);
  b.onclick=()=>action(b,run);
  return b;
};
function feedback(text="") {
  $("feedback").hidden=!text;
  $("feedback").textContent=text;
}
async function action(b,run) {
  const title=b.textContent;
  b.disabled=true; b.textContent="处理中…"; feedback();
  try{await run();}
  catch(e){feedback(e.message);}
  finally{b.disabled=false;b.textContent=title;update();}
}
async function call(op,params={}) {
  const reply=await chrome.runtime.sendMessage({type:"cm-panel",op,...params});
  if(!reply?.ok) throw Error(reply?.error||"请重新加载扩展");
  return reply.data;
}
function link(text,url) {
  const a=node("a",text);
  if(/^https:\/\/www\.(zhipin|shixiseng)\.com\//.test(url)){
    a.href=url;a.target="_blank";a.rel="noopener noreferrer";
  }
  return a;
}
function update(){
  $("hero").classList.toggle("on",state.cmOn);
  $("state").textContent=state.cmPausing?"等待请求结清":state.cmOn?"巡检中":"已暂停";
  $("note").textContent=state.cmNote||"按已设置的求职目标巡检";
  if(!$("toggle").disabled) $("toggle").textContent=state.cmPausing?"核实暂停":state.cmOn?"暂停巡检":"开始巡检";
  $("clock").textContent=state.cmOn && state.next?"下次约 "+new Date(state.next).toLocaleTimeString("zh-CN",{hour12:false}):"每 150 秒";
}
function card(item,live=false) {
  const box=node("article","","card");
  box.append(node("h2",item.title),node("small", [item.company,item.at?new Date(item.at).toLocaleString("zh-CN"):"当前会话"].filter(Boolean).join(" · ")),node("p",item.reason));
  const actions=node("div","","actions");
  if(item.body) {
    const edit=node("textarea","");
    edit.value=item.body;edit.rows=5;edit.maxLength=200;edit.setAttribute("aria-label","修改草稿");
    box.append(edit);
    actions.append(button("复制草稿",async()=>{await navigator.clipboard.writeText(edit.value);feedback("草稿已复制");}));
    if(live) actions.append(node("small","请在原平台核对收件人后自行发送。"));
  }
  if(!live)actions.append(link(item.kind==="job"?"查看岗位 ↗":"查看会话 ↗",item.url));
  if(item.partial||item.match_status==="review") box.append(node("small","待核实，非确认匹配"));
  box.append(actions);
  return box;
}
function display(){
  const items=state.cmItems||[];
  for(const [id,kind] of [["jobs","job"],["chats","chat"]]){
    $(id).classList.toggle("active",mode===kind);
    $(id).querySelector("span").textContent=items.filter(x=>x.kind===kind).length;
  }
  $("manual").textContent=mode==="job"?"＋ 分析当前岗位":"为当前 BOSS 会话拟回复";
  $("review").hidden=mode!=="chat"||!$("review").childElementCount;
  $("receipts").replaceChildren();
  if(mode==="chat") for(const r of state.cmReplies||[]){
    if(!r.pending)continue;
    const el=node("div","","card");
    let who="历史回复";try{const value=JSON.parse(r.who);if(Array.isArray(value))who=value.map(String).join(" · ");}catch{}
    el.append(node("p",who+" 的发送结果待核实，请查看原会话。"),
      node("small","请在原平台核实，面板无法代为确认。"));
    $("receipts").append(el);
  }
  const list=items.filter(x=>x.kind===mode);
  $("list").replaceChildren(...list.map(x=>card(x)));
  if(list.length) return;
  const jobs=mode==="job";
  const empty=node("section","","card empty");
  empty.innerHTML='<svg width="76" height="62" viewBox="0 0 76 62" fill="none" aria-hidden="true"><rect x="10" y="8" width="44" height="49" rx="8" fill="#c9e6d2" transform="rotate(-9 10 8)"/><rect x="21" y="6" width="42" height="49" rx="7" fill="#f1faed" stroke="#2b7259" stroke-width="2"/><path d="M31 19h21M31 27h15M31 35h10" stroke="#438065" stroke-width="3" stroke-linecap="round"/><circle cx="57" cy="41" r="10" fill="#d3faab" stroke="#25614b" stroke-width="3"/><path d="m64 49 8 8" stroke="#25614b" stroke-width="4" stroke-linecap="round"/></svg>';
  empty.append(node("h2",jobs?"还没有匹配的岗位":"暂无未读消息草稿"),
    node("p",jobs?"开始巡检后，在这里查看岗位要求、项目匹配依据和开场白。":"保持聊天页打开。选中会话后，可根据最新来信生成回复。"),
    link(jobs?"打开职位搜索 ↗":"打开聊天页 ↗","https://www.zhipin.com/web/geek/"+(jobs?"jobs":"chat")));
  $("list").append(empty);
}
async function load(redraw=true) {
  state=await chrome.storage.local.get(["cmItems","cmOn","cmNote","cmReplies","cmPausing"]);
  state.next=(await chrome.alarms.get("career-scout"))?.scheduledTime;
  update(); if(redraw) display();
}
async function check(){
  try{const info=await call("status");$("engine").textContent=info.engine==="local"?"●  Rust 已连接 · 本地规则":info.available?"●  Rust 已连接":"●  Rust 已连接 · 本地规则可用";}
  catch{$("engine").textContent="本地连接器未连接";}
}
$("jobs").onclick=()=>{mode="job";display();};
$("chats").onclick=()=>{mode="chat";display();};
$("check").onclick=check;
$("toggle").onclick=()=>action($("toggle"),async()=>{await call(state.cmOn||state.cmPausing?"pause":"start");await load(false);});
$("legacy").onclick=()=>action($("legacy"),()=>call("legacy"));
$("manual").onclick=()=>action($("manual"),async()=>{
  if(mode==="job") {const result=await call("job");await load();feedback(result==="duplicate"?"该岗位已保存，未重复记录。":result==="matched"?"已保存匹配岗位。":"已保存供本人核实，非确认匹配。");return;}
  $("review").replaceChildren();
  const {current,draft,id}=await call("review");
  $("review").replaceChildren(card({...draft,current,id,title:current.header},true));
  $("review").hidden=false;
});
chrome.storage.onChanged.addListener((changes,area)=>{
  if(area==="local" && Object.keys(changes).some(k=>k.startsWith("cm"))) load(Boolean(changes.cmItems||changes.cmReplies));
});
chrome.alarms.onAlarm.addListener(()=>load(false));
load();check();
