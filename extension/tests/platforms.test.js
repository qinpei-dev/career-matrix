const {test}=require('node:test');
const assert=require('node:assert/strict');
const fs=require('node:fs');
const vm=require('node:vm');
const adapter=fs.readFileSync('extension/platforms.js','utf8');
const visible={getClientRects:()=>[{}]};
function read(url,text,title='',links=[],rows=[]){
  const document={body:{innerText:text},title,querySelector:()=>null,
    querySelectorAll:s=>s==='a[href]'?links:s.startsWith('.msg-list')||s.startsWith('.user-list')?rows:[]};
  return vm.runInNewContext(adapter+';cmRead()',{document,location:new URL(url)});
}
for(const [site,detail,heading] of [
  ['https://www.zhipin.com','/job_detail/a.html','「Python 后端实习生招聘」_测试公司招聘-BOSS直聘'],
  ['https://www.shixiseng.com','/intern/inn_demo','Python 后端实习生实习招聘-测试公司实习生招聘-实习僧']]){
  test(site+" list, details and guest access",()=>{
    const anchor={...visible,origin:site,pathname:detail,title:'Python 后端实习生',innerText:'\uefed',getAttribute:()=>null,querySelector:()=>null};
    const result=read(site+'/list','登录/注册','',[anchor]);
    assert.equal(result.guest,true);
    assert.equal(result.cards[0].url,site+detail);
    const job=read(site+detail,'职位描述：Python 开发，参与 Agent 工具调用和 RAG 平台的后端接口实现，熟悉数据库及日常开发操作。工作地点：成都',heading);
    assert.equal(job.job.company,'测试公司');
    assert.equal(job.job.title,'Python 后端实习生');
    assert.equal(read(site+detail,'当前职位已下线',heading).closed,true);
    assert.ok(read(site+'/login','安全验证').error);
  });
  test(site+" message preview removes phone, ignores read",()=>{
    const boss=site.includes('zhipin'),rowClass=boss?'user-item':'conversation-item',listClass=boss?'user-list':'conversation-list';
    const inbox=dom(site+(boss?'/web/geek/chat':'/message'),[header(box('logout-btn','退出登录')),box(listClass,'',[
      box(rowClass+' unread','你好 13900000000'),box(rowClass,'已读')])]);
    assert.equal(inbox.messages.length,1);
    assert.ok(!inbox.messages[0].includes('13900000000'));
  });
}

test("partial public listings stay separate from a verified description",()=>{
  const anchor={...visible,origin:"https://www.shixiseng.com",pathname:"/intern/inn_demo",title:"&#xecf6实习",innerText:"\uecf6实习",getAttribute:()=>null,querySelector:()=>null};
  const listing=read(anchor.origin+"/interns","登录/注册","",[anchor]);
  assert.equal(listing.cards.length,1);
  const detail=read(anchor.origin+anchor.pathname,"登录/注册 职位描述：需确认","Python开发实习生实习招聘-示例实习生招聘-实习僧");
  assert.equal(detail.job,undefined);
  assert.equal(detail.lead.title,"Python开发实习生");
  const excluded=read(anchor.origin+anchor.pathname,"职位描述：需确认","AI 前端开发实习生实习招聘-示例实习生招聘-实习僧");
  assert.equal(excluded.lead,undefined);
});

