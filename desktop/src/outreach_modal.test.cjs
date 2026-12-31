const test=require("node:test"),assert=require("node:assert/strict"),fs=require("node:fs"),vm=require("node:vm");
const source=fs.readFileSync(__dirname+"/outreach_modal.js","utf8");
function element(tag="div",klass="",text="",attrs={}){
 const e={tagName:tag.toUpperCase(),innerText:text,children:[],attrs,klass,
  getClientRects:()=>attrs.hidden?[]:[{}],getAttribute:k=>attrs[k]??null,
  matches(s){return s.split(",").some(x=>{x=x.trim();if(x.includes(" "))return false;if(x.startsWith("."))return this.klass.split(" ").includes(x.slice(1));if(x.startsWith("[")){const m=/^\[([^=\]]+)(?:="?([^"\]]+)"?)?\]$/.exec(x);return !!m&&Object.hasOwn(attrs,m[1])&&(!m[2]||attrs[m[1]]===m[2]);}return x===tag;});},
  contains(n){return this===n||this.children.some(c=>c.contains(n));},
  closest(s){let n=this;while(n){if(n.matches(s))return n;n=n.parentElement;}return null;},
  querySelectorAll(s){const list=[];function walk(n){for(const c of n.children){if(c.matches(s))list.push(c);walk(c);}}walk(this);return list;},
  add(...cs){for(const c of cs){c.parentElement=this;this.children.push(c);}return this;}
 };
 return e;
}
const expected={recipient:"测评员",company:"示例安全",job:"AI实习",account:"测试账号",job_id:"job-123",body:"您好，测试。"};
function fixture(){
 const root=element("body"),outer=element("div","dialog-wrap"),inner=element("div","dialog-container");
 const title=element("div","dialog-title","测评员·示例安全"),position=element("span","position-name","AI实习");
 const editor=element("textarea");editor.value=expected.body;
 const send=element("div","","发送");
 const own=element("div","message-item item-myself").add(element("span","message-text",expected.body));
 const incoming=element("div","message-item item-friend").add(element("span","message-text","private incoming"));
 inner.add(title,position,editor,send,own,incoming);outer.add(inner);root.add(outer,element("div","job-banner","AI实习"));
 return {root,outer,inner,title,editor,send,own};
}
function run(f,opts=expected,config={}){
 const d={body:f.root,title:"「AI实习招聘」_示例安全招聘-BOSS直聘",querySelectorAll:s=>s.startsWith(".user-nav")?[element("span","","测试账号")]:f.root.querySelectorAll(s)};
 return JSON.parse(JSON.stringify(vm.runInNewContext(source+"\ncmOutreachModal(expected)",{
  expected:opts,document:d,location:{origin:"https://www.zhipin.com",pathname:config.path||"/job_detail/job-123.html"},
  cmRead:()=>config.read||({authState:"authenticated"}),getComputedStyle:()=>({visibility:"visible",opacity:"1",pointerEvents:"auto"})
 })));
}
test("nested modal same editor, exact scoped identity and raw text send observation; no receipt or private data",()=>{
 const r=run(fixture());
 assert.equal(r.controls.modal_scopes,2);assert.equal(r.controls.editor_count,1);
 assert.equal(r.controls.send_text_count,1);assert.equal(r.controls.semantic_send_count,0);
 assert.equal(r.evidence.labels_match,true);assert.equal(r.evidence.editor_exact,true);
 assert.equal(r.messages.expected_own_exact,1);assert.equal(r.messages.incoming_rows,1);
 assert.equal(r.history_complete,false);assert.equal(r.receipt_verified,false);assert.equal(r.write_capable,false);
 const s=JSON.stringify(r);for(const privateValue of Object.values(expected))assert.ok(!s.includes(privateValue));
 assert.ok(!s.includes("private incoming"));
});
test("partial name, independent modal, duplicate editor and disabled semantic button are not verified",()=>{
 let f=fixture();f.title.innerText="测评员2·示例安全";assert.equal(run(f).evidence.recipient_label,false);
 f=fixture();f.root.add(element("div","dialog-wrap").add(element("textarea")));assert.equal(run(f).state,"modal_or_conversation_unverified");
 f=fixture();f.inner.add(element("textarea"));assert.equal(run(f).controls.editor_count,2);
 f=fixture();const button=element("button","","发送",{disabled:""});f.inner.add(button);button.disabled=true;
 assert.equal(run(f).controls.semantic_send_count,1);assert.equal(run(f).controls.enabled_semantic_send_count,0);
});
test("platform blocked, mismatched route, sender ambiguity, exact body only",()=>{
 let f=fixture();f.root.innerText="安全验证";assert.equal(run(f).state,"platform_blocked");
 assert.equal(run(fixture(),expected,{read:{guest:true}}).state,"login_required");
 assert.equal(run(fixture(),expected,{path:"/unrelated"}).state,"unsupported");
 f=fixture();f.own.klass+=" item-friend";assert.equal(run(f).messages.expected_own_exact,0);
 f=fixture();f.own.children[0].innerText+=" ";assert.equal(run(f).messages.expected_own_exact,0);
});
