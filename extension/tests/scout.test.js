const {test}=require("node:test");
const assert=require("node:assert/strict");
const vm=require("node:vm");
const fs=require("node:fs");
const manifest=JSON.parse(fs.readFileSync("extension/manifest.json"));
function setup(drainDelay=20000){
  const store={},session={},events={},native=[],tabs=[],navs=[],actions=[],runs=[];
  const on=name=>({addListener(fn){events[name]=fn;}});
  let time=1700000000000;
  class FakeDate extends Date { static now(){return time;} }
  const cfg={terms:["Agent 开发实习","Python 后端"],city:"成都",code:"101270100"};
  let serial=10, lastLease={};
  const api={
    action:{onClicked:on("open"),setBadgeText:async()=>{}},
    sidePanel:{open:async v=>actions.push(v)},
    alarms:{onAlarm:on("alarm"),clear:async()=>{},create:async(n,opts)=>actions.push(opts)},
    storage:{local:{get:async defaults=>({...defaults,...store}),set:async v=>Object.assign(store,v)},
      session:{get:async key=>({[key]:session[key]}),set:async v=>Object.assign(session,v),remove:async key=>delete session[key]}},
    runtime:{id:"ext",onMessage:on("message"),onInstalled:on("install"),onStartup:on("startup"),
      getURL:path=>"chrome-extension://ext/"+path,
      sendNativeMessage(host,m,reply){
        native.push(m);
        if(m.action==="scout_claim"){
          const until=Math.floor(time/1000)+150;lastLease[m.site]=until;
          reply({claimed:true,lease_until:until,search:cfg,ok:true});return;
        }
        if(m.action==="scout_renew"){
          if(lastLease[m.site]!==m.lease_until||m.lease_until<=Math.floor(time/1000)){
            reply({ok:true,claimed:false});return;
          }
          const until=lastLease[m.site]=Math.floor(time/1000)+150;
          reply({ok:true,claimed:true,lease_until:until});return;
        }
        if(m.action==="scout_record"){
          if(m.site&&(lastLease[m.site]!==m.lease_until||m.lease_until<=Math.floor(time/1000))){
            reply({ok:false});return;
          }
          const row=m.item.kind==="chat"?{...m.item,intent:"interview",match:true,body:"本地草稿",reason:"需核实",can_execute:false,blocked:false}:m.item;
          reply({ok:true,recorded:true,item:row});return;
        }
        if(m.action==="scout_draft"){
          reply({ok:true,match:true,match_status:"matched",body:"draft",reason:"evidence"});return;
        }
        reply({ok:true,available:true});
      }},
    tabs:{query:async()=>[],onActivated:on("activated"),onRemoved:on("removed"),
      create:async o=>{const tab={...o,id:serial++,status:"complete"};tabs.push(tab);navs.push({id:tab.id,url:o.url,time});return tab;},
      update:async(id,o)=>{const tab=tabs.find(t=>t.id===id);Object.assign(tab,o);navs.push({id,url:o.url,time});return tab;},
      get:async id=>{const tab=tabs.find(t=>t.id===id);if(!tab)throw Error("missing");return {...tab};}},
    scripting:{executeScript:async ({target,func,args})=>{
      runs.push({id:target.tabId,func:func?.name,args});
      const url=tabs.find(t=>t.id===target.tabId)?.url;
      const boss=url?.includes("zhipin");
      const job=boss?"https://www.zhipin.com/job_detail/demo.html":"https://www.shixiseng.com/intern/inn_demo";
      return [{result:{cards:[{title:"Agent 开发实习生",url:job}],messages:[],guest:false,knownList:true,
        job:{title:"Agent 开发实习生",company:boss?"demo":"intern",description:"RAG",location:"成都",education:"本科",source_url:url}}}];
    }},
  };
  const ctx=vm.createContext({chrome:api,URL,console,Date:FakeDate,setTimeout:(fn,ms)=>{if(ms>=20000)return setTimeout(fn,drainDelay);time+=ms;fn();},clearTimeout});
  ctx.importScripts=(...files)=>files.forEach(f=>vm.runInContext(fs.readFileSync("extension/"+f,"utf8"),ctx));
  ctx.importScripts("background.js");
  return {api,store,events,ctx,native,tabs,navs,actions,runs,advance(ms){time+=ms}};
}
test("toolbar and legacy external send/receipt/apply all refuse without side effects",async()=>{
  const {events,actions,ctx,native,runs}=setup();
  assert.ok(fs.existsSync("extension/"+manifest.side_panel.default_path));
  await events.open({id:1,windowId:2});
  assert.equal(actions[0].windowId,2);
  assert.equal(events.message({type:"cm-panel",op:"send"},{id:"ext",url:"https://www.zhipin.com/"},()=>{}),false);
  for(const op of ["send","receipt","apply"]){
    await assert.rejects(ctx.cmCommand({op,id:1,confirmed:true,body:"forged",at:1}),/原平台本人/);
  }
  assert.equal(native.length,0);assert.equal(runs.length,0);
  const panel=fs.readFileSync("extension/panel.js","utf8");
  const html=fs.readFileSync("extension/panel.html","utf8");
  assert.doesNotMatch(panel,/call\(["'](?:send|receipt|apply)["']/);
  assert.doesNotMatch(html,/id="send"|确认发送/);
  assert.match(panel,/复制草稿/);
});
test("one owned inactive tab per site, 5s gap, 150s round, structured job once",async()=>{
  const {ctx,store,native,tabs,navs,advance}=setup();
  store.cmOn=true;
  await ctx.cmCycle();
  assert.equal(tabs.length,2);assert.equal(navs.length,4);
  assert.ok(tabs.every(t=>!t.active));
  assert.ok(navs.slice(1).every((n,i)=>n.time-navs[i].time>=5000));
  const drafts=native.filter(x=>x.action==="scout_draft");
  assert.equal(drafts.length,2);
  assert.ok(drafts.every(m=>m.job.location==="成都"&&m.kind==="job"&&!m.text));
  assert.ok(native.filter(x=>x.action==="scout_record").every(m=>m.site&&Number.isInteger(m.lease_until)));
  assert.equal(store.cmItems[0].body,"draft");
  await ctx.cmCycle();
  assert.equal(navs.length,4);
  advance(150000);
  await ctx.cmCycle();
  assert.equal(native.filter(x=>x.action==="scout_draft").length,2);
  assert.equal(navs.length,6);
  assert.equal(tabs.length,2);
  await ctx.cmPause("stop");
  assert.equal(store.cmOn,false);
  await ctx.cmCycle();assert.equal(navs.length,6);
});
test("block verification per site; no retries",async()=>{
  const {api,ctx,store,native,navs,advance}=setup();
  api.scripting.executeScript=async()=>[{result:{error:"需要登录"}}];
  store.cmOn=true;
  await ctx.cmCycle();
  assert.equal(store.cmOn,false);
  assert.equal(navs.length,2);
  assert.equal(native.filter(x=>x.action==="scout_draft").length,0);
  advance(200000);
  await ctx.cmCycle();assert.equal(navs.length,2);
});
test("pause while native renew is delayed stops navigation and queue",async()=>{
  const {ctx,store,api,native,navs}=setup();
  const original=api.runtime.sendNativeMessage;
  let release,requested;
  const wait=new Promise(r=>{requested=r;});
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_renew"){
      requested();release=()=>original(host,m,reply);return;
    }
    original(host,m,reply);
  };
  store.cmOn=true;
  const pending=ctx.cmCycle();await wait;
  await ctx.cmPause("stop");release();await pending;
  assert.equal(navs.length,0);
  assert.equal(native.filter(x=>x.action==="scout_record").length,0);
  assert.equal(store.cmOn,false);assert.equal(store.cmNote,"stop");
});
test("pause after read began does not draft or record",async()=>{
  const {ctx,store,api,native,navs}=setup();
  const original=api.scripting.executeScript;
  let release,started;
  const wait=new Promise(r=>{started=r;});
  api.scripting.executeScript=opts=>new Promise(resolve=>{started();release=()=>resolve(original(opts));});
  store.cmOn=true;
  const pending=ctx.cmCycle();await wait;await ctx.cmPause("stop");release();await pending;
  assert.equal(navs.length,1);
  assert.ok(!native.some(x=>["scout_draft","scout_record"].includes(x.action)));
});
test("expired or rejected lease fails closed",async()=>{
  const {ctx,store,api,native,navs}=setup();
  const original=api.runtime.sendNativeMessage;
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_renew")return reply({ok:true,claimed:false});
    original(host,m,reply);
  };
  store.cmOn=true;
  await ctx.cmCycle();assert.equal(navs.length,0);
  assert.ok(!native.some(x=>x.action==="scout_record"));
  assert.equal(store.cmOn,false);
});
test("user takeover never navigates or closes taken tab",async()=>{
  const {ctx,store,api,events,tabs,navs,native}=setup();
  const original=api.scripting.executeScript;
  api.scripting.executeScript=async opts=>{
    if(tabs.find(t=>t.id===opts.target.tabId)?.url.includes("zhipin")){
      events.activated({tabId:opts.target.tabId});
    }
    return original(opts);
  };
  store.cmOn=true;
  await ctx.cmCycle();
  assert.equal(navs.filter(x=>x.url.includes("zhipin")).length,1);
  assert.ok(native.some(x=>x.action==="scout_record"&&x.site==="sxs"));
});
test("guest/unknown message page never counted as confirmed logged-in",async()=>{
  const {ctx,api,store,native}=setup();
  store.cmOn=true;
  api.tabs.query=async ({url})=>url.includes("shixiseng")?[{id:50,url:"https://www.shixiseng.com/message"}]:[];
  const original=api.scripting.executeScript;
  api.scripting.executeScript=async opts=>opts.target.tabId===50?[{result:{guest:true,knownChat:true,messages:["Example\n你好"]}}]:original(opts);
  await ctx.cmCycle();
  assert.ok(!native.some(x=>x.action==="scout_record"&&x.item.kind==="chat"));
  assert.ok(native.some(x=>x.action==="scout_record"&&x.item.kind==="job"));
});
test("chat classification local, sanitized and never sent to model",async()=>{
  const {ctx,api,store,native}=setup();
  store.cmOn=true;
  api.tabs.query=async ({url})=>url.includes("shixiseng")?[{id:50,url:"https://www.shixiseng.com/message"}]:[];
  const original=api.scripting.executeScript;
  api.scripting.executeScript=async opts=>opts.target.tabId===50?[{result:{guest:false,knownChat:true,messages:["Example\n面试邀请","Example2\n约聊"]}}]:original(opts);
  await ctx.cmCycle();
  assert.equal(native.filter(x=>x.action==="scout_record"&&x.item.kind==="chat").length,2);
  assert.ok(native.every(x=>!(x.action==="scout_draft"&&x.kind==="chat")));
  assert.doesNotMatch(ctx.cmClean("电话 13000000000"),/13000000000/);
});

