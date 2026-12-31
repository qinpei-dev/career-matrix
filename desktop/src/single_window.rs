use tauri::{webview::NewWindowResponse, AppHandle, Manager, Url, WebviewWindowBuilder, Wry};

pub fn route<'a>(
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
    app: &AppHandle,
    label: String,
    visible: bool,
    allowed: impl Fn(&Url) -> bool + Send + 'static,
) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let handle = app.clone();
    let builder = if visible {
        builder.initialization_script(
            r#"
            window.addEventListener("keydown", event => {
                if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
                if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
                event.preventDefault();
                if (event.key === "ArrowLeft") history.back();
                else history.forward();
            }, true);
        "#,
        )
    } else {
        builder
    };
    builder.on_new_window(move |url, _| {
        // WebView2 would otherwise create an unmanaged popup outside the account window.
        if visible && allowed(&url) {
            if let Some(parent) = handle.get_webview_window(&label) {
                let _ = parent.navigate(url);
            }
        }
        NewWindowResponse::Deny
    })
}

use tauri::{WebviewWindow, WindowEvent};
#[path = "browser_bar.rs"]
pub mod bar;
pub fn account_size(w: f64, h: f64) -> (f64, f64) {
    (
        (w * 0.92).min(1660.).round(),
        (h * 0.94 - 6.).clamp(320., 1130.).floor(),
    )
}

pub fn fit(width: f64, height: f64) -> f64 {
    // Leave room for the vertical scrollbar on sites using fixed desktop layouts.
    ((width - 20.) / 1400.).min(height / 770.).clamp(0.45, 1.)
}

pub fn toolbar<'a>(
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
    app: &AppHandle,
) -> tauri::Result<WebviewWindowBuilder<'a, Wry, AppHandle>> {
    let _ = app;
    Ok(builder
        .decorations(false)
        .shadow(true)
        .on_page_load(|web, _| {
            layout(&web);
        }))
}
fn layout(web: &WebviewWindow) {
    let (Ok(size), Ok(scale)) = (web.inner_size(), web.scale_factor()) else {
        return;
    };
    let height = (bar::HEIGHT * scale).round() as u32;
    if size.width == 0 || size.height <= height {
        return;
    }
    let body = tauri::PhysicalSize::new(size.width, size.height - height);
    let _ = web.as_ref().set_bounds(tauri::Rect {
        position: tauri::PhysicalPosition::new(0, height as i32).into(),
        size: body.into(),
    });
    let _ = web.set_zoom(fit(body.width as f64 / scale, body.height as f64 / scale));
    bar::resize(web, size.width, height);
}
pub fn resize_with_window(w: &WebviewWindow) {
    bar::install(w);
    layout(w);
    let app = w.app_handle().clone();
    let name = w.label().to_owned();
    w.on_window_event(move |ev| {
        if matches!(
            ev,
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
        ) {
            if let Some(w) = app.get_webview_window(&name) {
                layout(&w);
            }
        }
    });
}
