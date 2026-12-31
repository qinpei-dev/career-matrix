// Only public job search controls. Never interact with messages, apply or sign-in forms.
function siteSearch(query,submit){
  const visible=e=>e.getClientRects().length&&!e.disabled;
  const box=[...document.querySelectorAll('input[type=search],input[type=text],input:not([type])')].find(e=>
    visible(e)&&!e.readOnly&&/职位|岗位|搜索|搜一搜|公司|关键词|search/i.test([e.placeholder,e.name,e.id,e.className,e.parentElement?.className,e.closest?.('[class*=search i]')?.className].join(' '))&&
    !/消息|聊天|联系人|简历|手机|验证码/.test(e.placeholder||''));
  if(!box)return 'missing';
  let root=box.parentElement;
  for(let depth=0;root&&depth<6&&root!==document.body;depth++,root=root.parentElement){
    const button=[...root.querySelectorAll('button,[role=button],a,span,div,i,img,input[type=submit]')].find(b=>
      visible(b)&&(/^(搜索|搜职位|搜岗位|找工作|搜一下|搜实习|搜一搜|搜索职位)$/.test((b.innerText||b.value||b.alt||b.title||'').replace(/\s/g,''))||
        (!b.innerText?.trim()&&/(?:search[-_]?btn|btn[-_]?search|search[-_]?icon|icon[-_]?search)/i.test(b.className)))&&
      !b.querySelector('input')&&!b.closest('[target=_blank]'));
    if(!button)continue;
    if(!submit)return 'ready';
    if(box.form && (box.form.method.toLowerCase()!=='get'||new URL(box.form.action,location.href).origin!==location.origin))return 'unsupported';
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value').set.call(box,query);
    for(const name of ['input','change'])box.dispatchEvent(new Event(name,{bubbles:true}));
    if(box.value!==query)return 'unsupported';
    setTimeout(()=>{if(box.isConnected&&box.value===query&&button.isConnected)button.click()},150);
    return 'submitted';
  }
  return 'missing';
}
if(typeof module!=='undefined')module.exports=siteSearch;
