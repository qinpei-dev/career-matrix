const test=require("node:test"),assert=require("node:assert/strict");
const {makePlan,applyFixture,snapshot}=require("./resume_online.fixture.cjs");
const c=(label,type,value="",extra={})=>({label,type,value,...extra});
const proj=(name="")=>[c("项目名称","text",name,{required:true}),c("项目角色","text"),c("开始日期","month"),c("结束日期","month","",{allowPresent:true}),c("项目描述","richtext")];
const edu=(school="")=>[c("学校名称","text",school,{required:true}),c("学历","select","本科",{options:["本科","硕士"]}),c("专业","text"),c("开始日期","month"),c("结束日期","month")];
const page=(site="boss")=>({testOnly:true,site,account:"fixture-A",controls:[c("个人优势","richtext","old"),c("自我评价","textarea","same"),c("求职意向","select","后端",{options:["AI","后端"]}),c("技能","text","SQL")],sections:[{label:"项目经历",rows:[proj("A")],template:proj()},{label:"教育经历",rows:[edu("U")],template:edu()}]});
for(const site of ["boss","sxs"]) test(site+" adds and edits, verifies readback, preserves unchanged",()=>{
 const p=page(site),before=snapshot(p);
 const d={advantage:"new",self_evaluation:"same",intention:"AI",projects:[{name:"A",description:"edited"},{name:"B",start:"2024-01",end:"至今"}],education:[{school:"U",major:"数据科学"}]};
 const plan=makePlan(p,d);assert.deepEqual(snapshot(p),before);assert.ok(!plan.changes.some(c=>c.path==="self_evaluation"));assert.equal(plan.changes[0].before,"old");
 const r=applyFixture(p,plan,plan.confirmation);assert.equal(r.verified,true);assert.equal(r.online_updated,false);assert.equal(p.sections[0].rows.length,2);
 const second=makePlan(p,d);assert.equal(second.changes.length,0);applyFixture(p,second,second.confirmation);assert.equal(p.sections[0].rows.length,2);
});
test("stale snapshot and wrong account/confirmation rejected before writes",()=>{
 const p=page(),plan=makePlan(p,{advantage:"changed"});
 p.account="different";assert.throws(()=>applyFixture(p,plan,plan.confirmation),/stale/);assert.equal(p.controls[0].value,"old");
 p.account="fixture-A";assert.throws(()=>applyFixture(p,plan,"wrong"),/stale/);assert.equal(p.controls[0].value,"old");
 p.controls[0].value="changed elsewhere";assert.throws(()=>applyFixture(p,plan,plan.confirmation),/stale/);
});
test("ambiguous/unsupported, invalid dates, dropdown and duplicate rows fail closed",()=>{
 const p=page();p.controls.push({...p.controls[0]});
 assert.throws(()=>makePlan(p,{advantage:"new"}),/ambiguous/);
 assert.throws(()=>makePlan(page(),{intention:"unknown"}),/option/);
 assert.throws(()=>makePlan(page(),{projects:[{name:"B",start:"2024-13"}]}),/month/);
 assert.throws(()=>makePlan(page(),{projects:[{name:"B"},{name:" b "}]}),/duplicate/);
 const dup=page();dup.sections[0].rows.push(proj("A"));assert.throws(()=>makePlan(dup,{projects:[{name:"A"}]}),/duplicate/);
});
test("failed readback rolls back virtual fixture, nonfixture refused",()=>{
 const p=page(),plan=makePlan(p,{advantage:"new"}),before=snapshot(p);
 assert.throws(()=>applyFixture(p,plan,plan.confirmation,()=>page()),/readback mismatch/);assert.deepEqual(snapshot(p),before);
 assert.throws(()=>makePlan({...p,testOnly:false},{advantage:"new"}),/fixture only/);
});

test("disabled and zero-length control refuse; newly added rows do not copy unknown default facts",()=>{
 const p=page();p.controls[0].disabled=true;assert.throws(()=>makePlan(p,{advantage:"changed"}),/disabled/);
 const z=page();z.controls[0].maxLength=0;assert.throws(()=>makePlan(z,{advantage:"changed"}),/invalid value/);
 const a=page(),plan=makePlan(a,{education:[{school:"New"}]});applyFixture(a,plan,plan.confirmation);
 const newRow=a.sections[1].rows.at(-1);
 assert.equal(newRow.find(x=>x.label==="学历").value,"");
 const b=page();b.sections[1].template.find(x=>x.label==="学历").required=true;
 assert.throws(()=>makePlan(b,{education:[{school:"New"}]}),/incomplete new row/);
});
