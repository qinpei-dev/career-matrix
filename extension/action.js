// Read-only preview. No fill, click, send, upload or application is permitted.
function cmAction(opts) {
  if(!opts||opts.confirmed||opts.fill||opts.send)return false;
  const boss=location.origin==="https://www.zhipin.com";
  if(!boss && location.origin!=="https://www.shixiseng.com")return null;
  if(/人机验证|安全验证|访问过于频繁|账号异常|登录后继续|当前职位已下线|职位已关闭|已停止招聘/.test(document.body.innerText))return null;
  const shown=e=>e.getClientRects().length>0 && !e.disabled && e.getAttribute("aria-disabled")!=="true" &&
    (typeof getComputedStyle!=="function"||!["hidden","collapse"].includes(getComputedStyle(e).visibility));
  const all=(root,selector)=>[...root.querySelectorAll(selector)].filter(shown);
  const only=(root,selector)=>{const matches=all(root,selector);return matches.length===1?matches[0]:null};
  const text=e=>e?.innerText?.trim()||"";
  const url=location.origin+location.pathname;
  const chat=boss?/^\/web\/geek\/chat\/?$/.test(location.pathname):/\/(message|chat|im)\/?$/.test(location.pathname);
  let current,box;
  if(chat){
    const row=only(document,".user-list .user-item.active,.user-list li.selected,.user-list li.active,.session-item.active,.conversation-item.active,.chat-list li.active");
    box=only(document,".chat-con,.conversation-panel,.message-panel");
    if(!row||!box)return null;
    const name=text(only(row,".name,.user-name")),company=text(only(row,".company,.company-name"));
    const head=text(only(box,".chat-title,.chat-header,.chat-info,.conversation-header"));
    const last=all(box,".message-item").at(-1);
    if(!name||!company||!head.includes(name)||!head.includes(company)||!last||
      last.matches(".item-myself,.myself,.right,.self")||!last.matches(".item-friend,.friend,.left,.item-other"))return null;
    const incoming=text(only(last,".text,.message-text"));
    if(!incoming||incoming.length>1000||/不合适|暂不考虑|岗位已满|停止招聘|暂不招聘|请勿联系|不再招聘/.test(incoming))return null;
    current={url,name,company,title:head,incoming};
  }
  if(opts.kind==="apply"){
    const dialog=only(document,"[role=dialog],.dialog-wrap,.resume-dialog,.deliver-dialog,.el-dialog,.v-modal-container");
    if(!dialog)return null;
    const selected=only(dialog,".resume-item.selected,.resume-item.active,[aria-checked=true],.resume-list .checked,.resume-selected");
    if(!selected)return null;
    const resume=text(only(selected,".resume-name,.file-name,.name"))||text(selected);
    if(!resume||resume.length>180||/\n/.test(resume))return null;
    if(!chat){
      if(boss||!/^\/intern\/inn_[a-z0-9_-]+\/?$/i.test(location.pathname))return null;
      const parts=document.title.match(/^(.+?)实习招聘[-_](.+?)实习生招聘/);
      if(!parts||!text(dialog).includes(parts[1])||!text(dialog).includes(parts[2]))return null;
      current={url,name:"",company:parts[2],title:parts[1],incoming:""};
    }else if(!boss||!text(dialog).includes(current.name)||!text(dialog).includes(current.company))return null;
    current.resume=resume;
    return current;
  }
  if(!current||!chat)return null;
  return current;
}
