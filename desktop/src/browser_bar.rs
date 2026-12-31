//! Single native, DPI-aware toolbar. Only the visible account window owns one.
use std::ptr::{null, null_mut};
use tauri::{Url, WebviewWindow};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};
use webview2_com::{
    HistoryChangedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2,
    SourceChangedEventHandler,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};
pub const HEIGHT: f64 = 54.;
pub const ID: i32 = 4159;
const WM_MOUSELEAVE: u32 = 0x02a3;
const CHANGE: u32 = WM_APP + 93;
#[derive(Default)]
struct State {
    hot: u8,
    pressed: u8,
    back: bool,
    forward: bool,
    host: String,
}
struct Bar {
    core: ICoreWebView2,
    state: State,
}
fn center(w: f32) -> (f32, f32) {
    let size = (w * 0.45).clamp(264., 650.);
    ((w - size) / 2., (w + size) / 2.)
}
fn hit(x: f32, y: f32, w: f32) -> u8 {
    if !(3.0..51.).contains(&y) {
        return 0;
    }
    if x > w - 138. {
        return if x > w - 46. {
            7
        } else if x > w - 92. {
            6
        } else {
            5
        };
    }
    if !(8.0..46.).contains(&y) {
        return 0;
    }
    if (14.0..98.).contains(&x) {
        return if x < 56. { 1 } else { 2 };
    }
    if (106.0..142.).contains(&x) {
        return 3;
    }
    let right = center(w).1;
    if x > right - 36. && x < right {
        return 4;
    }
    0
}
fn paint(c: u32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255);
    p
}
struct Canvas {
    buf: Pixmap,
    t: Transform,
}
impl Canvas {
    fn pill(&mut self, x: f32, y: f32, width: f32, h: f32, c: u32) {
        let r = h / 2.;
        let mut b = PathBuilder::new();
        b.move_to(x + r, y);
        b.line_to(x + width - r, y);
        b.cubic_to(
            x + width + 0.33333 * r,
            y,
            x + width + 0.33333 * r,
            y + h,
            x + width - r,
            y + h,
        );
        b.line_to(x + r, y + h);
        b.cubic_to(x - 0.33333 * r, y + h, x - 0.33333 * r, y, x + r, y);
        b.close();
        self.buf.fill_path(
            &b.finish().unwrap(),
            &paint(c),
            FillRule::Winding,
            self.t,
            None,
        );
    }
    fn path(&mut self, points: &[(f32, f32)], pen: f32, c: u32) {
        let mut b = PathBuilder::new();
        b.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            b.line_to(x, y)
        }
        self.buf.stroke_path(
            &b.finish().unwrap(),
            &paint(c),
            &Stroke {
                width: pen,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            self.t,
            None,
        )
    }
}
fn draw(state: &State, px: u32, py: u32, scale: f32, maximized: bool) -> Option<Pixmap> {
    let width = px as f32 / scale;
    let mut c = Canvas {
        buf: Pixmap::new(px, py)?,
        t: Transform::from_scale(scale, scale),
    };
    c.buf.fill(Color::from_rgba8(242, 244, 247, 255));
    let ink = 0x303943;
    let muted = 0xabb2bb;
    let (l, r) = center(width);
    for (x, w) in [(14., 84.), (l, r - l)] {
        c.pill(x, 10., w, 36., 0xe0e4e9);
        c.pill(x, 9., w, 36., 0xd9dfe6);
        c.pill(x + 0.8, 9.8, w - 1.6, 34.4, 0xffffff);
    }
    let over = if state.pressed != 0 {
        state.pressed
    } else {
        state.hot
    };
    for (n, x) in [
        (1, 36.),
        (2, 76.),
        (3, 124.),
        (4, r - 18.),
        (5, width - 115.),
        (6, width - 69.),
        (7, width - 23.),
    ] {
        if over == n && (n != 1 || state.back) && (n != 2 || state.forward) {
            c.pill(
                x - 15.,
                12.,
                30.,
                30.,
                if n == 7 {
                    0xe24948
                } else if state.pressed != 0 {
                    0xd1d9e1
                } else {
                    0xe6ebf0
                },
            );
        }
    }
    c.path(&[(56., 19.), (56., 35.)], 0.85, 0xe2e6eb);
    for (x, d, enabled) in [(36., 1., state.back), (76., -1., state.forward)] {
        c.path(
            &[(x + 3. * d, 20.), (x - 4. * d, 27.), (x + 3. * d, 34.)],
            2.,
            if enabled { ink } else { muted },
        );
    }
    c.path(&[(115., 26.), (124., 18.5), (133., 26.)], 1.65, ink);
    c.path(
        &[
            (117.5, 24.5),
            (117.5, 34.5),
            (122., 34.5),
            (122., 28.5),
            (126., 28.5),
            (126., 34.5),
            (130.5, 34.5),
            (130.5, 24.5),
        ],
        1.55,
        ink,
    );
    // Circular reload arrow.
    let x = r - 18.;
    let arc: Vec<_> = (0..=34)
        .map(|i| {
            let a = 0.2 + i as f32 * 0.155;
            (x + 6.6 * a.cos(), 27.5 + 6.6 * a.sin())
        })
        .collect();
    c.path(&arc, 1.6, ink);
    c.path(
        &[(x + 0.2, 18.3), (x + 4.1, 22.2), (x - 0.6, 23.6)],
        1.55,
        ink,
    );
    // Compact site mark, never a security indicator.
    let x = l + 18.;
    c.pill(
        x - 9.,
        18.,
        18.,
        18.,
        if state.host.ends_with("zhipin.com") {
            0x009e98
        } else {
            0x4778a6
        },
    );
    c.path(
        &[
            (x - 4., 30.),
            (x - 4., 24.),
            (x, 28.),
            (x + 4., 24.),
            (x + 4., 30.),
        ],
        1.5,
        0xffffff,
    );
    let x = width - 115.;
    c.path(&[(x - 5., 27.), (x + 5., 27.)], 1.25, ink);
    let x = width - 69.;
    let d = if maximized { 1.5 } else { 0. };
    if maximized {
        c.path(
            &[(x - 2.5, 21.), (x + 6., 21.), (x + 6., 29.), (x + 3., 29.)],
            1.1,
            ink,
        )
    }
    c.path(
        &[
            (x - 5., 22. + d),
            (x + 5. - d, 22. + d),
            (x + 5. - d, 32.),
            (x - 5., 32.),
            (x - 5., 22. + d),
        ],
        1.15,
        ink,
    );
    let x = width - 23.;
    for d in [-5., 5.] {
        c.path(
            &[(x - 5., 27. - d), (x + 5., 27. + d)],
            1.35,
            if over == 7 { 0xffffff } else { ink },
        );
    }
    c.path(
        &[(0., 54. - 0.5 / scale), (width, 54. - 0.5 / scale)],
        1. / scale,
        0xdce1e6,
    );
    Some(c.buf)
}

