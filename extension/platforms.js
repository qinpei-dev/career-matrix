/* Self-contained: used in the extension isolated world and the desktop webview.
   Only visible page text and public job URLs are returned. */
function cmRead(terms=[]) {
  const host=location.hostname;
  const boss=host==="www.zhipin.com";
  const resumeHost=host==="resume.shixiseng.com";
  if(!boss && !resumeHost && host!=="www.shixiseng.com")return {error:"请在原平台完成登录"};
  const text=document.body?.innerText||"";
  // Keep redaction types so offline inbox triage can distinguish a link from
  // an ordinary hidden number/handle. Preserve surrounding request verbs.
  const clean=s=>s
    .replace(/(?:https?:\/\/|www\.)[^\s，。；！？、<>"'（）【】]+/gi,"[链接已隐藏]")
    .replace(/[\w.+-]+@[\w.-]+/gi,"[联系方式已隐藏]")
    .replace(/((?:微信号?|wechat|weixin|vx|wx|qq|电话号码?|电话|手机号|邮箱|联系方式)[:：\s]*)([a-z0-9_][\w.+-]{2,})/gi,(_,prefix,value)=>prefix+(/^[\d+.-]+$/.test(value)&&(value.match(/\d/g)||[]).length>=7?"[号码已隐藏]":"[联系方式已隐藏]"))
    .replace(/\+?\d(?:[\d(). -]*\d)?/g,value=>(value.match(/\d/g)||[]).length>=7?"[号码已隐藏]":value)
    .trim();
  // Check platform gates before interpreting visible account/chat UI.
  const route=location.pathname+(location.hash?.startsWith("#/")?location.hash.slice(1):location.hash?.startsWith("#!/")?location.hash.slice(2):"");
  if(/验证后继续|人机验证|访问过于频繁|访问被拒绝|拦截时间|云防御|安全验证|验证您的身份|Access Denied|403 Forbidden/i.test(text) ||
     /passport|verify|captcha/i.test(route))return {error:"需要平台验证",authState:"unknown"};
  const loginPath=s=>/(?:^|\/)(?:login|signin|sign-in|register)(?:[\/.?#]|$)/i.test(s)||(boss&&/\/web\/user\//.test(s));
  // System announcements/notice pages are not conversation inboxes. No
  // verified platform-specific notice route is available, so don't probe one.
  const noticeRoute=s=>/(?:^|\/)(?:notice[s]?|notifications?|announcements?|system[-_]?message[s]?)(?:[\/.?#]|$)/i.test(s);
  const messageEntry=s=>!noticeRoute(s)&&/(?:^|\/)(?:chat|messages?|msg|im|conversations?|inbox|message[-_]?center|chat[-_]?center)(?:\/(?:index|list|home))?(?:\.html)?\/?$/i.test(s);
  const chatPage=messageEntry(route.split("?")[0]);
  if(loginPath(route)||(!chatPage&&/登录后查看完整|登录后继续访问/.test(text)))return {error:"需要登录",guest:true,authState:"guest"};
  const visible=e=>!!e?.getClientRects?.().length && (typeof getComputedStyle!=="function"||!["hidden","collapse"].includes(getComputedStyle(e).visibility)&&getComputedStyle(e).opacity!=="0");
  const all=(root,s)=>[...(root.querySelectorAll?.(s)||[])].filter(visible);
  const attr=(e,n)=>e.getAttribute?.(n)||"";
  const label=e=>(e.innerText||"").trim();
  const find=(s,root=document)=>root.querySelector(s)?.innerText?.trim()||"";
  const anchors=all(document,"a[href]");
  const path=boss?/^\/job_detail\/[\w~-]+\.html$/:/^\/intern\/inn_[a-z0-9_-]+\/?$/i;
  const unreadable=s=>/[\uE000-\uF8FF]|&#x[0-9a-f]{4}/i.test(s);
  const readable=(...values)=>values.map(x=>(x||"").normalize("NFKC").trim()).find(x=>x&&!unreadable(x))||"";
  // The old locationText is a mixed snippet, not reliable location evidence.
  // Expose a separate field only from work-location markup or explicit labels.
  const explicitLocation=(root,selectors,fallback="")=>{
    for(const selector of selectors.split(",")){
      const values=[...new Set(all(root,selector).map(e=>readable(label(e))).filter(x=>x&&x.length<=100))];
      if(values.length===1)return clean(values[0]);
      if(values.length>1)return "";
    }
    const m=fallback.match(/(?:^|[\r\n。；;])\s*(?:工作地点|工作地址|上班地点|上班地址)\s*[:：]\s*([^\r\n。；;]{1,100})/);
    return m&&!unreadable(m[1])?clean(m[1].split(/公司介绍|公司信息|投递要求|职位推荐/)[0]):"";
  };
  const cardPlace=boss?".job-area,.job-location,.job-city,.text-city,.job-address-desc":".job_city,.job_location,.job_address,.work_city,.work-location,.job-city,.job-location,.job-address";
  const listings=anchors.filter(a=>a.origin===location.origin && path.test(a.pathname))
    .map(a=>{
      const root=a.closest?.("li,.job-card-wrapper,.intern_item,.job-card")||a;
      const snippet=root.innerText||a.innerText||"";
      return {url:a.origin+a.pathname,location:explicitLocation(root,cardPlace,snippet),locationText:clean(snippet.slice(0,150)),title:(readable(a.title,a.getAttribute("aria-label"),a.innerText.split("\n")[0],a.querySelector("[title]")?.title)||a.innerText).slice(0,100)};
    });
  const excluded=title=>["前端","产品经理","销售","运营","培训","标注"].some(word=>title.includes(word)&&!terms.some(t=>t.includes(word)));
  const cards=listings
    .filter(a=>a.title && ((terms.length?terms.some(t=>t.trim().split(/\s+/).some(word=>a.title.toLowerCase().includes(word.toLowerCase()))):/agent|大模型|智能体|ai|python|rag|llm/i.test(a.title))||(!boss&&unreadable(a.title)))&&
      (!boss||/实习/.test(a.title))&&!excluded(a.title)&&!/付费培训/.test(a.title)).slice(0,35);
  // Some navigation labels include a separate badge or icon. Accept only the
  // observed, same-origin message route; never guess an endpoint or click a menu.
  const chatLabel=x=>/^(?:消息|沟通|我的消息|私信|消息中心|聊天消息|站内信|我的沟通|聊天)(?:[（(]?[0-9]+\+?(?:条未读)?[）)]?|[•●·])?$/.test((x||"").normalize("NFKC").replace(/[\s，,:：\uE000-\uF8FF]/g,""));
  const navUrl=e=>{
    try {
      const raw=e.href||attr(e,"href")||(e.origin&&e.pathname?e.origin+e.pathname+(e.hash||""):"");
      if(!raw)return null;
      const u=new URL(raw,location.origin+location.pathname);
      if(u.origin!==location.origin||u.protocol!=="https:"||u.username||u.password)return null;
      // Preserve SPA routes but don't copy query strings or arbitrary fragments.
      const hash=/^#!?\//.test(u.hash)?u.hash.split("?")[0]:"";
      return {url:u.origin+u.pathname+hash,route:u.pathname+hash.replace(/^#!?/,"")};
    } catch { return null; }
  };
  const chatLink=anchors.filter(a=>!a.closest?.(".intern_item,.job-card,.job-card-wrapper,.job-banner,.job-detail")&&[label(a),attr(a,"aria-label"),a.title||"",attr(a,"title")].some(chatLabel))
    .map(navUrl).find(u=>u&&messageEntry(u.route)&&!loginPath(u.route))?.url||"";
  // Only conversation-list rows on a message route are eligible, not chat
  // bubbles, notification cards or unrelated badges on a public jobs page.
  const dedicatedRows=boss?".user-list .user-item,.chat-list .user-item,.user-list .friend-content-warp":
    ".session-list .session-item,.session-list .session-row,.conversation-list .conversation-item,.conversation-list .conversation-row,.im-session-list .im-session,.chat-list .chat-item,.chat-list .user-item,.chat-list .conversation-item,.chat-list .session-item,.message-list .session-item,.message-list .conversation-item,.msg-list .session-item,.msg-list .conversation-item";
  const genericRows=boss?".user-list li,.chat-list li":
    ".msg-list li,.message-list li,.chat-list li,.session-list li,.conversation-list li,.im-session-list li,.msg-list .message-item,.message-list .message-item,.msg-list .msg-item,.message-list .msg-item";
  const structuredRow=e=>e.matches(dedicatedRows)||(
    all(e,".name,.user-name,.session-name,.conversation-name,.company,.company-name,.msg-name,.chat-name").some(x=>label(x))&&
    all(e,".message-preview,.last-message,.last-msg,.msg-preview,.message-text,.message-summary,.last-content,.msg-content").some(x=>label(x)));
  const candidates=chatPage?all(document,dedicatedRows+","+genericRows).filter(e=>structuredRow(e)&&!e.closest?.(".chat-history,.message-history,.chat-messages,.message-content,.chat-con .message-item,.notice-list,.notification-list")):[];
  const rows=candidates.filter(e=>label(e) && candidates.filter(other=>other!==e&&e.contains?.(other)).length<2)
    .filter((e,_,els)=>!els.some(other=>other!==e&&other.contains?.(e)));
  const emptyText=/^(?:暂无(?:新)?消息|暂无沟通(?:记录)?|暂无会话|暂无聊天(?:记录)?|没有(?:新)?消息|没有会话|没有聊天记录|暂时没有消息|暂时没有会话|[您你]还没有消息)[。！!~～]?$/;
  const lines=text.split(/\n/).map(x=>x.trim()).filter(Boolean);
  const loading=lines.some(x=>/^(?:正在)?加载(?:中|消息中)[.。…]*$/.test(x));
  const roots=boss?[".user-list",".chat-list"]:[".msg-list",".message-list",".chat-list",".session-list",".conversation-list",".im-session-list"];
  const scopedEmpty=roots.some(root=>all(document,[".empty",".el-empty",".msg-empty",".message-empty",".chat-empty",".session-empty",".conversation-empty",".empty-message",".empty-session"].map(cls=>root+" "+cls).join(","))
    .some(e=>emptyText.test(label(e))));
  const controls=all(document,"header a,header button,nav a,nav button,[role=navigation] a,[role=navigation] button,.header a,.header button,.navbar a,.navbar button,.login-btn,.logout-btn,.user-menu a,.user-menu button,.user-info a,.user-info button");
  const signIn=s=>/^(?:登录\s*[/／]\s*注册|登录|立即登录|请先登录|扫码登录|微信扫码登录|登录后查看(?:消息|沟通|会话)?|登录后继续访问)$/.test(s);
  const loginNav=controls.some(e=>signIn(label(e))||signIn(attr(e,"aria-label")));
  const logoutNav=controls.some(e=>/^(?:退出登录|退出账号|注销登录)$/.test(label(e))||/^(?:退出登录|退出账号|注销登录)$/.test(attr(e,"aria-label")));
  const loginPrompt=s=>signIn(s)||/^(?:登录后查看完整消息|登录后才能查看消息|请登录后查看消息)$/.test(s);
  const scopedWall=all(document,".login-prompt,.login-dialog,.login-modal,.login-required,.login-mask,.login-form").some(e=>label(e).split(/\n/).some(x=>loginPrompt(x.trim())));
  const loginWall=chatPage&&(scopedWall||(!rows.length&&lines.some(loginPrompt)));
  const guestSignal=loginNav||loginWall||(!chatPage&&lines.some(x=>/^(?:登录\s*[/／]\s*注册|微信扫码.*登录|扫码登录|登录后查看|请先登录)$/.test(x)));
  // Account-specific header name or explicit logout is positive evidence.
  // Account/menu placeholders, avatar alone, message rows, generic empty boxes
  // and a link to an inbox do not establish login by themselves.
  const namedAccount=(!!chatLink||chatPage)&&all(document,"header .user-info .user-name,header .account-menu .user-name,nav .user-info .user-name,.header .user-info .user-name,.header .user-info .username,.navbar .user-info .user-name,.user-menu .user-name,.account-menu .account-name,.account-menu .user-name,header .user_info .user_name,.header .user_info .user_name,.header .user-info .user_name,header .user-box .user-name")
    .some(e=>{const name=label(e);return name.length>0&&name.length<=60&&!unreadable(name)&&!signIn(name)&&!/^(?:未登录|游客|访客|用户|账号|我的账号|个人中心|我的简历|请登录|账户|头像)$/.test(name);});
  const bossAccount=boss&&(chatPage||!!chatLink)&&all(document,".user-nav .nav-figure,.user-nav .nav-figure span").some(e=>{
    const name=label(e);
    return /^[\p{L}·]{2,24}$/u.test(name)&&!signIn(name)&&!/登录|注册|游客|个人中心|用户|账号|我的|消息|简历|访客/.test(name);
  });
  // The student header may use the default nickname and has no inbox link.
  const studentMenu=!boss&&all(document,".header .login-status .logined").some(area=>
    all(area,".nickname").some(n=>label(n)&&!signIn(label(n))&&!/未登录|游客/.test(label(n)))&&
    all(area,".mine").length>0&&[...area.querySelectorAll(".mine_item")].some(a=>/^退出登录$/.test((a.textContent||label(a)).trim()))&&
    [...area.querySelectorAll(".mine_item")].some(a=>/^我的简历/.test((a.textContent||label(a)).trim())));
  const accountEvidence=logoutNav||namedAccount||bossAccount||studentMenu;
  const authState=guestSignal?(accountEvidence?"unknown":"guest"):(accountEvidence?"authenticated":"unknown");
  const guest=authState==="unknown"?null:authState==="guest";
  // A login wall blocks reading even if contradictory account controls remain.
  if(chatPage&&(guest||loginWall))return {error:"需要登录",guest,authState};
  const empty=chatPage&&!loading&&!rows.length&&scopedEmpty;
  const knownChat=chatPage&&!loading&&authState==="authenticated"&&(rows.length>0||empty);
  const number=s=>/^[0-9]+\+?$/.test(s)?parseInt(s,10):null;
  const unreadLabel=s=>{
    const m=(s||"").trim().match(/^(?:未读(?:消息)?\s*[:：]?\s*(\d+\+?)|((?:\d+)\+?)\s*条?\s*未读(?:消息)?)$/);
    return m?number(m[1]||m[2]):null;
  };
  const unreadCount=e=>number(attr(e,"data-unread-count").trim())??unreadLabel(attr(e,"aria-label"));
  const isUnread=e=>{
    const count=unreadCount(e), flag=attr(e,"data-unread").toLowerCase();
    if(count===0||flag==="false"||flag==="0")return false;
    const own=count>0||flag==="true"||flag==="1"||e.matches(".unread,.is-unread,.has-unread");
    const marks=all(e,".badge,.unread-count,.dot-unread,.red-dot,.unread,.unread-num,.unread-dot,.el-badge__content,.ant-badge-count,.ant-badge-dot,[data-unread-count],[data-unread],[aria-label]").map(b=>{
      const badge=b.matches(".badge,.unread-count,.unread-num,.unread,.el-badge__content,.ant-badge-count");
      const count=unreadCount(b)??(badge?number(label(b)):null),flag=attr(b,"data-unread").toLowerCase();
      if(count===0||flag==="false"||flag==="0")return -1;
      if(count>0||flag==="true"||flag==="1")return 1;
      return !label(b)&&b.matches(".dot-unread,.red-dot,.unread-dot,.unread,.el-badge__content.is-dot,.ant-badge-dot")?1:0;
    });
    // Explicit zero conflicts with a stale red-dot/unread class; do not guess.
    return !marks.includes(-1)&&(own||marks.includes(1));
  };
  const messages=(knownChat?rows.filter(isUnread):[])
    .map(e=>clean(label(e).replace(/\b\d{1,2}:\d{2}\b|\d+分钟前|\d+小时前/g,"")).slice(0,420)).filter(Boolean).slice(0,8);
  const result={cards,messages,guest,authState,listed:listings.length,examples:listings.slice(0,5).map(x=>clean(x.title.split("\n")[0]).slice(0,45)),chatLink,knownChat,
    knownList:anchors.some(a=>path.test(a.pathname))||/暂无相关职位|没有找到相关|暂无职位/.test(text)};
  if(path.test(location.pathname)) {
    if(/当前职位已下线|职位已关闭|停止招聘|职位已下线|暂停招聘|已投递|继续沟通/.test(text))return {...result,closed:true};
    const title=readable(boss?document.title.match(/[「【](.+?)招聘[」】]/)?.[1]:document.title.match(/^(.+?)实习招聘/)?.[1],
      find(boss?".job-banner .name h1,.job-detail-info .job-name,h1":".job-name,.job_header .new_job_name,.job-header .name,h1"));
    const company=readable(boss?document.title.match(/[_-](.+?)招聘[-_]BOSS/)?.[1]:document.title.match(/招聘[-_](.*?)实习生招聘/)?.[1],
      find(boss?".job-boss-info .boss-info-attr,.company-info .company-name,.company-name":".com-name,.company-name,.com_intro .com_name,.company .name").split("·")[0]);
    const section=text.split(/职位描述[：:]?|职位详情[：:]?/)[1]?.split(/投递要求|工作地点|工作地址|公司介绍|公司信息|微信扫码|职位推荐/)[0];
    const desc=[...document.querySelectorAll(boss?".job-detail .job-sec-text,.job-detail-body .desc,.job-sec-text,.job-description":".job_detail,.job-detail,.job_part,.job-content,.job_desc,.job-description")]
      .filter(visible).map(e=>e.innerText.trim()).find(x=>x.length>=30)||section||"";
    const masked=/&#x[0-9a-f]{4}/i.test(desc)||(desc.match(/[\uE000-\uF8FF]/g)||[]).length>desc.length*0.05;
    const folded=[...document.querySelectorAll(".zp-more-info-layer-wrapper")].some(visible);
    result.evidence={heading:document.title.slice(0,85),title:!!title,company:!!company,desc:desc.length,masked,folded};
    const education=find(boss?".text-degree":".job_academic,.job-education,.job_msg");
    const workLocation=explicitLocation(document,boss?".location-address,.job-banner .text-city,.job-detail .job-address-desc,.job-detail .job-location":".job_header .job_city,.job_header .job_location,.job_header .job_address,.job-header .job-city,.job-header .job-location,.job-detail .job-location,.job-detail .job-address,.job-detail .work-location,.job_detail .job_address,.job_detail .job_city",text);
    if(title && company && (/python|后端|大模型|agent|智能体|rag|ai|llm/i.test(title)||terms.some(t=>title.includes(t))) && (!boss||title.includes("实习")) && !excluded(title)){
      result.lead={title:title.slice(0,100),company:company.slice(0,100),location:workLocation,source_url:location.origin+location.pathname};
    }
    if(title && company && desc?.length>=30 && !folded && !masked){
      result.job={title:title.slice(0,100),company:company.slice(0,100),description:clean(desc).slice(0,2300),
        education:education.slice(0,80),location:workLocation,source_url:location.origin+location.pathname};
    }
  }
  if(guest && !result.knownList && !result.job && !result.closed && !result.evidence)return {error:"需要登录",guest:true,authState};
  return result;
}