// Small DOM-shaped offline fixture with descendant selectors, visible/hidden
// controls, attributes, nested rows and actual URL resolution. No live site.
function el(tag, text='', attrs={}, children=[]) {
  const e={tag,text,attrs,children,parent:null,
    get innerText(){return [text,...children.filter(c=>c.getClientRects().length).map(c=>c.innerText)].filter(Boolean).join('\n')},
    get title(){return attrs.title||''},
    getAttribute(n){return attrs[n]??null},
    getClientRects(){return attrs.hidden!==undefined||e.parent&&!e.parent.getClientRects().length?[]:[{}]},
    matches(selector){return selector.split(',').some(s=>{
      const parts=s.trim().split(/\s+(?![^\[]*\])/), leaf=parts.pop();
      let here=e;
      if(!simple(here,leaf))return false;
      while(parts.length){const part=parts.pop();do{here=here.parent}while(here&&!simple(here,part));if(!here)return false}
      return true;
    })},
    closest(selector){for(let here=e;here;here=here.parent){if(here.matches(selector))return here}return null},
    contains(other){return other===e||children.some(c=>c.contains(other))},
    querySelectorAll(selector){return children.flatMap(c=>[...(c.matches(selector)?[c]:[]),...c.querySelectorAll(selector)])},
    querySelector(selector){return e.querySelectorAll(selector)[0]||null},
  };
  for(const c of children)c.parent=e;
  return e;
}
function simple(e,s){
  const tag=s.match(/^[a-z]+/i)?.[0];if(tag&&e.tag!==tag)return false;
  const classes=(e.attrs.class||'').split(/\s+/);
  if([...s.matchAll(/\.([\w-]+)/g)].some(m=>!classes.includes(m[1])))return false;
  for(const m of s.matchAll(/\[([\w-]+)(?:=([^\]]+))?\]/g)){
    const v=e.getAttribute(m[1]);if(v===null||m[2]!==undefined&&v!==m[2].replace(/^['\"]|['\"]$/g,''))return false;
  }
  return true;
}
const box=(cls,text='',children=[],attrs={})=>el('div',text,{class:cls,...attrs},children);
const anchor=(href,text='',attrs={},children=[])=>el('a',text,{href,...attrs},children);
function dom(url,children,title=''){
  const location=new URL(url),body=el('body','',{},children);
  for(const a of body.querySelectorAll('a[href]')){
    const u=new URL(a.attrs.href,location);
    Object.assign(a,{href:u.href,origin:u.origin,pathname:u.pathname,hash:u.hash});
  }
  const document={body,title,querySelector:body.querySelector,querySelectorAll:body.querySelectorAll};
  return vm.runInNewContext(adapter+';cmRead()',{document,location,URL});
}
const sxs='https://www.shixiseng.com';
const header=(...children)=>el('header','',{},children);
const sxsJob=(children=[])=>box('intern_item','',[
  anchor('/intern/inn_demo','AI 后端实习'),...children]);

test('SXS named account plus visible same-origin inbox with a number badge',()=>{
  const nav=header(box('user-info','',[box('user-name','示例用户')]),anchor('/user/message?tracking=demo','我的消息',{},[box('badge','99+')]));
  const result=dom(sxs+'/interns',[nav,sxsJob()]);
  assert.equal(result.authState,'authenticated');assert.equal(result.guest,false);
  assert.equal(result.chatLink,sxs+'/user/message');assert.equal(result.knownChat,false);
  assert.equal(result.messages.length,0);assert.equal(result.knownList,true);
  assert.ok(!JSON.stringify(result).includes('示例用户'));
});

test('SXS bare navigation and empty public-page text never certify account or inbox',()=>{
  const result=dom(sxs+'/interns',[header(anchor('/message','消息')),box('message-empty','暂无消息'),sxsJob()]);
  assert.equal(result.authState,'unknown');assert.equal(result.guest,null);assert.equal(result.knownChat,false);assert.equal(result.chatLink,sxs+'/message');
  const guest=dom(sxs+'/interns',[header(anchor('/login','登录/注册'),anchor('/message','消息')),sxsJob()]);
  assert.equal(guest.authState,'guest');assert.equal(guest.guest,true);assert.equal(guest.knownList,true);
  const foreign=dom(sxs+'/interns',[anchor('https://www.shixiseng.com.evil.test/message','消息'),anchor('/not-message','消息'),anchor('/message/delete','消息'),sxsJob()]);
  assert.equal(foreign.chatLink,'');
});

test('SXS observed SPA inbox route keeps the route but not query parameters',()=>{
  const front=dom(sxs+'/interns',[header(anchor('/#/message?tracking=demo','',{ 'aria-label':'消息 (2)'})),sxsJob()]);
  assert.equal(front.chatLink,sxs+'/#/message');assert.equal(front.authState,'unknown');
  const empty=dom(sxs+'/#/message',[header(box('user-info','',[box('user-name','示例用户')])),box('message-list','',[box('message-empty','暂无会话')])]);
  assert.equal(empty.knownChat,true);assert.equal(empty.authState,'authenticated');assert.equal(empty.messages.length,0);
});

test('SXS authenticated empty inbox differs from loading/unrecognized page',()=>{
  const empty=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('message-list','',[box('empty','暂无会话')])]);
  assert.equal(empty.knownChat,true);assert.equal(empty.authState,'authenticated');assert.equal(empty.messages.length,0);
  const unscoped=dom(sxs+'/message',[box('generic-panel','暂无消息')]);
  assert.equal(unscoped.authState,'unknown');assert.equal(unscoped.knownChat,false);
  const loading=dom(sxs+'/message',[box('message-list','正在加载消息中')]);
  assert.equal(loading.knownChat,false);assert.equal(loading.authState,'unknown');assert.equal(loading.messages.length,0);
  const unknown=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('new-layout','会话加载失败')]);
  assert.equal(unknown.authState,'authenticated');assert.equal(unknown.knownChat,false);
});