unsafe fn blit(dc: HDC, mut pix: Pixmap, host: &str, scale: f32, save: Option<&str>) {
    let (width, height) = (pix.width() as i32, pix.height() as i32);
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mem = CreateCompatibleDC(dc);
    let mut ptr = null_mut();
    let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
    if !mem.is_null() && !bmp.is_null() && !ptr.is_null() {
        let old = SelectObject(mem, bmp);
        let buf = std::slice::from_raw_parts_mut(ptr as *mut u8, pix.data().len());
        buf.copy_from_slice(pix.data());
        for rgba in buf.chunks_exact_mut(4) {
            rgba.swap(0, 2)
        }
        let font = CreateFontW(
            -(14. * scale).round() as i32,
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            w!("Segoe UI"),
        );
        let prev = SelectObject(mem, font);
        SetBkMode(mem, TRANSPARENT as i32);
        SetTextColor(mem, 0x00433a33);
        let txt: Vec<_> = host.encode_utf16().chain(std::iter::once(0)).collect();
        let inset = ((center(width as f32 / scale).0 + 40.) * scale) as i32;
        let mut rect = RECT {
            left: inset,
            top: 0,
            right: width - inset,
            bottom: height,
        };
        DrawTextW(
            mem,
            txt.as_ptr(),
            -1,
            &mut rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        BitBlt(dc, 0, 0, width, height, mem, 0, 0, SRCCOPY);
        if let Some(path) = save {
            GdiFlush();
            pix.data_mut().copy_from_slice(buf);
            for rgba in pix.data_mut().chunks_exact_mut(4) {
                rgba.swap(0, 2);
                rgba[3] = 255;
            }
            let _ = pix.save_png(path);
        }
        SelectObject(mem, prev);
        DeleteObject(font);
        SelectObject(mem, old);
    }
    DeleteObject(bmp);
    DeleteDC(mem);
}
unsafe fn sync(bar: &mut Bar) {
    let mut back = windows_core::BOOL(0);
    let mut next = windows_core::BOOL(0);
    let _ = bar.core.CanGoBack(&mut back);
    let _ = bar.core.CanGoForward(&mut next);
    bar.state.back = back.as_bool();
    bar.state.forward = next.as_bool();
    let mut src = windows_core::PWSTR::null();
    if bar.core.Source(&mut src).is_ok() && !src.is_null() {
        let url = webview2_com::take_pwstr(src);
        bar.state.host = Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
    }
}
unsafe extern "system" fn proc(
    h: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    data: usize,
) -> isize {
    if msg == WM_NCDESTROY {
        windows_sys::Win32::UI::Shell::RemoveWindowSubclass(h, Some(proc), 1);
        drop(Box::from_raw(data as *mut Bar));
        return DefSubclassProc(h, msg, wp, lp);
    }
    let parent = GetParent(h);
    let mut rect = RECT::default();
    GetClientRect(h, &mut rect);
    let scale = (GetDpiForWindow(h) as f32 / 96.).max(1.);
    let pos = hit(
        (lp as i16) as f32 / scale,
        ((lp >> 16) as i16) as f32 / scale,
        rect.right as f32 / scale,
    );
    let bar = data as *mut Bar;
    match msg {
        WM_ERASEBKGND => return 1,
        CHANGE => {
            sync(&mut *bar);
            InvalidateRect(h, null(), 0);
            return 0;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            if let Some(pix) = draw(
                &(*bar).state,
                rect.right as u32,
                rect.bottom as u32,
                scale,
                IsZoomed(parent) != 0,
            ) {
                blit(dc, pix, &(*bar).state.host, scale, None);
            }
            EndPaint(h, &ps);
            return 0;
        }
        WM_MOUSEMOVE | WM_MOUSELEAVE => {
            let n = if msg == WM_MOUSELEAVE { 0 } else { pos };
            if n != (*bar).state.hot {
                (*bar).state.hot = n;
                InvalidateRect(h, null(), 0);
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            return 0;
        }
        WM_LBUTTONDBLCLK if pos == 0 => {
            toggle(parent);
            return 0;
        }
        WM_LBUTTONDOWN => {
            if pos == 0 {
                SendMessageW(
                    parent,
                    WM_NCLBUTTONDOWN,
                    HTCAPTION as usize,
                    GetMessagePos() as isize,
                );
                return 0;
            }
            SetCapture(h);
            (*bar).state.pressed = pos;
            InvalidateRect(h, null(), 0);
            return 0;
        }
        WM_CAPTURECHANGED => {
            (*bar).state.pressed = 0;
            InvalidateRect(h, null(), 0);
            return 0;
        }
        WM_LBUTTONUP => {
            let pressed = (*bar).state.pressed;
            (*bar).state.pressed = 0;
            ReleaseCapture();
            if pos == 0 || pos != pressed {
                return 0;
            }
            let core = (*bar).core.clone();
            match pos {
                1 if (*bar).state.back => {
                    let _ = core.GoBack();
                }
                2 if (*bar).state.forward => {
                    let _ = core.GoForward();
                }
                3 => {
                    let _ = core.ExecuteScript(
                        windows_core::w!("location.assign(location.origin + '/')"),
                        None,
                    );
                }
                4 => {
                    let _ = core.Reload();
                }
                5 => {
                    ShowWindow(parent, SW_MINIMIZE);
                }
                6 => toggle(parent),
                7 => {
                    PostMessageW(parent, WM_CLOSE, 0, 0);
                }
                _ => {}
            }
            return 0;
        }
        _ => {}
    }
    DefSubclassProc(h, msg, wp, lp)
}
unsafe fn toggle(w: HWND) {
    ShowWindow(
        w,
        if IsZoomed(w) != 0 {
            SW_RESTORE
        } else {
            SW_MAXIMIZE
        },
    );
}
pub fn install(w: &WebviewWindow) {
    let Ok(hwnd) = w.hwnd() else { return };
    let parent = hwnd.0 as usize;
    let _ = w.with_webview(move |view| unsafe {
        let Ok(core) = view.controller().CoreWebView2() else {
            return;
        };
        let parent = parent as HWND;
        let mut rect = RECT::default();
        GetClientRect(parent, &mut rect);
        let h = CreateWindowExW(
            0,
            w!("STATIC"),
            w!("导航"),
            WS_VISIBLE | WS_CHILD | 0x100,
            0,
            0,
            rect.right,
            (HEIGHT * GetDpiForWindow(parent) as f64 / 96.).round() as i32,
            parent,
            ID as _,
            null_mut(),
            null(),
        );
        if h.is_null() {
            return;
        }
        let mut bar = Box::new(Bar {
            core: core.clone(),
            state: State::default(),
        });
        sync(&mut bar);
        let ptr = Box::into_raw(bar);
        if SetWindowSubclass(h, Some(proc), 1, ptr as usize) == 0 {
            drop(Box::from_raw(ptr));
            DestroyWindow(h);
            return;
        }
        let target = h as usize;
        let mut token = 0;
        let _ = core.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(target as HWND, CHANGE, 0, 0);
                Ok(())
            })),
            &mut token,
        );
        let _ = core.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |_, _| {
                PostMessageW(target as HWND, CHANGE, 0, 0);
                Ok(())
            })),
            &mut token,
        );
        SetWindowPos(
            h,
            HWND_TOP,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        InvalidateRect(h, null(), 0);
    });
}
pub fn resize(w: &WebviewWindow, width: u32, height: u32) {
    if let Ok(hwnd) = w.hwnd() {
        unsafe {
            let h = GetDlgItem(hwnd.0, ID);
            if !h.is_null() {
                SetWindowPos(
                    h,
                    HWND_TOP,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    SWP_NOACTIVATE,
                );
                PostMessageW(h, CHANGE, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_and_hit_targets() {
        unsafe {
            let dc=CreateCompatibleDC(null_mut());
            blit(dc,draw(&State::default(),1600,81,1.5,false).unwrap(),"",1.5,None);
            DeleteDC(dc);
        }
        let dir = std::path::Path::new("../output/window-fit");
        std::fs::create_dir_all(dir).unwrap();
        for (width, scale) in [(740, 1.5_f32), (1040, 1.0), (1570, 1.5)] {
            let state = State {
                hot: 1,
                back: true,
                host: "www.zhipin.com".into(),
                ..Default::default()
            };
            assert_eq!(hit(36., 27., width as f32), 1);
            assert_eq!(hit(76., 27., width as f32), 2);
            assert_eq!(hit(center(width as f32).1 - 18., 27., width as f32), 4);
            assert_eq!(hit(width as f32 - 23., 27., width as f32), 7);
            let pix = draw(
                &state,
                (width as f32 * scale) as u32,
                (54. * scale) as u32,
                scale,
                false,
            )
            .unwrap();
            unsafe {
                let mem = CreateCompatibleDC(null_mut());
                blit(
                    mem,
                    pix,
                    &state.host,
                    scale,
                    Some(dir.join(format!("toolbar-{width}.png")).to_str().unwrap()),
                );
                DeleteDC(mem);
            }
        }
    }
}