test("native rejected/duplicate record cannot create local history",async()=>{
  const {ctx,api,store,native}=setup();
  store.cmOn=true;
  const original=api.runtime.sendNativeMessage;
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_record"){native.push(m);return reply({ok:true,recorded:false});}
    original(host,m,reply);
  };
  await ctx.cmCycle();
  assert.equal((store.cmItems||[]).length,0);
  assert.ok(native.filter(m=>m.action==="scout_record").every(m=>m.item.description&&m.item.location&&m.item.education));
});
test("pause with record request already in flight does not mirror queue or send another",async()=>{
  const {ctx,api,store,native,navs}=setup();
  store.cmOn=true;
  const original=api.runtime.sendNativeMessage;
  let release,started;
  const wait=new Promise(r=>{started=r;});
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_record"){native.push(m);started();release=()=>reply({ok:true,recorded:true,item:m.item});return;}
    original(host,m,reply);
  };
  const pending=ctx.cmCycle();await wait;
  let finished=false;const pausing=ctx.cmPause("stop").then(()=>{finished=true;});
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(finished,false);assert.equal(store.cmPausing,true);assert.notEqual(store.cmNote,"stop");
  release();await pausing;await pending;
  assert.equal(finished,true);assert.equal(store.cmPausing,false);
  assert.equal(navs.length,2);assert.equal((store.cmItems||[]).length,0);
  assert.equal(native.filter(m=>m.action==="scout_record").length,1);
  assert.equal(store.cmOn,false);
});
test("manual import uses explicit manual:true and never fills conversation",async()=>{
  const {ctx,api,tabs,native,runs}=setup();
  const current="https://www.zhipin.com/job_detail/demo.html";
  tabs.push({id:50,url:current,active:true,status:"complete"});
  api.tabs.query=async()=>[{id:50,url:current}];
  assert.equal(await ctx.cmCommand({op:"job"}),"matched");
  assert.ok(native.some(m=>m.action==="scout_record"&&m.manual===true&&!m.site&&!m.lease_until));
  assert.ok(runs.every(r=>r.func!=="conversation"));
});
test("trusted panel keeps asynchronous reply channel alive",async()=>{
  const {events}=setup();
  const result=await new Promise(resolve=>{
    const retained=events.message({type:"cm-panel",op:"status"},{id:"ext",url:"chrome-extension://ext/panel.html"},resolve);
    assert.equal(retained,true);
  });
  assert.equal(result.ok,true);
});

