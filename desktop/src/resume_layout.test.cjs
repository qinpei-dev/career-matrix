const test=require("node:test"),assert=require("node:assert/strict"),vm=require("node:vm"),fs=require("node:fs");
const js=fs.readFileSync(__dirname+"/resume_layout.js","utf8");
const e=(tag,text,classes=[],visible=true)=>({tagName:tag,innerText:text,classList:classes,children:[],getClientRects:()=>visible?[{}]:[],getAttribute:()=>null});
function run(host,path,elements=[],text=""){
 return JSON.parse(JSON.stringify(vm.runInNewContext(js,{
  URL,location:{hostname:host,pathname:path,protocol:"https:",origin:"https://"+host},
  document:{body:{innerText:text},querySelectorAll:()=>elements,getElementsByClassName:m=>elements.filter(e=>e.classList.includes(m))},
  getComputedStyle:()=>({visibility:"visible",opacity:"1"})
 })));
}
test("layout diagnostic emits only whitelisted labels/classes/counts; no private values",()=>{
 const parent=e("DIV","个人优势 SyntheticSecret123",["resume-item","account-secret-123"]);
 const title=e("H2","个人优势",["section-title"]);title.parentElement=parent;parent.children=[title];
 const value=e("SPAN","SyntheticSecret123",["info-content","secret-123"]);parent.children.push(value);value.parentElement=parent;
 const out=run("www.zhipin.com","/web/geek/resume",[title,value,parent]);
 const serialized=JSON.stringify(out);
 assert.ok(out.labels["个人优势"]);assert.equal(out.labels["个人优势"].count,1);
 assert.ok(out.markers["resume-item"]);assert.ok(!serialized.includes("SyntheticSecret"));assert.ok(!serialized.includes("secret-123"));assert.equal(out.site,"boss");
});
test("verification and wrong host stop structure",()=>{
 assert.equal(run("www.zhipin.com","/web/geek/resume",[],"安全验证").state,"verification");
 assert.equal(run("other.example","/").state,"unsupported");
});
