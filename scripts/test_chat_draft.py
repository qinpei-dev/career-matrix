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
            name:"招聘甲",company:"示例公司",title:"开发实习",incoming:nextText},draft:"回复"+nextText};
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
        assert not errors, errors
        browser.close()


if __name__=="__main__":
    test_drafts()
    print("Both isolated chat fixtures passed")
