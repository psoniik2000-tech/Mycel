use std::cell::{Cell, RefCell};
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, Result, w},
};

const CLASS: windows::core::PCWSTR = w!("MycelMessagePopup");

struct Popup {
    hwnd: HWND,
    title: String,
    body: String,
    open: Box<dyn FnOnce()>,
}

thread_local! {
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static POPUP: RefCell<Option<Popup>> = const { RefCell::new(None) };
}

pub(super) fn show(
    app: &AppHandle,
    space: &str,
    chat: &str,
    message: &str,
    title: &str,
    body: &str,
) {
    // A full-screen game or presentation: our topmost banner would knock it out of full screen.
    // A system toast instead; Windows holds it quietly in the notification center.
    if unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s != QUNS_ACCEPTS_NOTIFICATIONS) {
        let _ = app.notification().builder().title(title).body(body).show();
        return;
    }
    let app_handle = app.clone();
    let route = message_route(space, chat, message);
    let title = title.to_owned();
    let body = body.to_owned();
    let _ = app.run_on_main_thread(move || {
        if let Err(error) = show_popup(title, body, move || {
            super::show_main(&app_handle);
            let _ = app_handle.emit("deep-link://new-url", [route]);
        }) {
            eprintln!("Windows notification: {error}");
        }
    });
}

fn message_route(space: &str, chat: &str, message: &str) -> String {
    format!("mycel://notification?space={space}&chat={chat}&message={message}")
}

fn show_popup(title: String, body: String, open: impl FnOnce() + 'static) -> Result<()> {
    // Only the app's UI thread creates, paints and destroys this window.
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
        if let Some(previous) = POPUP.with(|popup| popup.borrow().as_ref().map(|p| p.hwnd)) {
            DestroyWindow(previous)?;
        }

        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let work = info.rcWork;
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
        POPUP.with(|popup| {
            *popup.borrow_mut() = Some(Popup {
                hwnd,
                title,
                body,
                open: Box::new(open),
            })
        });
        let width = scaled(hwnd, 340).min(work.right - work.left);
        let height = scaled(hwnd, 92);
        let margin = scaled(hwnd, 14);
        let displayed = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            (work.right - width - margin).max(work.left),
            (work.bottom - height - margin).max(work.top),
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if displayed.is_err() || SetTimer(Some(hwnd), 1, 6_000, None) == 0 {
            let error = displayed.err().unwrap_or_else(Error::from_thread);
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
    }
    Ok(())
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
                POPUP.with(|popup| {
                    if let Some(popup) = popup.borrow().as_ref().filter(|p| p.hwnd == hwnd) {
                        paint(popup);
                    }
                });
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let mut bounds = RECT::default();
                let _ = GetClientRect(hwnd, &mut bounds);
                let x = lparam.0 as i16 as i32;
                let y = (lparam.0 >> 16) as i16 as i32;
                let close = x >= bounds.right - scaled(hwnd, 36) && y < scaled(hwnd, 35);
                let target = POPUP.with(|popup| {
                    let mut popup = popup.borrow_mut();
                    if popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
                        popup.take()
                    } else {
                        None
                    }
                });
                let _ = DestroyWindow(hwnd);
                if let Some(popup) = target.filter(|_| !close) {
                    (popup.open)();
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP | WM_TIMER => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                POPUP.with(|popup| {
                    let mut popup = popup.borrow_mut();
                    if popup.as_ref().is_some_and(|p| p.hwnd == hwnd) {
                        popup.take();
                    }
                });
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn paint(popup: &Popup) {
    let hwnd = popup.hwnd;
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
        draw(&popup.title, at(33, 54, 16), 15, 600);
        draw(&popup.body, at(61, 82, 16), 14, 400);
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
        "Тестовый отправитель".into(),
        "Сообщение".into(),
        move || {
            clicked.set(true);
        },
    )
    .unwrap();
    let hwnd = POPUP.with(|popup| popup.borrow().as_ref().unwrap().hwnd);
    unsafe {
        let visible = IsWindowVisible(hwnd).as_bool();
        let activated = GetForegroundWindow() == hwnd;
        let _ = SendMessageW(hwnd, WM_LBUTTONUP, None, Some(LPARAM(10 | (60 << 16))));
        assert!(!IsWindow(Some(hwnd)).as_bool());
        assert!(visible && !activated);
    }
    assert!(opened.get());
}
