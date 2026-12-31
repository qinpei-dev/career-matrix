const test=require("node:test"), assert=require("node:assert/strict"),vm=require("node:vm"),fs=require("node:fs");
const js=fs.readFileSync(__dirname+"/resume_online.js","utf8");
const elt=(label,value,visible=true)=>({value,innerText:value,labels:[],getClientRects:()=>visible?[{}]:[],getAttribute:n=>n==="aria-label"?label:null});
function run(host,path,controls=[],headings=[],text="",terms=[]){
  return JSON.parse(JSON.stringify(vm.runInNewContext(js,{
    location:{hostname:host,pathname:path,protocol:"https:"},document:{body:{innerText:text},querySelectorAll:s=>s.startsWith("input")?controls:s==="dt"?terms:headings},
    getComputedStyle:()=>({visibility:"visible"})
  })));
}
test("explicitly labelled fields only, missing not empty",()=>{
 const r=run("www.zhipin.com","/web/geek/resume",[elt("个人优势","SQL"),elt("技能","忽略",false),elt("自我评价","hello a@example.net")],[elt("","教育经历")]);
 assert.equal(r.state,"partial");assert.equal(r.fields.advantage,"SQL");assert.equal(r.fields.self_evaluation,"hello [联系方式已隐藏]");assert.ok(r.unavailable.includes("projects"));assert.deepEqual(r.sections.education,{present:true,structured:false});assert.equal(r.write_capable,false);
});
test("ambiguity, verification, wrong routes fail closed",()=>{
 const r=run("resume.shixiseng.com","/",[elt("技能","a"),elt("技能","b")]);
 assert.equal(r.state,"unsupported_layout");assert.ok(!("skills" in r.fields));
 assert.equal(run("www.zhipin.com","/web/geek/resume",[],[],"验证后继续").state,"verification");
 assert.equal(run("www.zhipin.com","/job_detail/x.html",[elt("技能","a")]).state,"unavailable");
 assert.equal(run("example.org","/").state,"unavailable");
});


test("semantic display fields require unique DT/DD pair and remain unverified identity",()=>{
 const term=(label,value)=>({...elt("",label),tagName:"DT",nextElementSibling:{...elt("",value),tagName:"DD"}});
 const r=run("www.zhipin.com","/web/geek/resume",[],[],"",[term("学校","示例大学"),term("姓名","示例用户"),term("专业","数据科学")]);
 assert.equal(r.fields.school,"示例大学");assert.equal(r.fields.name,"示例用户");assert.equal(r.fields.major,"数据科学");assert.equal(r.account_verified,false);assert.equal(r.write_capable,false);
 const dup=run("resume.shixiseng.com","/",[],[],"",[term("学校","A"),term("学校","B")]);assert.ok(!("school" in dup.fields));
 const nonSemantic={...term("学校","A"),nextElementSibling:{...elt("","A"),tagName:"DIV"}};
 assert.ok(!("school" in run("resume.shixiseng.com","/",[],[],"",[nonSemantic]).fields));
});

test("normalized contact redaction and body text not mistaken as confirmed challenge",()=>{
 const r=run("www.zhipin.com","/web/geek/resume",[elt("个人优势","电话１３８００１３８０００；aaa＠example.com；微信号 abc123")],[],"我做了安全验证模块");
 assert.equal(r.state,"partial");assert.ok(!r.fields.advantage.includes("13800138000"));assert.ok(!r.fields.advantage.includes("aaa@"));assert.ok(!r.fields.advantage.includes("abc123"));
 assert.equal(run("resume.shixiseng.com","/unrelated/profile",[elt("技能","a")]).state,"unavailable");
});

test("observed BOSS scoped H3+UL display reads one advantage, counts projects without inferring rows",()=>{
 const wrap=(title,items)=>{const scope={contains:()=>true};
  const h={...elt("",title),tagName:"H3",closest:()=>scope};
  const li=items.map(value=>({...elt("",value),tagName:"LI",querySelectorAll:()=>[]}));
  const ul={...elt("",""),tagName:"UL",children:li};
  h.parentElement={children:[h,ul]};return h;
 };
 const heads=[wrap("个人优势",["我会 Python"]),wrap("项目经历",["项目A","项目B"]),wrap("教育经历",[])];
 const r=run("www.zhipin.com","/web/geek/resume",[],heads,"");
 assert.equal(r.fields.advantage,"我会 Python");
 assert.equal(r.field_sources.advantage,"boss_scoped_display");
 assert.equal(r.sections.projects.display_rows,2);
 assert.equal(r.sections.projects.structured,false);
 assert.ok(!("projects" in r.fields));
 assert.equal(r.sections.education.state,"empty_display");
 const dup=run("www.zhipin.com","/web/geek/resume",[],[...heads,wrap("个人优势",["other"])]);assert.ok(!("advantage" in dup.fields));
 const clash=run("www.zhipin.com","/web/geek/resume",[elt("个人优势","different")],heads);assert.ok(!("advantage" in clash.fields));
});