test('SXS read only explicit unread count or visible dot in conversation-list rows',()=>{
  const row=(name,badge,attributes={})=>box('conversation-item',name,badge?[badge]:[],attributes);
  const rows=[
    row('数字未读 13900000000',box('unread-count','3')),
    row('已读数字',box('badge','0')),
    row('红点未读',box('red-dot')),
    row('隐藏标记',box('red-dot','',[],{hidden:''})),
    row('普通标签',box('badge','已读')),
    row('空普通标签',box('badge')),
    row('明确行数量',null,{'data-unread-count':'2'}),
    row('明确零数量',box('red-dot'),{'data-unread-count':'0'}),
    box('conversation-item unread','矛盾零徽章',[box('unread-count','0')]),
    row('无关数字',box('avatar-label','7',[],{'aria-label':'序号'})),
    row('无障碍未读',box('status','',[],{'aria-label':'2条未读'})),
    row('请先登录',null), // content of a visible conversation, not a gate
  ];
  const result=dom(sxs+'/message',[header(box('user-info','',[box('user-name','示例用户')])),box('conversation-list','',rows),box('chat-history','',[box('message-list','',[el('li','历史气泡',{},[box('red-dot')])])])]);
  assert.equal(result.authState,'authenticated');assert.equal(result.knownChat,true);
  assert.equal(result.messages.length,4);
  assert.ok(result.messages.some(x=>x.includes('数字未读')&&x.includes('[号码已隐藏]')));
  for(const name of ['红点未读','明确行数量','无障碍未读'])assert.ok(result.messages.some(x=>x.includes(name)));
  for(const name of ['已读数字','隐藏标记','普通标签','空普通标签','明确零数量','矛盾零徽章','无关数字','历史气泡'])assert.ok(!result.messages.some(x=>x.includes(name)));
});

test('SXS login and verification gates override misleading inbox content',()=>{
  const login=dom(sxs+'/user/login',[box('message-empty','暂无消息')]);
  assert.equal(login.error,'需要登录');assert.equal(login.authState,'guest');
  const wall=dom(sxs+'/message',[box('message-empty','暂无消息'),box('login-prompt','请先登录')]);
  assert.equal(wall.error,'需要登录');assert.equal(wall.authState,'guest');
  const captcha=dom(sxs+'/message',[box('message-empty','暂无消息'),box('gate','安全验证')]);
  assert.equal(captcha.error,'需要平台验证');assert.equal(captcha.authState,'unknown');
  assert.equal(dom(sxs+'/#/captcha',[]).error,'需要平台验证');
});

test('SXS structured work location comes only from explicitly identified job fields',()=>{
  const card=dom(sxs+'/interns',[sxsJob([box('company-name','北京示例公司'),box('job_city','成都')])]);
  assert.equal(card.cards[0].location,'成都');
  const other=dom(sxs+'/interns',[sxsJob([box('company-name','北京示例公司'),box('description','曾在上海实习')])]);
  assert.equal(other.cards[0].location,'');assert.ok(other.cards[0].locationText.includes('北京'));
  const heading='Python 后端实习生实习招聘-测试公司实习生招聘-实习僧';
  const text='职位描述：Python 开发，参与 Agent 工具调用和 RAG 平台的后端接口实现，熟悉数据库及日常开发操作。工作地点：成都。';
  const detail=dom(sxs+'/intern/inn_demo',[box('job-detail',text)],heading);
  assert.equal(detail.job.location,'成都');assert.equal(detail.lead.location,'成都');
  const noLocation=dom(sxs+'/intern/inn_demo',[box('job-detail','职位描述：Python 开发，参与 Agent 工具调用和 RAG 平台的后端接口实现，熟悉北京公司业务及日常开发操作。')],heading);
  assert.equal(noLocation.job.location,'');
});


