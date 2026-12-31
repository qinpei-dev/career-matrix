/* OFFLINE TEST-ONLY adapter. No browser, no live routing, no platform selectors.
   Virtual controls explicitly represent observed form labels, native types and
   values. This models transaction safety and readback, not website coverage. */
const {createHash}=require("node:crypto");
const labels={advantage:["个人优势","richtext"],self_evaluation:["自我评价","textarea"],intention:["求职意向","select"],skills:["技能","text"]};
const rows={projects:{section:"项目经历",identity:"name",fields:{name:["项目名称","text"],role:["项目角色","text"],start:["开始日期","month"],end:["结束日期","month"],description:["项目描述","richtext"]}},education:{section:"教育经历",identity:"school",fields:{school:["学校名称","text"],degree:["学历","select"],major:["专业","text"],start:["开始日期","month"],end:["结束日期","month"]}}};
const clone=v=>JSON.parse(JSON.stringify(v));
const ordered=v=>Array.isArray(v)?v.map(ordered):v&&typeof v==="object"?Object.fromEntries(Object.keys(v).sort().map(k=>[k,ordered(v[k])])):v;
const hash=v=>createHash("sha256").update(JSON.stringify(ordered(v))).digest("hex");
const name=s=>s.normalize("NFKC").trim().replace(/\s+/g," ").toLowerCase();
function assertPage(page){
 if(!page||page.testOnly!==true||!["boss","sxs"].includes(page.site)||typeof page.account!=="string"||!page.account)throw Error("fixture only");
 if(page.blocked)throw Error("verification required");
}
function field(list,label,type){
 const a=list.filter(c=>c.label===label&&c.visible!==false);
 if(a.length!==1||a[0].type!==type)throw Error("ambiguous or unsupported control: "+label);
 return a[0];
}
function check(c,v){
 if(typeof v!=="string"||!v.trim()||v.length>(Number.isInteger(c.maxLength)&&c.maxLength>=0?c.maxLength:1500))throw Error("invalid value: "+c.label);
 if(c.type==="select"&&!c.options?.includes(v))throw Error("unavailable option: "+c.label);
 if(c.type==="month"&&!/^\d{4}-(0[1-9]|1[0-2])$/.test(v)&&!(c.allowPresent&&v==="至今"))throw Error("invalid month: "+c.label);
 if(c.readonly||c.disabled)throw Error("readonly or disabled: "+c.label);
}
const snapshot=page=>(assertPage(page),clone({site:page.site,account:page.account,controls:page.controls,sections:page.sections}));
function section(page,cfg){
 const a=page.sections.filter(s=>s.label===cfg.section);
 if(a.length!==1||!Array.isArray(a[0].rows)||!Array.isArray(a[0].template))throw Error("unknown section: "+cfg.section);
 return a[0];
}
function makePlan(page,desired){
 const before=snapshot(page), draft=clone(page),changes=[];
 const update=(list,descriptor,v,path)=>{
    const c=field(list,...descriptor);check(c,v);
    if(c.value===v)return;
    changes.push({path,before:c.value,after:v});c.value=v;
 };
 for(const[k,want] of Object.entries(desired)){
   if(labels[k]){update(draft.controls,labels[k],want,k);continue;}
   const cfg=rows[k];if(!cfg||!Array.isArray(want)||!want.length)throw Error("unsupported field "+k);
   const sec=section(draft,cfg), index=new Map(), requested=new Set();
   for(const r of sec.rows){
     const key=name(field(r,...cfg.fields[cfg.identity]).value);
     if(!key||index.has(key))throw Error("duplicate existing rows");
     index.set(key,r);
   }
   for(const r of want){
     if(!r||typeof r[cfg.identity]!=="string")throw Error("identity required");
     const key=name(r[cfg.identity]);
     if(!key||requested.has(key))throw Error("duplicate desired row");
     requested.add(key);
     let current=index.get(key),adding=!current;
     if(adding){current=clone(sec.template).map(c=>({...c,value:""}));sec.rows.push(current);}
     for(const [f,v] of Object.entries(r)){
       const desc=cfg.fields[f];if(!desc)throw Error("unsupported row field");
       update(current,desc,v,k+"/"+key+"/"+f);
     }
     // Newly created rows must have all mandatory controls populated.
     if(adding)for(const [f,desc] of Object.entries(cfg.fields)){
       const c=field(current,...desc);if(c.required&&(!Object.hasOwn(r,f)||!c.value?.trim()))throw Error("incomplete new row "+f);
     }
     const start=field(current,...cfg.fields.start).value,end=field(current,...cfg.fields.end).value;
     if(start&&end&&end!=="至今"&&start>end)throw Error("date range inverted");
   }
 }
 const after=snapshot(draft);
 return {testOnly:true,changes,before,after,confirmation:hash({before,after,desired}),desired:clone(desired)};
}
function applyFixture(page,plan,confirmation,save=(p)=>p){
 const fresh=makePlan(page,plan.desired);
 if(!plan.testOnly||confirmation!==fresh.confirmation||plan.confirmation!==fresh.confirmation)throw Error("stale or wrong confirmation");
 // Virtual write: actual fixture only. Save function models durable readback,
 // and failures restore the in-memory fixture to its original state.
 const before=snapshot(page);
 try {
  page.controls=clone(fresh.after.controls);page.sections=clone(fresh.after.sections);
  const reread=save(page);
  if(hash(snapshot(reread))!==hash(fresh.after))throw Error("save/readback mismatch");
  return {verified:true,changes:fresh.changes,online_updated:false};
 }catch(e){page.controls=before.controls;page.sections=before.sections;throw e;}
}
module.exports={makePlan,applyFixture,snapshot};
