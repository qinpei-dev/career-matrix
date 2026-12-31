/* Personal resume fields are only shown inside the local settings dialog. */
const resumeFieldLabels={name:'显示名',education:'学校与年级',target:'意向岗位',city:'工作城市',keywords:'搜索关键词',facts:'经历与实习要求'};
const resumeFieldLimits={name:32,education:80,target:60,city:20,keywords:300,facts:1500};
const evidenceKinds={explicit_label:'明确字段',possible_name_heading:'姓名标题线索',header_context:'页首信息',education_degree:'教育经历',explicit_skill_section:'技能栏目',project_technology_evidence:'项目技术证据',project_section:'项目经历'};
let resumeCandidate=null,resumeBusy=false,resumeGeneration=0,resumeRequest=null,resumeOnlinePoll=0,resumeOnlineTimer=null,resumeOnlineActive=false,resumePollBusy=false;
function resumeControl(op,payload){return invoke('cm_resume',{op,payload})}
function resumeStatus(text){$('resumeImportStatus').textContent=text}
function resumeOnlineText(text){$('resumeOnlineStatus').textContent=text}
function selectedResumeKeys(){return [...$('resumeCandidateFields').querySelectorAll('input[type=checkbox]:checked:not(:disabled)')].map(x=>x.value).filter(k=>Object.hasOwn(resumeFieldLabels,k))}
function resumeButtons(){
 for(const id of ['resumeVersion','resumePath','resumeExtract','resumeReset'])$(id).disabled=resumeBusy;
 if($('profileSave'))$('profileSave').disabled=resumeBusy;
 for(const x of $('resumeCandidateFields').querySelectorAll('input'))x.disabled=resumeBusy||x.dataset.same==='true'||x.dataset.valid==='false';
 $('resumeApply').disabled=resumeBusy||!resumeCandidate||selectedResumeKeys().length===0;
 $('resumeApply').textContent=resumeBusy?'处理中…':('确认保存 '+selectedResumeKeys().length+' 项资料到本机');
}
function clearResumePreview(){
 resumeGeneration++;resumeCandidate=null;$('resumeImportPreview').hidden=true;$('resumeReset').hidden=true;
 $('resumeCandidateFields').replaceChildren();$('resumeUnknown').textContent='';$('resumeImportSummary').textContent='';resumeStatus('');resumeButtons();
}
function safeResumeCandidate(raw){
 if(!raw||typeof raw.candidate_id!=='string'||!raw.candidate_id.trim()||raw.candidate_id.length>128||!raw.fields||typeof raw.fields!=='object'||Array.isArray(raw.fields))return null;
 const fields={};
 for(const [k,max] of Object.entries(resumeFieldLimits)){
  const field=raw.fields[k];
  if(!field||field.status!=='candidate'||typeof field.value!=='string'||!field.value.trim()||Array.from(field.value).length>max||field.value.includes('@'))continue;
  if(!['high','medium'].includes(field.confidence))continue;
  const evidence=field.evidence||{};
  const page=evidence.page,line=evidence.line;
  if(!Number.isSafeInteger(page)||page<1||page>20||!Number.isSafeInteger(line)||line<1||line>64000||!Object.hasOwn(evidenceKinds,evidence.kind))continue;
  const kind=evidenceKinds[evidence.kind];
  fields[k]={value:field.value,confidence:field.confidence,source:[kind,'第 '+page+' 页','第 '+line+' 行'].join(' · ')};
 }
 return {id:raw.candidate_id,fields,unknown:Object.keys(resumeFieldLabels).filter(k=>!Object.hasOwn(fields,k)),projects:countTask(raw.project_count),skills:countTask(raw.skills_count),contacts:raw.contacts_present?.email===true||raw.contacts_present?.phone===true};
}
function renderResumePreview(candidate){
 $('resumeImportPreview').hidden=false;$('resumeReset').hidden=false;
 const result=$('resumeCandidateFields');result.replaceChildren();
 const summary=['提取候选字段 '+Object.keys(candidate.fields).length+' 项'];
 if(candidate.projects)summary.push('检测到 '+candidate.projects+' 项项目经历');
 if(candidate.skills)summary.push('检测到 '+candidate.skills+' 项技能');
 if(candidate.contacts)summary.push('检测到联系方式，未显示或自动导入');
 $('resumeImportSummary').textContent=summary.join(' · ');
 for(const [k,field] of Object.entries(candidate.fields)){
  const formField=$('prefs').elements.namedItem(k);
  const old=String(formField?.value||'').trim(),same=old===field.value.trim();
  const row=el('div','','resumeCandidateRow');
  const head=el('label','','resumeCandidateLabel');
  const check=document.createElement('input');check.type='checkbox';check.value=k;check.dataset.same=String(same);
  const valid=k!=='city'||[...formField.options].some(o=>o.value===field.value);
  check.dataset.valid=String(valid);check.checked=valid&&!old&&!same&&field.confidence==='high';
  check.onchange=resumeButtons;
  head.append(check,el('strong',resumeFieldLabels[k]),el('span',same?'已一致':!valid?'城市需手动选择':old?'与当前不同':field.confidence==='high'?'高置信':'待人工核实','resumeConfidence'));
  row.append(head,el('p',field.value,'resumeCandidateValue'),el('small',field.source,'resumeEvidence'));
  if(old&&!same)row.append(el('small','当前值：'+old,'resumePrior'));
  result.append(row);
 }
 $('resumeUnknown').textContent=candidate.unknown.length?'未可靠提取：'+candidate.unknown.map(k=>resumeFieldLabels[k]).join('、')+'。原资料保留。':'所有本地资料字段均有候选值，仍请核对。';
 resumeButtons();
}
async function loadResumeVersions(){
 const generation=resumeGeneration;
 try{
  const v=await resumeControl('versions',{});
  if(generation!==resumeGeneration||!$('setup').open)return;
  const select=$('resumeVersion');
  select.replaceChildren(el('option','手动填写本地路径'));select.options[0].value='';
  for(const row of (Array.isArray(v?.versions)?v.versions:[]).slice(0,50)){
   const id=row?.id??row?.version_id;
   if(typeof id!=='string'||!id||id.length>128||typeof row.label!=='string'||row.label.length>160)continue;
   const o=el('option',row.label);o.value=id;select.append(o);
  }
 }catch{/* local path remains available */}
}
$('resumeImportToggle').onclick=()=>{
 const body=$('resumeImportBody');body.hidden=!body.hidden;
 $('resumeImportToggle').textContent=body.hidden?'导入简历':'收起';
 if(!body.hidden)loadResumeVersions();
};
$('resumeVersion').onchange=()=>{clearResumePreview();$('resumePathLabel').hidden=!!$('resumeVersion').value;};
$('resumePath').oninput=()=>{if(resumeCandidate)clearResumePreview();};
$('resumePath').addEventListener('keydown',e=>{if(e.key==='Enter'){e.preventDefault();$('resumeExtract').click()}});
$('resumeReset').onclick=clearResumePreview;
$('resumeExtract').onclick=async()=>{
 if(resumeBusy)return;
 const version_id=$('resumeVersion').value,path=$('resumePath').value.trim().replace(/^"|"$/g,'');
 if(!version_id&&!path)return resumeStatus('请选择已登记简历，或输入本机文件绝对路径。');
 if(!version_id&&!/^[A-Za-z]:[\\/]/.test(path))return resumeStatus('仅接受本机磁盘的绝对路径。');
 clearResumePreview();const generation=resumeGeneration;resumeBusy=true;resumeStatus('正在本机提取资料…');resumeButtons();
 try{
  const raw=await resumeControl('import',version_id?{version_id}:{path});
  if(generation!==resumeGeneration||!$('setup').open)return;
  const candidate=safeResumeCandidate(raw);
  if(!candidate)throw new Error('invalid candidate');
  resumeCandidate=candidate;renderResumePreview(candidate);
  resumeStatus(Object.keys(candidate.fields).length?'请核对候选资料后勾选要保存的字段。':'未可靠提取个人资料；请手动填写。');
 }catch{
  if(generation===resumeGeneration)resumeStatus('未取得可确认的本地提取结果。请检查文件格式或尝试已登记版本，不要自动覆盖原资料。');
 }finally{resumeBusy=false;resumeButtons();}
};
$('resumeApply').onclick=async()=>{
 if(resumeBusy||!resumeCandidate)return;
 const keys=selectedResumeKeys().filter(k=>Object.hasOwn(resumeCandidate.fields,k));
 if(!keys.length)return;
 const generation=resumeGeneration,candidate=resumeCandidate;
 resumeBusy=true;resumeStatus('正在保存已勾选的本地资料…');resumeButtons();
 try{
  const r=await resumeControl('apply_local',{candidate_id:candidate.id,keys,confirm:true});
  const applied=Array.isArray(r?.applied_keys)?r.applied_keys:null;
  if(r?.saved!==true||r.local_only!==true||r.online_updated!==false||!applied||applied.length!==keys.length||new Set(applied).size!==keys.length||applied.some(k=>!keys.includes(k)))throw new Error('not confirmed');
  if(generation!==resumeGeneration||!$('setup').open){await refresh();return;}
  for(const k of applied){
   const field=$('prefs').elements.namedItem(k);
   if(field)field.value=candidate.fields[k].value;
   // Preserve the editor baseline for every unrelated field. The subsequent
   // manual form save must still reject concurrent changes to other fields.
   if(typeof profileOriginal!=='undefined'&&profileOriginal&&typeof profileOriginal==='object')profileOriginal[k]=candidate.fields[k].value;
  }
  await refresh();clearResumePreview();
  resumeStatus('已确认保存 '+applied.length+' 项本地资料；在线简历未修改。其余手填资料仍可继续编辑。');
 }catch{
  if(generation===resumeGeneration){clearResumePreview();resumeStatus('未确认保存成功，预览已失效。请重新读取资料再核对，避免重复覆盖。');}
  await refresh();
 }finally{resumeBusy=false;resumeButtons();}
};
const onlineResumeFieldLabels={...resumeFieldLabels,education:'教育经历',advantage:'个人优势',self_evaluation:'自我评价',intention:'求职意向',skills:'技能',projects:'项目经历',work_experience:'工作或实习经历'};
function clearOnlineResult(){
 resumeRequest=null;resumeOnlinePoll=0;resumeOnlineActive=false;clearTimeout(resumeOnlineTimer);resumeOnlineTimer=null;
 $('resumeResultRefresh').hidden=true;$('resumeOnlineFields').replaceChildren();$('resumeOnlineApply').disabled=true;
}
function setOnlineButtons(busy){
 for(const id of ['resumeSite','resumeOpenSite','resumeInspectSite','resumeLayoutSite'])$(id).disabled=busy||resumeOnlineActive;
 $('resumeResultRefresh').disabled=busy;
}
function resumeResultStatus(raw){
 const result=raw?.result&&typeof raw.result==='object'?raw.result:raw;
 if(!result||typeof result!=='object')return;
 const state=result.inspection_state??result.state;
 const stateLabels={...siteStates,partial:'仅部分字段可靠',supported:'已识别部分字段',inspected:'已完成只读检查',unavailable:'页面不可用',unsupported:'页面结构尚未适配',needs_login:'需要本人登录',verified:'字段结构已核实',layout_observed:'已识别页面结构',unsupported_route:'当前页面不是可识别的简历页',unsupported_layout:'当前简历结构尚未适配',queued:'排队中',running:'执行中',failed:'操作未确认成功',cancelled:'已取消',paused:'已暂停'};
 const label=Object.hasOwn(stateLabels,state)?stateLabels[state]:raw?.state==='complete'?'只读任务结束，需核对具体结果':'没有可信的最终结果';
 resumeOnlineText(label+'。未修改在线资料。');
 const box=$('resumeOnlineFields');box.replaceChildren();
 const available=(Array.isArray(result.fields_available)?result.fields_available:[]).filter(k=>Object.hasOwn(onlineResumeFieldLabels,k));
 const unavailable=(Array.isArray(result.unavailable)?result.unavailable:[]).filter(k=>Object.hasOwn(onlineResumeFieldLabels,k));
 for(const k of available)box.append(el('p',onlineResumeFieldLabels[k]+'：有可读字段（仅显示状态）','resumeOnlineField'));
 for(const k of unavailable)if(!available.includes(k))box.append(el('p',onlineResumeFieldLabels[k]+'：未核实','resumeOnlineField'));
 const layoutLabels=['姓名','在线简历','我的简历','简历管理','个人信息','基本信息','个人优势','自我评价','自我介绍','求职意向','期望职位','期望行业','期望薪资','期望城市','工作城市','教育经历','教育背景','学校名称','学校','学历','专业','项目经历','项目名称','项目描述','工作经历','实习经历','技能','专业技能','编辑','添加','新增','保存','取消'];
 if(result.labels&&typeof result.labels==='object'&&!Array.isArray(result.labels)){
  const seen=layoutLabels.filter(k=>countTask(result.labels[k]?.count)>0);
  const routeLabels={resume:'简历页',job_list:'岗位列表',job_detail:'岗位详情',home:'平台首页',other_platform_page:'其他平台页面',unsupported_route:'未识别页面'};
  if(Object.hasOwn(routeLabels,result.route))box.append(el('p','当前页面：'+routeLabels[result.route],'resumeOnlineField'));
  box.append(el('p','已识别 '+seen.length+' 类结构标签'+(seen.length?'：'+seen.map(k=>k+' '+countTask(result.labels[k].count)).join('、'):''),'resumeOnlineField'));
 }
 const fields=result.fields;
 if(fields&&typeof fields==='object'&&!Array.isArray(fields)){
  for(const [key,value] of Object.entries(fields)){
   if(!Object.hasOwn(onlineResumeFieldLabels,key)||!value||typeof value!=='object')continue;
   const labelMap={known:'已识别',missing:'未发现',unknown:'未核实',redacted:'已脱敏',ready:'可读取',present:'已存在',unsupported:'未适配'};
   const v=value.state??value.status;
   box.append(el('p',onlineResumeFieldLabels[key]+'：'+(Object.hasOwn(labelMap,v)?labelMap[v]:'尚未获得可信值'),'resumeOnlineField'));
  }
 }
 if(Array.isArray(result.diff)){
  const diffLabels={same:'一致',changed:'可比较，内容不同',replace:'有差异，待本人核实',unknown:'无法比较',missing:'未发现平台字段'};
  for(const d of result.diff.slice(0,40)){
   if(d&&Object.hasOwn(onlineResumeFieldLabels,d.field)&&Object.hasOwn(diffLabels,d.status))box.append(el('p',onlineResumeFieldLabels[d.field]+'：'+diffLabels[d.status],'resumeOnlineField'));
  }
 }
 if(!Array.isArray(result.diff)||!result.diff.length)box.append(el('p','尚不能可靠比较线上与本机的具体值，不能自动填入。','resumeOnlineField'));
}
async function pollResumeResult(){
 if(!resumeRequest||!$('setup').open||resumePollBusy)return;
 const request=resumeRequest;resumePollBusy=true;
 clearTimeout(resumeOnlineTimer);setOnlineButtons(true);
 try{
  const r=await resumeControl('result',{request_id:request.id});
  if(resumeRequest!==request||!$('setup').open)return;
  if(['queued','running','pause_requested','cancel_requested'].includes(r?.state)){
   resumeOnlineText('任务 #'+request.id+' 正在处理。仅等待本地结果；不会重复访问平台。');
   if(++resumeOnlinePoll<20)resumeOnlineTimer=setTimeout(pollResumeResult,2000);
   else $('resumeResultRefresh').hidden=false;
  }else{
   resumeOnlineActive=false;resumeResultStatus(r);$('resumeResultRefresh').hidden=false;await refresh();
  }
 }catch{
  if(resumeRequest===request){resumeOnlineText('未读到任务结果，点击查看结果可重读本地记录。');$('resumeResultRefresh').hidden=false;}
 }finally{resumePollBusy=false;setOnlineButtons(false);}
}
async function startResumeOnline(op){
 if(!['open','inspect','layout'].includes(op)||!$('setup').open||resumeOnlineActive||resumePollBusy)return;
 const site=$('resumeSite').value;if(!['boss','sxs'].includes(site))return;
 if(data.source!=='desktop')return resumeOnlineText('请选择内置浏览器。');
 if(data.busy||hasActiveTask())return resumeOnlineText('另一个任务正在执行，请先等待或暂停。');
 clearOnlineResult();setOnlineButtons(true);resumeOnlineText('正在提交一次只读操作…');
 const generation=resumeGeneration;
 try{
  const r=await resumeControl(op,{site});
  if(!$('setup').open||generation!==resumeGeneration)return;
  if(!Number.isSafeInteger(r?.request_id)||r.request_id<=0)throw new Error('invalid receipt');
  resumeRequest={id:r.request_id,site,op};resumeOnlineActive=true;resumeOnlineText('任务 #'+r.request_id+' 已受理，等待读取本地结果。');$('resumeResultRefresh').hidden=false;
  await pollResumeResult();
 }catch{resumeOnlineText('未确认任务已受理。请先查看任务记录，不要连续重复点击。');}
 finally{setOnlineButtons(false);}
}
$('resumeOpenSite').onclick=()=>startResumeOnline('open');
$('resumeInspectSite').onclick=()=>startResumeOnline('inspect');
$('resumeLayoutSite').onclick=()=>startResumeOnline('layout');
$('resumeResultRefresh').onclick=pollResumeResult;
$('resumeSite').onchange=()=>{clearOnlineResult();resumeOnlineText('先本人打开平台并完成登录或验证，再主动读取。');};
$('setup').addEventListener('close',()=>{
 clearResumePreview();clearOnlineResult();setOnlineButtons(false);$('resumePath').value='';$('resumeVersion').value='';$('resumeImportBody').hidden=true;$('resumeImportToggle').textContent='导入简历';$('resumePathLabel').hidden=false;
});