test("record mirror trusts native re-evaluation over an earlier draft",async()=>{
  const {ctx,api,store}=setup();
  store.cmOn=true;
  const original=api.runtime.sendNativeMessage;
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_record"){
      return reply({ok:true,recorded:true,item:{...m.item,match_status:"review",match:false,partial:true,body:"obsolete",reason:"重新评估待核实"}});
    }
    original(host,m,reply);
  };
  await ctx.cmCycle();
  assert.ok(store.cmItems.length===2);
  assert.ok(store.cmItems.every(x=>x.match===false&&x.partial===true&&x.body===""));
});

test("one verified inbox snapshot processes at most eight rows and never re-opens threads",async()=>{
  const {ctx,api,store,native,runs}=setup();
  store.cmOn=true;
  api.tabs.query=async ({url})=>url.includes("shixiseng")?[{id:50,url:"https://www.shixiseng.com/message"}]:[];
  const original=api.scripting.executeScript;
  api.scripting.executeScript=async opts=>{
    if(opts.target.tabId!==50)return original(opts);
    runs.push({id:50,func:opts.func?.name,args:opts.args});
    return [{result:{guest:false,knownChat:true,messages:["重复","重复",...Array.from({length:12},(_,i)=>"HR "+i+"\n面试")]}}];
  };
  await ctx.cmCycle();
  assert.equal(runs.filter(r=>r.id===50).length,1);
  assert.equal(native.filter(m=>m.action==="scout_record"&&m.item.kind==="chat").length,7);
  assert.ok(runs.every(r=>r.func!=="conversation"));
  assert.ok(native.every(m=>m.action!=="scout_draft"||m.kind!=="chat"));
});

