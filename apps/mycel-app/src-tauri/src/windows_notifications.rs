use super::desktop_alert::{Alert, Display, Recent, delivery};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::{
        Notifications::{
            NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotificationMode,
        },
        Shell::FocusSessionManager,
    },
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP, SND_SYSTEM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{
                QUNS_ACCEPTS_NOTIFICATIONS, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
                SHQueryUserNotificationState,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

const CLASS: windows::core::PCWSTR = w!("MycelMessagePopup");
const LIMIT: usize = 3;
const LIFE_MS: u32 = 6_500;
const DEFER_LIMIT: Duration = Duration::from_secs(120);

#[repr(align(4))]
struct Wave<const N: usize>([u8; N]);
const WAVE_SIZE: usize = include_bytes!("../sounds/mycel-incoming.wav").len();
// Static PCM storage is valid for asynchronous PlaySoundW.
static MYCEL_CHIME: Wave<WAVE_SIZE> = Wave(*include_bytes!("../sounds/mycel-incoming.wav"));

struct Popup {
    hwnd: HWND,
    chat: String,
    message: String,
    title: String,
    body: String,
    waiting: Option<Instant>,
    foreground: Rc<dyn Fn() -> bool>,
    open: Box<dyn FnOnce()>,
}

thread_local! {
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static POPUPS: RefCell<Vec<Popup>> = const { RefCell::new(Vec::new()) };
    static RECENT: RefCell<Recent> = RefCell::new(Recent::default());
}

// Run on the UI apartment. On older Windows versions the mode API may be
// unavailable. In that case leave a blocked presentation entirely to Windows.
fn display() -> Display {
    if FocusSessionManager::IsSupported().unwrap_or(false)
        && FocusSessionManager::GetDefault()
            .and_then(|m| m.IsFocusActive())
            .unwrap_or(false)
    {
        return Display::System;
    }
    let mode = ToastNotificationManager::GetDefault()
        .and_then(|m| m.NotificationMode())
        .ok();
    if mode != Some(ToastNotificationMode::Unrestricted) {
        return Display::System;
    }
    match unsafe { SHQueryUserNotificationState() } {
        Ok(QUNS_ACCEPTS_NOTIFICATIONS) => Display::Now,
        Ok(QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN) => Display::Later,
        _ => Display::System, // quiet time, locked, presentation, or unknown
    }
}

fn is_in_foreground(app: &AppHandle) -> bool {
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let Ok(window) = main.hwnd() else {
        return main.is_visible().unwrap_or(false)
            && !main.is_minimized().unwrap_or(true)
            && main.is_focused().unwrap_or(false);
    };
    let hwnd = HWND(window.0);
    unsafe {
        let front = GetForegroundWindow();
        !front.0.is_null()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && (front == hwnd || GetAncestor(front, GA_ROOTOWNER) == hwnd)
    }
}

fn xml_text(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().take(1024) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn center_only(app_id: &HSTRING, title: &str, body: &str) -> Result<()> {
    let xml = XmlDocument::new()?;
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        xml_text(title), xml_text(body),
    )))?;
    let toast = ToastNotification::CreateToastNotification(&xml)?;
    toast.SetSuppressPopup(true)?;
    ToastNotificationManager::CreateToastNotifierWithId(app_id)?.Show(&toast)
}

pub(super) fn on_focus(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !is_in_foreground(&handle) {
            return;
        }
        let popups = POPUPS.with(|ps| ps.borrow().iter().map(|p| p.hwnd).collect::<Vec<_>>());
        for hwnd in popups {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    });
}

pub(super) fn show(
    app: &AppHandle,
    space: &str,
    chat: &str,
    message: &str,
    title: &str,
    body: &str,
) {
    let handle = app.clone();
    let route = message_route(space, chat, message);
    let chat = format!("{space}/{chat}");
    let (message, title, body) = (message.to_owned(), title.to_owned(), body.to_owned());
    let _ = app.run_on_main_thread(move || {
        if !RECENT.with(|r| r.borrow_mut().first(&chat, &message, Instant::now()))
            || is_in_foreground(&handle)
        {
            return;
        }
        let app_id = HSTRING::from(handle.config().identifier.as_str());
        let enabled = ToastNotificationManager::CreateToastNotifierWithId(&app_id)
            .and_then(|n| n.Setting())
            .is_ok_and(|s| s == NotificationSetting::Enabled);
        let mode = display();
        let audio = handle
            .state::<super::NotificationSound>()
            .0
            .load(std::sync::atomic::Ordering::Relaxed);
        // Check real focus at presentation, not when enqueueing from the network.
        match delivery(is_in_foreground(&handle), enabled, mode, audio) {
            Alert::Suppressed => {}
            Alert::CenterOnly => {
                // An explicitly silent OS-owned history item. Never fall back
                // to the default Windows chime when quiet or policy is unknown.
                let _ = center_only(&app_id, &title, &body);
            }
            Alert::Popup { defer, sound } => {
                if sound {
                    let _ = unsafe {
                        PlaySoundW(
                            PCWSTR(MYCEL_CHIME.0.as_ptr().cast()),
                            None,
                            SND_MEMORY | SND_ASYNC | SND_SYSTEM | SND_NODEFAULT | SND_NOSTOP,
                        )
                    };
                }
                let focus = handle.clone();
                if let Err(error) = show_popup(
                    chat,
                    message,
                    title,
                    body,
                    defer,
                    move || is_in_foreground(&focus),
                    move || {
                        super::show_main(&handle);
                        let _ = handle.emit("deep-link://new-url", [route]);
                    },
                ) {
                    eprintln!("Windows notification: {error}");
                }
            }
        }
    });
}

