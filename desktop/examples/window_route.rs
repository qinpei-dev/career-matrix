#[path = "../src/single_window.rs"]
mod single_window;
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
fn nav(w: &tauri::WebviewWindow, position: i32) {
    let scale = w.scale_factor().unwrap();
    unsafe {
        let bar = GetDlgItem(w.hwnd().unwrap().0, single_window::bar::ID);
        assert!(!bar.is_null());
        let coords =
            (((27. * scale) as isize) << 16) | (((36 + 40 * position) as f64 * scale) as isize);
        assert_ne!(PostMessageW(bar, WM_LBUTTONDOWN, 1, coords), 0);
        assert_ne!(PostMessageW(bar, WM_LBUTTONUP, 0, coords), 0);
    }
}
fn inspect(w: &tauri::WebviewWindow, stage: &str) {
    let (tx, rx) = std::sync::mpsc::channel();
    w.eval_with_callback(
        "JSON.stringify([innerWidth,innerHeight,document.documentElement.scrollWidth])",
        move |v| {
            let _ = tx.send(v);
        },
    )
    .unwrap();
    let raw = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let vals: Vec<u32> =
        serde_json::from_str(&serde_json::from_str::<String>(&raw).unwrap()).unwrap();
    println!("{stage}: {vals:?}");
    if stage != "before" && vals[2] > vals[0] + 1 {
        std::process::exit(2)
    }
    if stage != "before" {
        let scale = w.scale_factor().unwrap();
        let total = w.inner_size().unwrap();
        let bounds = w.as_ref().bounds().unwrap();
        let body = bounds.size.to_physical::<u32>(scale);
        let (tx, rx) = std::sync::mpsc::channel();
        w.with_webview(move |v| unsafe {
            let mut host = Default::default();
            v.controller().ParentWindow(&mut host).unwrap();
            let mut r = windows_sys::Win32::Foundation::RECT::default();
            GetWindowRect(host.0, &mut r);
            tx.send(r.top).unwrap();
        })
        .unwrap();
        let start = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let mut screen = windows_sys::Win32::Foundation::RECT::default();
        let mut rect = windows_sys::Win32::Foundation::RECT::default();
        unsafe {
            let bar = GetDlgItem(w.hwnd().unwrap().0, single_window::bar::ID);
            if bar.is_null()
                || GetWindowRect(bar, &mut screen) == 0
                || GetClientRect(bar, &mut rect) == 0
            {
                std::process::exit(3)
            }
        }
        println!(
            "bar={} webview_top={} webview_height={} total={}",
            rect.bottom,
            start - screen.top,
            body.height,
            total.height
        );
        if screen.bottom != start || body.height + rect.bottom as u32 != total.height {
            std::process::exit(4)
        }
    }
}
fn main() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            let mut buf = [0; 2048];
            let _ = s.read(&mut buf);
            let body = r#"<!doctype html><html><meta charset="utf-8"><style>body{margin:0;background:#edf3f4;min-width:1320px;font:18px Segoe UI;color:#223430}header{background:#183b38;padding:18px 45px;color:white}main{width:1260px;margin:22px auto;display:flex;justify-content:space-between}section{padding:25px;background:white;width:750px}aside{padding:25px;background:white;width:360px}a{color:#078679}</style><header>CareerMatrix　/　离线布局测试　 ·　 岗位列表　　公司　　消息</header><main><section><h2>AI 应用开发实习生</h2><a target="_blank" href="/detail?job=42">查看岗位详情 →</a></section><aside>右侧信息栏　·　成都<br><p>工作地点与岗位要求</p></aside></main></html>"#;
            let _=write!(s,"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body);
        }
    });
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    context.config_mut().identifier = "dev.local.cm.windowtest".into();
    tauri::Builder::default().setup(move|app|{
        let handle=app.handle().clone();
        let homepage=Url::parse(&format!("{origin}/home"))?;
        let before=std::env::args().any(|a|a=="--before");
        let m=app.primary_monitor()?.unwrap();
        let area=m.work_area().size.to_logical::<f64>(m.scale_factor());
        let (width,height)=if before{(920.,670.)}else{single_window::account_size(area.width,area.height)};
        println!("work area {area:?} scale {} default {width} x {height}",m.scale_factor());
        let b=WebviewWindowBuilder::new(app.handle(),"fixture",WebviewUrl::External(homepage)).title("CareerMatrix · 网页布局测试").visible(true).focused(false).inner_size(width,height);
        let b=if before{b.on_page_load(|w,_|{let _=w.set_zoom(920./1160.);})}else{single_window::toolbar(b,app.handle())?};
        let w=single_window::route(b,app.handle(),"fixture".into(),true,move|u|u.origin().ascii_serialization()==origin).build()?;
        if !before{single_window::resize_with_window(&w)}
        thread::spawn(move||{
            let check=|dest:&str|{
                for _ in 0..100{
                    if w.url().is_ok_and(|u|u.as_str().ends_with(dest))&&handle.webview_windows().len()==1{
                        thread::sleep(Duration::from_millis(400));
                        println!("OK {dest}");return
                    }
                    thread::sleep(Duration::from_millis(70));
                }
                eprintln!("failed expected {dest}, got {:?}",w.url());std::process::exit(1)
            };
            check("/home");
            if before{inspect(&w,"before");handle.exit(0);return}
            inspect(&w,"after");
            w.eval("document.querySelector('a').click()").unwrap();
            check("/detail?job=42");
            w.eval("window.dispatchEvent(new KeyboardEvent('keydown',{altKey:true,key:'ArrowLeft'}))").unwrap();
            check("/home");
            nav(&w,1);
            check("/detail?job=42");
            nav(&w,0);
            check("/home");
            w.set_size(tauri::LogicalSize::new(950.,620.)).unwrap();
            thread::sleep(Duration::from_millis(850));
            inspect(&w,"narrow");
            w.eval("window.open('/company' ,'_blank')").unwrap();
            check("/company");
            w.eval("window.open('https://external.invalid/','_blank')").unwrap();
            thread::sleep(Duration::from_millis(400));
            check("/company");
            nav(&w,2);
            check("/");
            nav(&w,0);
            check("/company");
            w.set_size(tauri::LogicalSize::new(1280.,810.)).unwrap();
            thread::sleep(Duration::from_millis(650));
            inspect(&w,"restored");
            handle.exit(0);
        });
        Ok(())
    }).run(context).unwrap();
}