test('SXS notices, generic empty states and generic rows must never certify inbox',()=>{
  const notice=dom(sxs+'/notice',[header(box('logout-btn','退出登录')),box('message-list','',[box('message-empty','暂无消息')])]);
  assert.equal(notice.authState,'authenticated');assert.equal(notice.knownChat,false);
  const noticeLink=dom(sxs+'/interns',[header(anchor('/notice','消息')),sxsJob()]);
  assert.equal(noticeLink.chatLink,'');
  const publicEmpty=dom(sxs+'/message',[box('message-list','',[box('message-empty','暂无消息')])]);
  assert.equal(publicEmpty.authState,'unknown');assert.equal(publicEmpty.knownChat,false);
  const detachedEmpty=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('message-empty','暂无消息')]);
  assert.equal(detachedEmpty.authState,'authenticated');assert.equal(detachedEmpty.knownChat,false);
  const publicRows=dom(sxs+'/message',[box('conversation-list','',[box('conversation-item unread','示例来信')])]);
  assert.equal(publicRows.authState,'unknown');assert.equal(publicRows.knownChat,false);assert.equal(publicRows.messages.length,0);
  const genericRows=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('message-list','',[el('li','系统告知',{},[box('red-dot')])])]);
  assert.equal(genericRows.authState,'authenticated');assert.equal(genericRows.knownChat,false);assert.equal(genericRows.messages.length,0);
  const contradiction=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('login-prompt','请先登录'),box('conversation-list','',[box('conversation-item unread','示例来信')])]);
  assert.equal(contradiction.authState,'unknown');assert.equal(contradiction.guest,null);assert.equal(contradiction.error,'需要登录');
});


test('inbox preprocessing preserves link danger markers and redacts contact values',()=>{
  const raw='您好，明天来面试，打开 https://example.test/private-link';
  const contact='加我微信号 EXAMPLE_HANDLE，电话 13900000000，邮箱 hr@example.test';
  const page=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('conversation-list','',[
    box('conversation-item unread',raw),box('conversation-item unread',contact)])]);
  // Exact first fixture is also passed into the Rust inbox classifier test.
  assert.equal(page.messages[0],'您好，明天来面试，打开 [链接已隐藏]');
  assert.equal(page.messages[1],'加我微信号 [联系方式已隐藏]，电话 [号码已隐藏]，邮箱 [联系方式已隐藏]');
  for(const secret of ['private-link','EXAMPLE_HANDLE','13900000000','hr@example.test'])assert.ok(!JSON.stringify(page.messages).includes(secret));
  const punctuation=dom(sxs+'/message',[header(box('logout-btn','退出登录')),box('conversation-list','',[
    box('conversation-item unread','明天面试，https://example.test/invite，打开填写资料')])]);
  assert.equal(punctuation.messages[0],'明天面试，[链接已隐藏]，打开填写资料');
});

test('BOSS named navigation and conversation rows require explicit unread evidence',()=>{
  const view=name=>dom('https://www.zhipin.com/web/geek/chat',[
    box('user-nav','',[box('nav-figure',name)]),
    box('user-list','',[box('friend-content-warp','',[box('last-msg-text','你好'),box('red-dot')]),box('friend-content-warp','历史消息')])
  ]);
  assert.equal(view('测试同学').knownChat,true);
  assert.deepEqual([...view('测试同学').messages],['你好']);
  assert.equal(view('游客').knownChat,false);
  assert.equal(view('').knownChat,false);
});

test('SXS student menu works without chat link, including default nickname and resume host',()=>{
  const nav=()=>box('header','',[box('login-status','',[box('logined','',[box('mine','',[box('mine_item','我的简历 (30%)'),box('mine_item','退出登录')]),box('nickname','同学')])])]);
  for(const url of [sxs+'/','https://resume.shixiseng.com/resume/example']){
    const v=dom(url,[nav()]);
    assert.equal(v.authState,'authenticated');assert.equal(v.knownChat,false);
  }
  assert.notEqual(dom(sxs+'/',[box('nickname','同学')]).authState,'authenticated');
  assert.notEqual(dom(sxs+'/',[nav(),box('gate','安全验证')]).authState,'authenticated');
});
