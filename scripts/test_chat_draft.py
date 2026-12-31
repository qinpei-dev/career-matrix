"""Run in disposable Chromium pages with every request intercepted locally."""
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[1]
JS = "\n".join((ROOT / p).read_text(encoding="utf-8") for p in
               ("extension/platforms.js", "desktop/src/chat_draft.js"))
HTML = """<!doctype html><meta charset="utf-8">
<header><div class="user-info"><span class="user-name">同学</span></div>
<a href="/logout">退出登录</a></header>
<ul class="user-list"><li class="user-item active" data-session-id="thread1">
<span class="name">招聘甲</span><span class="company">示例公司</span></li></ul>
<section class="chat-con"><div class="chat-header">招聘甲 · 示例公司</div>
<div class="job-name">开发实习</div>
<div class="message-item item-friend" data-message-id="msg1"><span class="text">在吗？</span></div>
<textarea></textarea><button onclick="window.sent=true">发送</button></section>"""


def test_drafts():
    with sync_playwright() as runtime:
        browser = runtime.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page(service_workers="block")
        page.route("**/*", lambda r: r.fulfill(content_type="text/html; charset=utf-8", body=HTML))
        for site, url in [("boss","https://www.zhipin.com/web/geek/chat"),
                          ("sxs","https://www.shixiseng.com/message")]:
            page.goto(url)
            page.add_script_tag(content=JS)

            def run(**kwargs):
                return page.evaluate("req=>cmChatDraft(req)", dict(site=site, **kwargs))

            base = run(kind="reply",phase="preview")
            assert base and base["incoming"]=="在吗？", site
            request = dict(kind="reply",phase="place",expected=base,body="在的，您好！",
                           deadline=page.evaluate("Date.now()+60000"))
            for key in ("name","company","title","account","thread","last","incoming","documentTime"):
                assert run(**{**request,"expected":{**base,key:"changed"}}) is None
            assert run(**{**request,"deadline":0}) is None
            assert run(**{**request,"phase":"send"}) is None
            assert run(**request)=="placed"
            assert run(**request) is None
            assert page.locator("textarea").input_value()==request["body"]
            page.locator("textarea").fill("")
            page.locator(".text").evaluate("e=>e.textContent='不合适'")
            assert run(kind="reply",phase="preview") is None
            assert run(kind="greeting",phase="preview") is None
            page.locator(".message-item").evaluate("e=>e.outerHTML='<div class=empty-chat>暂无消息</div>'")
            page.locator("textarea").evaluate("e=>e.outerHTML='<div contenteditable=true></div>'")
            greeting = run(kind="greeting",phase="preview")
            assert greeting and greeting["incoming"]==""
            assert run(**{**request,"kind":"greeting","expected":greeting,"body":"您好！"})=="placed"
            assert page.locator("[contenteditable]").inner_text()=="您好！"
            assert not page.evaluate("Boolean(window.sent)")

            # Trigger the real DOM send control, with every network request intercepted.
            page.goto(url)
            page.add_script_tag(content=JS)
            page.evaluate("""() => {
              window.outbox=[];
              document.querySelector('.message-item').outerHTML='<div class="empty-chat">暂无消息</div>';
              document.querySelector('button').onclick=()=>{
                const editor=document.querySelector('textarea');
                outbox.push(editor.value);
                const item=document.createElement('div');
                item.className='message-item item-myself';
                item.dataset.messageId='out'+outbox.length;
                item.innerHTML='<span class="text"></span>';
                item.firstChild.textContent=editor.value;
                editor.before(item);
                editor.value='';
              };
            }""")
            opened = run(kind="greeting",phase="preview")
            assert opened["canAuto"]
            first = dict(kind="greeting",expected=opened,reservation=1,
                         deadline=page.evaluate("Date.now()+60000"),
                         body="您好，想了解一下这个岗位目前还在招聘吗？")
            assert run(**{**first,"reservation":0},phase="auto_fill") is None
            assert run(**{**first,"body":"请加微信"},phase="auto_fill") is None
            assert run(**first,phase="auto_fill")=="placed"
            page.locator(".user-item").evaluate("e=>e.dataset.sessionId='switched'")
            assert run(**first,phase="dispatch") is None
            assert page.evaluate("outbox.length")==0
            page.locator(".user-item").evaluate("e=>e.dataset.sessionId='thread1'")
            assert run(**first,phase="dispatch")=="attempted"
            assert run(**first,phase="dispatch") is None
            assert run(**first,phase="echo")=={"observed":"out1"}
            watch=dict(kind="reply",expected=opened,observed="out1",phase="watch")
            assert run(**watch)=={"waiting":True}
            page.evaluate("""document.querySelector('textarea').insertAdjacentHTML('beforebegin',
              '<div class="message-item item-friend" data-message-id="incoming"><span class="text">您好</span></div>')""")
            received=page.locator(".item-friend .text")
            for msg in ["您好，加个微信","你好，明天面试吗","在吗？发个简历","留个电话","加QQ","谈谈薪资"]:
                received.evaluate("(e,v)=>e.textContent=v",msg)
                assert not run(**watch)["canAuto"]
            received.evaluate("e=>e.textContent='在吗？'")
            incoming=run(**watch)
            assert incoming["canAuto"] and incoming["openingId"]=="out1"
            reply=dict(kind="reply",expected=incoming,reservation=2,
                       body="在的，您好！",deadline=first["deadline"])
            assert run(**reply,phase="auto_fill")=="placed"
            received.evaluate("e=>e.textContent='在吗？加微信'")
            assert run(**reply,phase="dispatch") is None
            received.evaluate("e=>e.textContent='在吗？'")
            assert run(**reply,phase="dispatch")=="attempted"
            assert run(**reply,phase="echo")=={"observed":"out2"}
            assert page.evaluate("outbox")==[first["body"],reply["body"]]
            assert run(**reply,phase="dispatch") is None
        page.goto("https://www.zhipin.com/job_detail/example.html")
        page.set_content('''<title>「开发实习招聘」_示例公司招聘-BOSS直聘</title>
        <header><div class="user-info"><span class="user-name">同学</span></div>
        <a href="/logout">退出登录</a></header>
        <div role="dialog"><div class="dialog-title">招聘甲 · 示例公司</div>
        <div class="job-name">开发实习</div>首次沟通<textarea></textarea></div>''')
        page.add_script_tag(content=JS)
        site="boss"
        assert run(kind="greeting",phase="preview")["name"]=="招聘甲"
        page.evaluate("document.title='不一致'")
        assert run(kind="greeting",phase="preview") is None
        # BOSS may post a greeting when the job-detail control is clicked.
        page.set_content("""<title>「开发实习招聘」_示例公司招聘-BOSS直聘</title>
        <header><div class="user-info"><span class="user-name">同学</span></div>
        <a href="/logout">退出登录</a></header>
        <div class="user-nav"><div class="nav-figure">同学</div></div>
        <section class="job-banner"><h1>开发实习</h1>成都
        <a class="btn-startchat">立即沟通</a></section>
        <section class="job-boss-info"><h2>招聘甲</h2></section>""")
        page.add_script_tag(content=(ROOT/"extension/platforms.js").read_text(encoding="utf8"))
        page.add_script_tag(content=(ROOT/"desktop/src/boss_intro.js").read_text(encoding="utf8"))
        page.evaluate("""() => {
            window.starts=0;
            document.querySelector('.btn-startchat').onclick=function(){
                window.starts++;
                this.textContent='继续沟通';
                document.body.insertAdjacentHTML('beforeend','<div class="startchat-dialog"><ul class="message-list"><li class="message-item" aria-label="已发送您好，开发实习">您好，开发实习</li></ul></div>');
            };
        }""")
        target=dict(url=page.url,title="开发实习",company="示例公司",phase="preview")
        def intro():
            return page.evaluate("req=>cmJobIntro(req)",target)
        check=intro()
        assert check["state"]=="ready", check
        target.update(phase="open_once",binding=check["binding"],reservation=1,deadline=page.evaluate("Date.now()+5000"))
        assert intro()["state"]=="attempted"
        assert intro()["state"]=="blocked"
        target.update(phase="receipt")
        assert intro()==dict(state="observed",body="您好，开发实习")
        assert page.evaluate("window.starts")==1
        ui = browser.new_page()
        ui.set_default_timeout(3000)
        errors = []
        ui.on("pageerror", lambda error: errors.append(str(error)))
        ui.add_init_script('''window.nextText="您好";
        window.__TAURI__={core:{invoke:async(op,a)=>{
          if(op==="snapshot")return {profile:{target:"开发",city:"成都",keywords:"开发"},
            items:[],history:[],events:[],enabled:[false,false],notes:["",""],source:"desktop",
            accounts:[true,false],login:[{},{}],tracking:{listings:{},discovered:[]},
            queue:{items:[],counts:{}},resumeChecks:{},portable:true};
          if(op==="workflow"&&a.op==="chat_preview")return {expected:{site:"boss",
            name:"招聘甲",company:"示例公司",title:"开发实习",incoming:nextText},draft:"回复"+nextText,automatic:"您好，很高兴认识您！"};
          if(op==="workflow"&&a.op==="chat_arm")return {generation:1,until:Date.now()/1000+1800};
          if(op==="workflow"&&a.op==="chat_tick"){window.ticks=(window.ticks||0)+1;return {state:"observed"};}
          if(op==="workflow"&&a.op==="place_draft"){window.placed=a.payload;return {placed:true,sent:false}}
          return {tasks:[]};
        }}}''')
        ui.goto((ROOT/"desktop/ui/index.html").as_uri())
        ui.locator("#settings").click()
        ui.locator("#act").click()
        ui.locator("#read").click()
        ui.locator("#placeDraft").wait_for()
        ui.locator("#monitorChat").check()
        ui.evaluate("window.nextText='在吗';checkIncoming()")
        assert ui.locator("#reply").input_value()=="回复在吗"
        ui.locator("#reply").fill("手动编辑")
        ui.evaluate("window.nextText='新来信';checkIncoming()")
        assert ui.locator("#reply").input_value()=="手动编辑"
        ui.locator("#placeDraft").click()
        assert ui.evaluate("window.placed.body")=="手动编辑"
        ui.locator("#settings").click()
        ui.locator("#act").click()
        ui.locator("#read").click()
        ui.locator("#limitedToggle").click()
        ui.wait_for_function("window.ticks===1")
        assert "本人回复气泡" in ui.locator("#limitedState").inner_text()
        assert ui.locator("#limitedToggle").is_disabled()
        assert not errors, errors
        browser.close()


if __name__=="__main__":
    test_drafts()
    print("Both isolated chat fixtures passed")