/// Also remove hidden cards: opening a conversation must not replay its banners later.
pub(super) fn dismiss(app: &AppHandle, chat: String, message: Option<String>) {
    let _ = app.run_on_main_thread(move || {
        let windows = POPUPS.with(|ps| {
            ps.borrow()
                .iter()
                .filter(|p| {
                    message
                        .as_ref()
                        .map_or(p.chat == chat, |id| id == &p.message)
                })
                .map(|p| p.hwnd)
                .collect::<Vec<_>>()
        });
        for hwnd in windows {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    });
}

fn message_route(space: &str, chat: &str, message: &str) -> String {
    format!("mycel://notification?space={space}&chat={chat}&message={message}")
}

fn work_area() -> Result<RECT> {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        Ok(info.rcWork)
    }
}

// Native calls can re-enter the window proc. Never keep the RefCell borrowed across them.
fn reflow() -> Result<()> {
    let visible = POPUPS.with(|ps| {
        ps.borrow()
            .iter()
            .rev()
            .filter(|p| p.waiting.is_none())
            .map(|p| p.hwnd)
            .collect::<Vec<_>>()
    });
    if visible.is_empty() {
        return Ok(());
    }
    let work = work_area()?;
    let mut bottom = work.bottom;
    for hwnd in visible {
        let margin = scaled(hwnd, 14);
        let width = scaled(hwnd, 340).min(work.right - work.left);
        let height = scaled(hwnd, 92);
        bottom -= margin + height;
        unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                (work.right - width - margin).max(work.left),
                bottom.max(work.top),
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
    }
    Ok(())
}

fn show_popup(
    chat: String,
    message: String,
    title: String,
    body: String,
    defer: bool,
    foreground: impl Fn() -> bool + 'static,
    open: impl FnOnce() + 'static,
) -> Result<()> {
    unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        REGISTERED.with(|registered| -> Result<()> {
            if !registered.get() {
                if RegisterClassW(&WNDCLASSW {
                    hCursor: LoadCursorW(None, IDC_HAND)?,
                    hInstance: instance,
                    lpfnWndProc: Some(window_proc),
                    lpszClassName: CLASS,
                    ..Default::default()
                }) == 0
                {
                    return Err(Error::from_thread());
                }
                registered.set(true);
            }
            Ok(())
        })?;
        let work = work_area()?;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            CLASS,
            w!("Mycel"),
            WS_POPUP,
            work.left,
            work.top,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?;
        let oldest = POPUPS.with(|ps| {
            let mut ps = ps.borrow_mut();
            ps.push(Popup {
                hwnd,
                chat,
                message,
                title,
                body,
                waiting: defer.then(Instant::now),
                foreground: Rc::new(foreground),
                open: Box::new(open),
            });
            (ps.len() > LIMIT).then(|| ps[0].hwnd)
        });
        if let Some(old) = oldest {
            let _ = DestroyWindow(old);
        }
        let displayed = if defer { Ok(()) } else { reflow() };
        if displayed.is_err()
            || SetTimer(Some(hwnd), 1, if defer { 800 } else { LIFE_MS }, None) == 0
        {
            let error = displayed.err().unwrap_or_else(Error::from_thread);
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
    }
    Ok(())
}

fn timer(hwnd: HWND) {
    let waiting = POPUPS.with(|ps| {
        ps.borrow()
            .iter()
            .find(|p| p.hwnd == hwnd)
            .and_then(|p| p.waiting.map(|since| (since, Rc::clone(&p.foreground))))
    });
    if waiting.is_some_and(|(since, foreground)| !foreground() && since.elapsed() < DEFER_LIMIT) {
        match display() {
            Display::Later => return,
            Display::Now => {
                POPUPS.with(|ps| {
                    if let Some(p) = ps.borrow_mut().iter_mut().find(|p| p.hwnd == hwnd) {
                        p.waiting = None;
                    }
                });
                if reflow().is_ok() && unsafe { SetTimer(Some(hwnd), 1, LIFE_MS, None) } != 0 {
                    return;
                }
            }
            Display::System => {}
        }
    }
    let _ = unsafe { DestroyWindow(hwnd) };
}

fn take_popup(hwnd: HWND) -> Option<Popup> {
    POPUPS.with(|ps| {
        let mut ps = ps.borrow_mut();
        let i = ps.iter().position(|p| p.hwnd == hwnd)?;
        Some(ps.remove(i))
    })
}

