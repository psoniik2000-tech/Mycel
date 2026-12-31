//! Windows desktop integration. The tray exists only when its creation succeeded.
use anyhow::{Context as _, Result};
use eframe::egui::{Context, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::ServerOptions;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows::Win32::{
    Foundation::HWND,
    System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    UI::{
        Shell::{ITaskbarList, TaskbarList},
        WindowsAndMessaging::{IsIconic, SW_MINIMIZE, ShowWindow},
    },
};
use windows_registry::CURRENT_USER;

const STARTUP: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const ENTRY: &str = "MycelNative";
const LINK_LIMIT: u64 = 16384;

pub fn startup(enabled: bool) -> Result<()> {
    let run = CURRENT_USER.create(STARTUP)?;
    if enabled {
        run.set_string(
            ENTRY,
            format!(r#""{}" --tray"#, std::env::current_exe()?.display()),
        )?;
    } else if run.get_string(ENTRY).is_ok() {
        run.remove_value(ENTRY)?;
    }
    Ok(())
}

pub fn show(ctx: &Context) {
    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
}

fn link() -> String {
    std::env::args_os()
        .nth(1)
        .and_then(|v| v.into_string().ok())
        .filter(|s| is_link(s))
        .unwrap_or_default()
}
fn is_link(s: &str) -> bool {
    s.len() <= LINK_LIMIT as usize
        && !s.chars().any(char::is_control)
        && ["mycel://contact/", "mycel://join/", "mycel://device/"]
            .iter()
            .any(|k| s.starts_with(k))
}
fn pipe(root: &Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    root.hash(&mut hasher);
    format!(r"\\.\pipe\MycelNative-{:016x}", hasher.finish())
}

/// A second launch wakes the running client without opening a second copy of its database.
pub fn activate(root: &Path) -> Result<()> {
    let name = pipe(root);
    for _ in 0..30 {
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&name) {
            f.write_all(link().as_bytes())?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    anyhow::bail!("Mycel уже открыт")
}

enum Event {
    Show,
    Exit,
    Invite(String),
}
pub struct Shell {
    window: Option<HWND>,
    removed_tab: Option<ITaskbarList>,
    tray: Option<TrayIcon>,
    commands: Receiver<Event>,
    pub startup: bool,
    pub quitting: bool,
    start_hidden: bool,
}
impl Shell {
    pub fn attach(cc: &eframe::CreationContext<'_>, root: &Path) -> Self {
        let window = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(w)) => Some(HWND(w.hwnd.get() as _)),
            _ => None,
        };
        let (tx, commands) = mpsc::channel();
        let wake = cc.egui_ctx.clone();
        let send = move |ev| {
            let _ = tx.send(ev);
            wake.request_repaint();
        };
        let invite = link();
        if !invite.is_empty() {
            send(Event::Invite(invite));
        }
        let tray = make_tray().ok();
        if tray.is_some() {
            let left_click = send.clone();
            TrayIconEvent::set_event_handler(Some(move |ev| {
                if matches!(
                    ev,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    left_click(Event::Show)
                }
            }));
            let menu = send.clone();
            MenuEvent::set_event_handler(Some(move |ev: MenuEvent| {
                menu(if ev.id == "quit" {
                    Event::Exit
                } else {
                    Event::Show
                })
            }));
        }
        let name = pipe(root);
        tokio::spawn(async move {
            let Ok(mut server) = ServerOptions::new()
                .first_pipe_instance(true)
                .reject_remote_clients(true)
                .create(name)
            else {
                return;
            };
            while server.connect().await.is_ok() {
                let mut input = String::new();
                let mut reader = (&mut server).take(LINK_LIMIT + 1);
                if let Ok(Ok(_)) =
                    tokio::time::timeout(Duration::from_secs(2), reader.read_to_string(&mut input))
                        .await
                {
                    if input.is_empty() {
                        send(Event::Show)
                    } else if is_link(&input) {
                        send(Event::Invite(input))
                    }
                }
                if server.disconnect().is_err() {
                    break;
                }
            }
        });
        Self {
            window,
            removed_tab: None,
            tray,
            commands,
            startup: CURRENT_USER
                .open(STARTUP)
                .and_then(|v| v.get_string(ENTRY))
                .is_ok(),
            quitting: false,
            start_hidden: std::env::args_os().nth(1).is_some_and(|s| s == "--tray"),
        }
    }

    pub fn has_tray(&self) -> bool {
        self.tray.is_some()
    }

    pub fn poll(&mut self, ctx: &Context) -> Option<String> {
        // Hidden windows stop receiving winit redraws: eframe spins in Poll
        // and never handles tray clicks or second launches. Minimize instead.
        // This is the owning eframe thread, for the lifetime of the root HWND.
        if let Some(window) = self.window
            && self.removed_tab.is_some()
            && !unsafe { IsIconic(window) }.as_bool()
            && let Some(taskbar) = self.removed_tab.take()
        {
            let _ = unsafe { taskbar.AddTab(window) };
        }
        if self.has_tray()
            && !self.quitting
            && (self.start_hidden || ctx.input(|i| i.viewport().close_requested()))
        {
            self.start_hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if let Some(window) = self.window {
                unsafe {
                    let _ = ShowWindow(window, SW_MINIMIZE);
                    if let Ok(taskbar) = CoCreateInstance::<_, ITaskbarList>(
                        &TaskbarList,
                        None,
                        CLSCTX_INPROC_SERVER,
                    ) && taskbar.HrInit().is_ok()
                        && taskbar.DeleteTab(window).is_ok()
                    {
                        self.removed_tab = Some(taskbar);
                    }
                }
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        }
        for event in self.commands.try_iter() {
            match event {
                Event::Show => show(ctx),
                Event::Exit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                Event::Invite(v) => {
                    show(ctx);
                    return Some(v);
                }
            }
        }
        None
    }
}
fn make_tray() -> Result<TrayIcon> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../mycel-app/src-tauri/icons/32x32.png"
    ))
    .context("Значок Mycel")?;
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("show", "Открыть Mycel", true, None))?;
    menu.append(&MenuItem::with_id("quit", "Выход", true, None))?;
    Ok(TrayIconBuilder::new()
        .with_tooltip("Mycel")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_icon(Icon::from_rgba(icon.rgba, icon.width, icon.height)?)
        .build()?)
}