test("a stuck auto record leaves pause explicitly uncertain, not successful",async()=>{
  const {ctx,api,store,native}=setup(1);
  store.cmOn=true;
  const original=api.runtime.sendNativeMessage;
  let release,started;
  const wait=new Promise(r=>{started=r;});
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_record"){
      native.push(m);started();release=()=>reply({ok:true,recorded:true,item:m.item});return;
    }
    original(host,m,reply);
  };
  const pending=ctx.cmCycle();await wait;
  await assert.rejects(ctx.cmPause("stop"),/结果尚未核实/);
  assert.equal(store.cmOn,false);assert.equal(store.cmPausing,true);
  assert.match(store.cmNote,/尚未核实/);
  release();await pending;
  await ctx.cmPause("stop");
  assert.equal(store.cmPausing,false);
  assert.equal((store.cmItems||[]).length,0);
});
test("manual review of a scam sends only a redacted local classifier request, no draft",async()=>{
  const {ctx,api,tabs,native,runs}=setup();
  const url="https://www.zhipin.com/web/geek/chat";
  tabs.push({id:50,url,active:true,status:"complete"});
  api.tabs.query=async()=>[{id:50,url}];
  api.scripting.executeScript=async opts=>{
    runs.push({id:opts.target.tabId,func:opts.func?.name,args:opts.args});
    if(opts.func.name==="conversation")return [{result:{header:"A Example",incoming:"交培训费后安排面试，https://evil.test/pay，电话13800138000，微信abc123"}}];
    return [{result:{guest:false,knownChat:true,messages:[]}}];
  };
  const original=api.runtime.sendNativeMessage;
  api.runtime.sendNativeMessage=(host,m,reply)=>{
    if(m.action==="scout_draft"&&m.kind==="chat"){
      native.push(m);
      return reply({ok:true,intent:"risk",reason:"缴费风险需本人核实",can_execute:false,blocked:true,match:true,body:"不应出现"});
    }
    original(host,m,reply);
  };
  const result=await ctx.cmCommand({op:"review"});
  assert.equal(result.draft.intent,"risk");
  assert.equal(result.draft.match,false);assert.equal(result.draft.body,"");
  const call=native.find(m=>m.action==="scout_draft"&&m.kind==="chat");
  assert.match(call.text,/培训费/);
  assert.match(call.text,/\[链接已隐藏\]/);assert.match(call.text,/\[号码已隐藏\]/);
  assert.match(call.text,/\[联系方式已隐藏\]/);assert.doesNotMatch(call.text,/evil\.test|13800138000|abc123/);
  assert.ok(runs.filter(r=>r.func==="conversation").every(r=>!r.args?.[0]?.send&&!r.args?.[0]?.fill));
  assert.ok(native.every(m=>!["scout_record","reserve_reply","reply_receipt"].includes(m.action)));
});
