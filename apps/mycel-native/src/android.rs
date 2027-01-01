use crate::model::{
    Action, Id,
    archive::{Job, Pick},
};
use jni::{
    JNIEnv,
    objects::{GlobalRef, JObject, JString, JValue},
};
use mycel_core::Chat;
use std::{
    cell::RefCell,
    fs::File,
    os::fd::FromRawFd,
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering},
    },
};
use tokio::sync::mpsc::UnboundedSender;

thread_local! {pub static APP:RefCell<Option<(android_activity::AndroidApp,bool)>>=const{RefCell::new(None)};}
// android-activity puts the Application in ndk_context. Permissions, pickers,
// the clipboard and foreground services need the current Activity instead.
static ACTIVITY: Mutex<Option<GlobalRef>> = Mutex::new(None);

pub fn bind_activity(app: &android_activity::AndroidApp) -> jni::errors::Result<()> {
    // SAFETY: android_main owns a live AndroidApp throughout this call.
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
    let env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    *ACTIVITY.lock().unwrap() = Some(env.new_global_ref(&activity)?);
    APP.with(|a| *a.borrow_mut() = Some((app.clone(), false)));
    Ok(())
}

pub fn unbind_activity() {
    ACTIVITY.lock().unwrap().take();
    APP.with(|a| a.borrow_mut().take());
}

pub fn with_activity<T>(
    f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let activity = ACTIVITY.lock().unwrap().clone().ok_or("Mycel закрыт")?;
    let invoke = || -> jni::errors::Result<T> {
        // SAFETY: the Android process owns the JVM. Keep the Activity reference
        // alive until the call completes, even when a worker is shutting down.
        let vm = unsafe { jni::JavaVM::from_raw(ndk_context::android_context().vm().cast()) }?;
        let mut env = vm.attach_current_thread()?;
        let result = env.with_local_frame(16, |env| f(env, activity.as_obj()));
        if result.is_err() {
            let _ = env.exception_clear();
        }
        result
    };
    invoke().map_err(|e| e.to_string())
}

static BACK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static IME_VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_imeVisible(
    _: JNIEnv,
    _: JObject,
    visible: jni::sys::jboolean,
) {
    if IME_VISIBLE.swap(visible != 0, Ordering::AcqRel) != (visible != 0) {
        repaint();
    }
}
pub fn ime_visible() -> bool {
    IME_VISIBLE.load(Ordering::Acquire)
}
static UI: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);
pub fn attach(ctx: Option<eframe::egui::Context>) {
    *UI.lock().unwrap() = ctx;
}
pub fn repaint() {
    if let Some(ctx) = UI.lock().unwrap().as_ref() {
        ctx.request_repaint();
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_back(_: JNIEnv, _: JObject) {
    BACK.store(true, Ordering::Release);
    repaint();
}
pub fn back() -> bool {
    BACK.swap(false, Ordering::AcqRel)
}
pub fn minimize() {
    let _ = with_activity(|env, activity| {
        env.call_method(activity, "backgroundWindow", "()V", &[])?;
        Ok(())
    });
}
thread_local! {static COMPOSING:RefCell<Option<zeroize::Zeroizing<String>>>=const{RefCell::new(None)};}
pub fn keyboard(ctx: &eframe::egui::Context, requested: bool) {
    let show = requested || ctx.output(|o| o.ime.is_some());
    // Android can dismiss the IME without changing the focused egui text edit.
    let reopen = show
        && !ime_visible()
        && (requested
            || (ctx.input(|i| i.pointer.any_click())
                && ctx
                    .memory(|m| m.focused())
                    .and_then(|id| ctx.read_response(id))
                    .is_some_and(|r| r.clicked() || r.contains_pointer())));
    APP.with(|a| {
        if let Some((app, active)) = &mut *a.borrow_mut() {
            if *active == show {
                if reopen {
                    app.show_soft_input(false);
                }
                return;
            }
            *active = show;
            COMPOSING.with(|v| v.borrow_mut().take());
            if show {
                reset_ime(app);
                app.show_soft_input(false)
            } else {
                reset_ime(app);
                app.hide_soft_input(false)
            }
        }
    });
}
pub fn open_video(path: &std::path::Path) -> Result<(), String> {
    open_local(
        path,
        "openVideo",
        "Нет приложения для воспроизведения видео",
    )
}
pub fn install(path: &std::path::Path) -> Result<(), String> {
    open_local(
        path,
        "installUpdate",
        "Откройте настройки установки приложений и разрешите обновление Mycel",
    )
}
fn open_local(path: &std::path::Path, action: &str, err: &str) -> Result<(), String> {
    let success = with_activity(|env, activity| {
        let file = env.new_string(path.to_string_lossy())?;
        env.call_method(
            activity,
            action,
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&file)],
        )?
        .z()
    })?;
    if success { Ok(()) } else { Err(err.into()) }
}
pub fn browser(url: &str) -> bool {
    with_activity(|env, activity| {
        let link = env.new_string(url)?;
        env.call_method(
            activity,
            "openBrowser",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&link)],
        )?
        .z()
    })
    .unwrap_or(false)
}
pub fn microphone() {
    let _ = with_activity(|env, activity| {
        env.call_method(activity, "microphone", "()V", &[])?;
        Ok(())
    });
}
pub fn microphone_status() -> i32 {
    with_activity(|env, activity| env.call_method(activity, "micStatus", "()I", &[])?.i())
        .unwrap_or(-1)
}