fn scaled(hwnd: HWND, value: i32) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    (value * if dpi == 0 { 96 } else { dpi as i32 } + 48) / 96
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                let text = POPUPS.with(|ps| {
                    ps.borrow()
                        .iter()
                        .find(|p| p.hwnd == hwnd)
                        .map(|p| (p.title.clone(), p.body.clone()))
                });
                if let Some((title, body)) = text {
                    paint(hwnd, &title, &body);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let mut bounds = RECT::default();
                let _ = GetClientRect(hwnd, &mut bounds);
                let x = lparam.0 as i16 as i32;
                let y = (lparam.0 >> 16) as i16 as i32;
                let close = x >= bounds.right - scaled(hwnd, 36) && y < scaled(hwnd, 35);
                let target = take_popup(hwnd);
                let _ = DestroyWindow(hwnd);
                if let Some(popup) = target.filter(|_| !close) {
                    (popup.open)();
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_TIMER => {
                timer(hwnd);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = take_popup(hwnd);
                let _ = reflow();
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn paint(hwnd: HWND, title: &str, body: &str) {
    let px = |v| scaled(hwnd, v);
    let bounds = |l, t, r, b| RECT {
        left: px(l),
        top: px(t),
        right: px(r),
        bottom: px(b),
    };
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let _ = FillRect(dc, &client, GetSysColorBrush(COLOR_WINDOW));
        let stripe = bounds(0, 0, 4, 92);
        let _ = FillRect(dc, &stripe, GetSysColorBrush(COLOR_HIGHLIGHT));
        SetBkMode(dc, TRANSPARENT);
        let _ = SetTextColor(dc, COLORREF(GetSysColor(COLOR_WINDOWTEXT)));
        let draw = |text: &str, mut rect: RECT, size, weight| {
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let previous = SelectObject(dc, font.into());
            let mut text: Vec<u16> = text
                .chars()
                .take(1_024)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>()
                .encode_utf16()
                .collect();
            let _ = DrawTextW(
                dc,
                &mut text,
                &mut rect,
                DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let _ = SelectObject(dc, previous);
            let _ = DeleteObject(font.into());
        };
        let right = client.right;
        let at = |top, bottom, margin| RECT {
            left: px(16),
            right: right - px(margin),
            top: px(top),
            bottom: px(bottom),
        };
        draw("Mycel", at(10, 29, 42), 12, 400);
        draw(title, at(33, 54, 16), 15, 600);
        draw(body, at(61, 82, 16), 14, 400);
        draw(
            "×",
            RECT {
                left: right - px(27),
                ..at(7, 32, 6)
            },
            19,
            400,
        );
        let _ = EndPaint(hwnd, &ps);
    }
}

#[test]
fn notification_keeps_group_chat_link() {
    assert_eq!(
        message_route("main", "", "abc"),
        "mycel://notification?space=main&chat=&message=abc"
    );
}

#[test]
fn native_popup_accepts_click_without_activating() {
    use std::rc::Rc;

    let opened = Rc::new(Cell::new(false));
    let clicked = opened.clone();
    show_popup(
        "main/".into(),
        "id".into(),
        "Тестовый отправитель".into(),
        "Сообщение".into(),
        false,
        || false,
        move || {
            clicked.set(true);
        },
    )
    .unwrap();
    let hwnd = POPUPS.with(|ps| ps.borrow().last().unwrap().hwnd);
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let activated = GetForegroundWindow() == hwnd;
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, None, Some(LPARAM(10 | (60 << 16))));
        assert!(!IsWindow(Some(hwnd)).as_bool());
        assert!(visible && !activated);
    }
    assert!(opened.get());

    for i in 0..4 {
        show_popup(
            "main/".into(),
            i.to_string(),
            "Test".into(),
            "Body".into(),
            false,
            || false,
            || {},
        )
        .unwrap();
    }
    let windows = POPUPS.with(|ps| {
        ps.borrow()
            .iter()
            .map(|p| (p.message.clone(), p.hwnd))
            .collect::<Vec<_>>()
    });
    assert_eq!(windows.len(), LIMIT);
    assert_eq!(windows[0].0, "1");
    unsafe {
        let mut rect = RECT::default();
        GetClientRect(windows[1].1, &mut rect).unwrap();
        let close = LPARAM(((rect.right - 12) | (15 << 16)) as isize);
        let _ = SendMessageW(windows[1].1, WM_LBUTTONUP, None, Some(close));
        assert!(!IsWindow(Some(windows[1].1)).as_bool());
        for id in [0, 2] {
            assert!(IsWindowVisible(windows[id].1).as_bool());
            DestroyWindow(windows[id].1).unwrap();
        }
    }
    show_popup(
        "main/".into(),
        "hidden".into(),
        "Test".into(),
        "Body".into(),
        true,
        || false,
        || {},
    )
    .unwrap();
    let hidden = POPUPS.with(|ps| ps.borrow().last().unwrap().hwnd);
    unsafe {
        assert!(!IsWindowVisible(hidden).as_bool());
        DestroyWindow(hidden).unwrap();
    }
    assert!(POPUPS.with(|ps| ps.borrow().is_empty()));
}