// Only recording workers wait. During a call playback starts immediately,
// with capture retried independently as soon as the permission arrives.
pub fn wait_microphone(stop: &std::sync::atomic::AtomicBool) -> anyhow::Result<()> {
    let start = std::time::Instant::now();
    loop {
        anyhow::ensure!(!stop.load(Ordering::Relaxed), "Запись отменена");
        match microphone_status() {
            1 => return Ok(()),
            0 if start.elapsed().as_secs() < 90 => {
                std::thread::sleep(std::time::Duration::from_millis(120))
            }
            _ => anyhow::bail!("Разрешите Mycel доступ к микрофону в настройках Android"),
        }
    }
}
pub enum PhotoTarget {
    Wallpaper(bool),
    Avatar,
}
struct Pending {
    wallpaper: Option<PhotoTarget>,
    archive: Option<Pick>,
    token: i64,
    tx: UnboundedSender<Action>,
    chat: Chat,
    save: Option<Id>,
}
static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
static NEXT: AtomicI64 = AtomicI64::new(1);
pub fn pick(tx: UnboundedSender<Action>, chat: Chat) -> Result<(), String> {
    choose(tx, chat, None, None, None)
}
pub fn save(tx: UnboundedSender<Action>, id: Id) -> Result<(), String> {
    choose(tx, None, Some(id), None, None)
}
pub fn archive(tx: UnboundedSender<Action>, pick: Pick) -> Result<(), String> {
    choose(tx, None, None, Some(pick), None)
}
pub fn pick_photo(tx: UnboundedSender<Action>, light: PhotoTarget) -> Result<(), String> {
    choose(tx, None, None, None, Some(light))
}
fn choose(
    tx: UnboundedSender<Action>,
    chat: Chat,
    save: Option<Id>,
    archive: Option<Pick>,
    wallpaper: Option<PhotoTarget>,
) -> Result<(), String> {
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut p = PENDING.lock().unwrap();
    if p.is_some() {
        return Err("Уже открыт выбор файла".into());
    }
    let multiple = save.is_none() && archive.is_none() && wallpaper.is_none();
    let name = archive.as_ref().map(Pick::filename).unwrap_or("Mycel");
    let writing = save.is_some() || archive.is_some() && !name.is_empty();
    *p = Some(Pending {
        wallpaper,
        archive,
        token,
        tx,
        chat,
        save,
    });
    drop(p);
    with_activity(|env, activity| {
        let title = env.new_string(name)?;
        env.call_method(
            activity,
            "choose",
            "(ZZJLjava/lang/String;)V",
            &[
                JValue::Bool(writing.into()),
                JValue::Bool(multiple.into()),
                JValue::Long(token),
                JValue::Object(&title),
            ],
        )?;
        Ok(())
    })
    .inspect_err(|_| {
        PENDING.lock().unwrap().take();
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_document(
    mut env: JNIEnv,
    _: JObject,
    token: i64,
    path: JString,
    fd: i32,
) {
    let file = (fd >= 0).then(|| unsafe { File::from_raw_fd(fd) });
    let Some(p) = PENDING.lock().unwrap().take_if(|p| p.token == token) else {
        return;
    };
    if let Some(pick) = p.archive {
        let job = if let Pick::Restore = pick {
            let path: String = env.get_string(&path).map(Into::into).unwrap_or_default();
            if path.is_empty() {
                Job::Cancelled
            } else {
                tempfile::TempPath::try_from_path(path)
                    .map(|p| Job::Selected(std::sync::Arc::new(p)))
                    .unwrap_or(Job::Cancelled)
            }
        } else if let Some(f) = file {
            Job::Write(pick, f)
        } else {
            Job::Cancelled
        };
        let _ = p.tx.send(Action::Records(job));
    } else if let (Some(id), Some(f)) = (p.save, file) {
        let _ = p.tx.send(Action::Export(id, f));
    } else if let Ok(path) = env.get_string(&path) {
        let s: String = path.into();
        if s.is_empty() {
            return;
        }
        if let Some(target) = p.wallpaper {
            if p.tx
                .send(match target {
                    PhotoTarget::Avatar => Action::Avatar(Some(s.clone().into())),
                    PhotoTarget::Wallpaper(light) => Action::Wallpaper(s.clone().into(), light),
                })
                .is_err()
            {
                let _ = std::fs::remove_file(s);
            }
        } else if let Ok(paths) = serde_json::from_str::<Vec<String>>(&s) {
            let mut files = Vec::new();
            for path in paths {
                if let Ok(file) = tempfile::TempPath::try_from_path(path) {
                    files.push(crate::model::attachments::Source::temporary(file));
                }
            }
            if !files.is_empty() {
                let _ = p.tx.send(Action::Picked(p.chat, files));
            }
        }
    }
}
use crate::video::Cmd;
use kessel_video::AndroidContext;
use std::sync::mpsc::SyncSender;
static VIDEO: Mutex<Option<AndroidContext>> = Mutex::new(None);
static REQUEST: Mutex<Option<(i64, SyncSender<Cmd>)>> = Mutex::new(None);
static PROJECTION: Mutex<Option<jni::objects::GlobalRef>> = Mutex::new(None);
pub fn video_context() -> AndroidContext {
    let mut slot = VIDEO.lock().unwrap();
    slot.get_or_insert_with(|| {
        let ctx = ndk_context::android_context();
        // android-activity owns these handles for the lifetime of android_main.
        unsafe { AndroidContext::new(ctx.vm(), ctx.context()) }
    })
    .clone()
}
pub fn request_clip(tx: SyncSender<Cmd>) {
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    *REQUEST.lock().unwrap() = Some((token, tx));
    if with_activity(|env, activity| {
        env.call_method(activity, "clipPermissions", "(J)V", &[JValue::Long(token)])?;
        Ok(())
    })
    .is_err()
    {
        reject_request(token);
    }
}
fn reject_request(token: i64) {
    if let Some((_, tx)) = REQUEST.lock().unwrap().take_if(|r| r.0 == token) {
        let _ = tx.try_send(Cmd::Denied);
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_cameraDenied(
    _: JNIEnv,
    _: JObject,
    token: i64,
) {
    reject_request(token)
}
pub fn request_video(screen: bool, tx: SyncSender<Cmd>) {
    let token = NEXT.fetch_add(1, Ordering::Relaxed);
    *REQUEST.lock().unwrap() = Some((token, tx));
    if with_activity(|env, activity| {
        env.call_method(
            activity,
            "video",
            "(ZJ)V",
            &[JValue::Bool(screen.into()), JValue::Long(token)],
        )?;
        Ok(())
    })
    .is_err()
    {
        reject_request(token);
    }
}
pub fn stop_projection() {
    REQUEST.lock().unwrap().take();
    let _ = with_activity(|env, activity| {
        env.call_method(activity, "stopProjection", "()V", &[])?;
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_cameraReady(
    _: JNIEnv,
    _: JObject,
    token: i64,
) {
    if let Some((_, tx)) = REQUEST.lock().unwrap().take_if(|r| r.0 == token) {
        let _ = tx.try_send(Cmd::List(false));
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_ProjectionService_ready(
    env: JNIEnv,
    _: JObject,
    token: i64,
    projection: JObject,
    width: i32,
    height: i32,
    dpi: i32,
) -> u8 {
    let Some((_, tx)) = REQUEST.lock().unwrap().take_if(|r| r.0 == token) else {
        return 0;
    };
    let Ok(global) = env.new_global_ref(projection) else {
        return 0;
    };
    let mut current = PROJECTION.lock().unwrap();
    if current.is_some() {
        return 0;
    }
    // Reference lives until the service reports onStop.
    unsafe {
        video_context().set_media_projection(
            global.as_obj().as_raw().cast(),
            width as u32,
            height as u32,
            dpi as u32,
        )
    };
    *current = Some(global);
    tx.try_send(Cmd::List(true)).is_ok().into()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_ProjectionService_stopped(_: JNIEnv, _: JObject) {
    let mut slot = PROJECTION.lock().unwrap();
    if slot.is_some() {
        video_context().media_projection_stopped();
        slot.take();
    }
}
// winit 0.30 ignores GameActivity text events. Keep the IME buffer separate
// from the actual message, with one disposable character for backspace.
fn reset_ime(app: &android_activity::AndroidApp) {
    use android_activity::input::{TextInputState, TextSpan};
    app.set_text_input_state(TextInputState {
        text: " ".into(),
        selection: TextSpan { start: 1, end: 1 },
        compose_region: None,
    });
}
pub fn text_input(ctx: &eframe::egui::Context, raw: &mut eframe::egui::RawInput) {
    use eframe::egui::{Event, ImeEvent, Key, Modifiers};
    APP.with(|a| {
        let guard = a.borrow();
        let Some((app, keyboard)) = guard.as_ref() else {
            return;
        };
        use android_activity::ndk::configuration::UiModeNight;
        use eframe::egui::Theme;
        raw.system_theme = match app.config().ui_mode_night() {
            UiModeNight::Yes => Some(Theme::Dark),
            UiModeNight::No => Some(Theme::Light),
            _ => raw.system_theme,
        };
        if !keyboard {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        let state = app.text_input_state();
        let value = state.text.strip_prefix(' ').unwrap_or(&state.text);
        if state.compose_region.is_some() {
            COMPOSING.with(|v| {
                let mut old = v.borrow_mut();
                if old.as_ref().is_some_and(|s| s.as_str() == value) {
                    return;
                }
                if old.is_none() {
                    raw.events.push(Event::Ime(ImeEvent::Enabled));
                }
                raw.events
                    .push(Event::Ime(ImeEvent::Preedit(value.to_owned())));
                *old = Some(zeroize::Zeroizing::new(value.to_owned()));
            });
            return;
        }
        if COMPOSING.with(|v| v.borrow_mut().take().is_some()) {
            raw.events
                .push(Event::Ime(ImeEvent::Commit(value.to_owned())));
            raw.events.push(Event::Ime(ImeEvent::Disabled));
            reset_ime(app);
            return;
        }
        if state.text == " " {
            return;
        }
        if state.text.is_empty() || value == "\n" {
            let key = if state.text.is_empty() {
                Key::Backspace
            } else {
                Key::Enter
            };
            // The IME reports edits rather than hardware key releases.
            for pressed in [true, false] {
                raw.events.push(Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
        } else {
            raw.events.push(Event::Text(value.to_owned()));
        }
        reset_ime(app);
    });
}
type Ongoing = (crate::model::Call, UnboundedSender<Action>);
static HANG: Mutex<Option<Ongoing>> = Mutex::new(None);
pub fn call_service(call: Option<Ongoing>) {
    let on = call.is_some();
    *HANG.lock().unwrap() = call;
    let _ = with_activity(|env, activity| {
        env.call_method(activity, "callService", "(Z)V", &[JValue::Bool(on.into())])?;
        Ok(())
    });
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_CallService_hang(_: JNIEnv, _: JObject) {
    if let Some((id, tx)) = HANG.lock().unwrap().take() {
        let _ = tx.send(Action::Hang(id));
    }
}

pub fn notification_settings() {
    let _ = with_activity(|env, activity| {
        env.call_method(activity, "notificationSettings", "()V", &[])?;
        Ok(())
    });
}
pub fn background(value: Option<bool>) -> bool {
    with_activity(|env, activity| {
        env.call_method(
            activity,
            "background",
            "(I)Z",
            &[jni::objects::JValue::Int(
                value.map(i32::from).unwrap_or(-1),
            )],
        )?
        .z()
    })
    .unwrap_or(false)
}
