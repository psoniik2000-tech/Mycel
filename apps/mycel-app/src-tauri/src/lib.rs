//! Tauri shell: thin commands over mycel-core; new events go to the UI as `message`.

use mycel_core::mycel_proto::{BlobRef, CallAction, Event, EventBody, EventId, MediaKind, Preview};
use mycel_core::{Chat, Node, Opts, Privacy, edits_and_pins, media, reactions};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};
#[cfg(not(any(windows, target_os = "android")))]
use tauri_plugin_notification::NotificationExt;

#[cfg(any(windows, test))]
mod desktop_alert;
mod directory;
mod session;
mod spaces;
mod stt;
mod update;
mod vault;
#[cfg(windows)]
mod video_win;
mod web;
#[cfg(windows)]
mod windows_notifications;

type R<T> = Result<T, String>;

type ClosingTasks = Mutex<Vec<(String, tauri::async_runtime::JoinHandle<()>)>>;

/// The open space: one node at a time, swapped without restarting the app. The second slot keeps
/// the space left during a call open in the background until that call ends. The third holds nodes
/// still closing (iroh waits for peers to ack the close, up to ~3 s): a switch does not wait for them.
#[derive(Default, Clone)]
struct App(
    Arc<Mutex<Option<Open>>>,
    Arc<Mutex<Option<Open>>>,
    Arc<ClosingTasks>,
);

struct Open {
    node: Arc<Node>,
    id: String,
    /// Kept to turn "remember" on later and to check the old one on change.
    password: String,
    /// This device is an anchor: its relay's public URL.
    anchor: Option<String>,
    n0: bool,
    relays: Vec<String>,
    mailbox: Option<String>,
    /// «Скрывать IP через Tor» was on when it opened.
    tor: bool,
}

/// The anchor's relay server. Lives apart from the open space: a reopen (settings change, space
/// switch) no longer stops and rebinds it — a rebind racing the old server's shutdown failed
/// with "address in use" and took anchor mode down. Restarted whenever it stops.
#[cfg(not(target_os = "android"))]
struct Relay {
    url: String,
    /// The server is listening right now.
    up: Arc<AtomicBool>,
    /// The router opened the port (UPnP).
    mapped: Arc<AtomicBool>,
    task: tauri::async_runtime::JoinHandle<()>,
}

#[cfg(not(target_os = "android"))]
impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(not(target_os = "android"))]
static RELAY: Mutex<Option<Relay>> = Mutex::new(None);

/// The old relay's port being unmapped in the background: a relay started meanwhile on the same
/// port waits for it, or the late removal would drop the new mapping.
#[cfg(not(target_os = "android"))]
static UNMAP: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);

/// Starts the anchor's relay at `url` (kept if it already runs there); returns whether the
/// router opened the port.
#[cfg(not(target_os = "android"))]
async fn start_relay(url: &str, root: &std::path::Path) -> bool {
    if let Some(r) = RELAY.lock().unwrap().as_ref().filter(|r| r.url == url) {
        return r.mapped.load(Ordering::Relaxed);
    }
    drop(RELAY.lock().unwrap().take());
    let unmap = UNMAP.lock().unwrap().take();
    if let Some(t) = unmap {
        let _ = t.await;
    }
    let port = port_of(url);
    let mapped = Arc::new(AtomicBool::new(upnp(port, true).await.is_ok()));
    let up = Arc::new(AtomicBool::new(false));
    let task = tauri::async_runtime::spawn(keep_relay(
        url.to_string(),
        root.to_path_buf(),
        up.clone(),
        mapped.clone(),
    ));
    // Briefly, so the node finds its relay up; if the port is busy it keeps retrying.
    for _ in 0..30 {
        if up.load(Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let m = mapped.load(Ordering::Relaxed);
    *RELAY.lock().unwrap() = Some(Relay {
        url: url.to_string(),
        up,
        mapped,
        task,
    });
    m
}

/// Runs the relay, restarting it 3 s after it stops or fails to start; renews the UPnP lease
/// (7 days where a permanent one is refused) every 6 h.
#[cfg(not(target_os = "android"))]
async fn keep_relay(
    url: String,
    root: std::path::PathBuf,
    up: Arc<AtomicBool>,
    mapped: Arc<AtomicBool>,
) {
    const RENEW: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
    let mut renew = tokio::time::interval_at(tokio::time::Instant::now() + RENEW, RENEW);
    loop {
        match mycel_core::spawn_anchor(&url, &root).await {
            Ok(mut s) => {
                up.store(true, Ordering::Relaxed);
                // HTTPS twin for members whose provider blocks the plain port; 443 may be taken or not forwarded.
                if let Err(e) = s.serve_tls(443).await {
                    eprintln!("mycel: anchor relay over TLS on 443 is off: {e:#}");
                }
                let stopped = loop {
                    let r = tokio::select! {
                        r = s.join() => Some(r),
                        _ = renew.tick() => None,
                    };
                    match r {
                        Some(r) => break r,
                        None => {
                            let ok = upnp(port_of(&url), true).await.is_ok();
                            mapped.store(ok, Ordering::Relaxed);
                        }
                    }
                };
                eprintln!("mycel: anchor relay stopped ({stopped:?}), restarting");
                up.store(false, Ordering::Relaxed);
            }
            Err(e) => eprintln!("mycel: anchor relay did not start: {e:#}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

impl App {
    // A recreated Activity gets a new handle, not a new owner of the database.
    #[cfg(target_os = "android")]
    fn process() -> Self {
        static STATE: std::sync::LazyLock<App> = std::sync::LazyLock::new(App::default);
        STATE.clone()
    }

    #[cfg(not(target_os = "android"))]
    fn process() -> Self {
        Self::default()
    }

    fn node_for(&self, id: &str) -> Option<Arc<Node>> {
        [&self.0, &self.1].into_iter().find_map(|slot| {
            slot.lock()
                .unwrap()
                .as_ref()
                .filter(|o| o.id == id)
                .map(|o| o.node.clone())
        })
    }

    fn node(&self) -> R<Arc<Node>> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|o| o.node.clone())
            .ok_or_else(|| "locked".into())
    }

    /// The open node and its space id.
    fn open(&self) -> R<(Arc<Node>, String)> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|o| (o.node.clone(), o.id.clone()))
            .ok_or_else(|| "locked".into())
    }

    fn is_open(&self, id: &str) -> bool {
        self.0.lock().unwrap().as_ref().is_some_and(|o| o.id == id)
    }

    fn node_in(&self, id: &str) -> R<Arc<Node>> {
        let (node, current) = self.open()?;
        if current == id {
            Ok(node)
        } else {
            Err("session retired".into())
        }
    }

    /// Closes the open node, if any; one in a call moves to the background slot instead.
    async fn close(&self) {
        let Some(o) = self.0.lock().unwrap().take() else {
            return;
        };
        let o = match o.node.call_id() {
            Some(_) => match self.1.lock().unwrap().replace(o) {
                Some(old) => old,
                None => return,
            },
            None => o,
        };
        let _ = o.node.call_end();
        let task = tauri::async_runtime::spawn(async move { o.node.close().await });
        let mut closing = self.2.lock().unwrap();
        closing.retain(|(_, t)| !t.inner().is_finished());
        closing.push((o.id, task));
    }

    /// Waits until space `id`'s node, if closing, has let go of its folder (blob database lock).
    async fn settled(&self, id: &str) {
        let tasks: Vec<_> = {
            let mut closing = self.2.lock().unwrap();
            let (mine, rest) = std::mem::take(&mut *closing)
                .into_iter()
                .partition(|(i, _)| i == id);
            *closing = rest;
            mine
        };
        for (_, t) in tasks {
            let _ = t.await;
        }
    }

    /// The node holding the call: the background one, else the open one.
    fn call_node(&self) -> R<Arc<Node>> {
        match self.1.lock().unwrap().as_ref() {
            Some(o) => Ok(o.node.clone()),
            None => self.node(),
        }
    }

    /// Ends the background call and closes its node.
    async fn end_bg(&self) {
        let bg = self.1.lock().unwrap().take();
        if let Some(o) = bg {
            let _ = o.node.call_end();
            o.node.close().await;
        }
    }
}

/// The window is on screen (the UI reports `visibilitychange`); hidden → system notifications.
struct Visible(AtomicBool);

/// The window was shown or hidden: notifications and our presence follow.
/// On a PC a shown window is not presence by itself (`set_present` says when it is used).
fn shown(app: &AppHandle, v: bool) {
    app.state::<Visible>().0.store(v, Ordering::Relaxed);
    if cfg!(target_os = "android") || !v {
        present(app, v);
    }
}

fn present(app: &AppHandle, v: bool) {
    if let Ok(n) = app.state::<App>().node() {
        tauri::async_runtime::spawn(async move { n.set_active(v) });
    }
}

/// PC: the window is in front and used (the UI watches focus and input).
#[tauri::command]
fn set_present(app: AppHandle, v: bool) {
    present(&app, v && app.state::<Visible>().0.load(Ordering::Relaxed));
}

fn notification_media(kind: MediaKind, caption: Option<&str>) -> String {
    let label = match kind {
        MediaKind::File => "📎 Файл",
        MediaKind::Photo => "📷 Фото",
        MediaKind::Video => "🎬 Видео",
        MediaKind::Voice => "🎤 Голосовое сообщение",
        MediaKind::VideoNote => "📹 Видеосообщение",
    };
    match caption.filter(|c| !c.trim().is_empty()) {
        Some(c) => format!("{label} · {c}"),
        None => label.into(),
    }
}

#[test]
fn notification_distinguishes_media_and_keeps_caption() {
    assert_eq!(
        notification_media(MediaKind::Voice, None),
        "🎤 Голосовое сообщение"
    );
    assert_eq!(
        notification_media(MediaKind::Photo, Some("Кот")),
        "📷 Фото · Кот"
    );
    assert_eq!(notification_media(MediaKind::Video, Some("  ")), "🎬 Видео");
    assert_eq!(
        notification_media(MediaKind::VideoNote, None),
        "📹 Видеосообщение"
    );
    assert_eq!(notification_media(MediaKind::File, None), "📎 Файл");
}

/// The system notification for a new event from someone else: (title, body).
fn note(n: &Node, ev: &Event, chat: &Chat) -> Option<(String, String)> {
    if n.account_of(&ev.author_device) == n.account() {
        return None;
    }
    let mut who = name_of(n, &ev.author_device);
    let text = match ev.body.msg() {
        EventBody::Call {
            action: CallAction::Offer { .. } | CallAction::Invite { .. },
            ..
        } => return Some((who, "Входящий звонок".into())),
        EventBody::Text { text, .. } if ev.body.sticker().is_some() => format!("{text} Стикер"),
        EventBody::Text { text, .. } => text.clone(),
        EventBody::Media { kind, caption, .. } => notification_media(*kind, caption.as_deref()),
        EventBody::Poll { question, .. } => format!("📊 {question}"),
        _ => return None,
    };
    if chat.is_none() {
        who += " · Общий чат";
    }
    Some((who, text))
}

fn is_call_offer(ev: &Event) -> bool {
    matches!(
        ev.body,
        EventBody::Call {
            action: CallAction::Offer { .. } | CallAction::Invite { .. },
            ..
        }
    )
}

fn fresh_call(ev: &Event) -> bool {
    std::time::UNIX_EPOCH
        .elapsed()
        .is_ok_and(|now| now.as_millis().saturating_sub(u128::from(ev.timestamp_ms)) < 180_000)
}

/// `space`, `chat`: Android groups a chat's messages and adds Reply / Read buttons (Push.kt).
fn notify(app: &AppHandle, space: &str, chat: &str, ev: &Event, title: String, body: String) {
    // Windows also checks native focus on its UI thread; other platforms keep per-chat suppression.
    #[cfg(all(desktop, not(windows)))]
    if *app.state::<OpenChat>().0.lock().unwrap() == format!("{space}/{chat}")
        && app
            .get_webview_window("main")
            .is_some_and(|w| w.is_focused().unwrap_or(false))
    {
        return;
    }
    // Android's background path is entirely native. While in Mycel a different
    // conversation gets one in-app card and a channel-aware tone, not two alerts.
    #[cfg(target_os = "android")]
    if !is_call_offer(ev) && can_auto_read(app) {
        if *app.state::<OpenChat>().0.lock().unwrap() == format!("{space}/{chat}") {
            return;
        }
        let allowed = vault::with_class("org.mycel.app.NotificationSettings", |env, class, ctx| {
            env.call_static_method(
                class,
                "foregroundMessage",
                "(Landroid/content/Context;)Z",
                &[jni::objects::JValue::Object(ctx)],
            )?
            .z()
        })
        .unwrap_or(false);
        if allowed {
            let _ = app.emit("message-alert", serde_json::json!({
                "space": space, "chat": chat, "message": hex(&ev.id), "title": title, "body": body,
            }));
        }
        return;
    }
    #[cfg(windows)]
    windows_notifications::show(app, space, chat, &hex(&ev.id), &title, &body);
    #[cfg(not(any(windows, target_os = "android")))]
    {
        let _ = (space, chat, ev);
        #[cfg(target_os = "macos")]
        let sound = "Ping";
        #[cfg(not(target_os = "macos"))]
        let sound = "message-new-instant";
        let _ = app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .sound(sound)
            .show();
    }
    #[cfg(target_os = "android")]
    let _ = (
        app,
        vault::with_class("org.mycel.app.Push", |env, class, ctx| {
            use jni::objects::{JObject, JValue};
            let id = event_notification_id(ev);
            let s = [space, chat, &id, &title, &body]
                .map(|t| env.new_string(t).map(JObject::from))
                .into_iter()
                .collect::<jni::errors::Result<Vec<_>>>()?;
            env.call_static_method(
            class,
            "show",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&s[0]),
                JValue::Object(&s[1]),
                JValue::Object(&s[2]),
                JValue::Object(&s[3]),
                JValue::Object(&s[4]),
            ],
        )?;
            Ok(())
        }),
    );
}

#[cfg(target_os = "android")]
fn event_notification_id(ev: &Event) -> String {
    if is_call_offer(ev) {
        String::new()
    } else {
        hex(&ev.id)
    }
}

#[cfg(any(windows, target_os = "android"))]
fn removed_notification(node: &Node, ev: &Event) -> Option<String> {
    match &ev.body {
        EventBody::Delete { target } if node.event_removed(target).unwrap_or(false) => {
            Some(hex(target))
        }
        _ => None,
    }
}

#[cfg(target_os = "android")]
fn remove_notification(space: &str, message: &str) {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let space = JObject::from(env.new_string(space)?);
        let message = JObject::from(env.new_string(message)?);
        env.call_static_method(
            class,
            "removeMessage",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&space),
                JValue::Object(&message),
            ],
        )?;
        Ok(())
    });
}

#[cfg(target_os = "android")]
fn clear_chat_notifications(space: &str, chat: &str) {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let space = JObject::from(env.new_string(space)?);
        let chat = JObject::from(env.new_string(chat)?);
        env.call_static_method(
            class,
            "clearChat",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&space),
                JValue::Object(&chat),
            ],
        )?;
        Ok(())
    });
}

/// Set at startup: `Push.wake` (JNI) has no other way to reach the app.
#[cfg(target_os = "android")]
static APP: Mutex<Option<AppHandle>> = Mutex::new(None);

#[cfg(target_os = "android")]
fn android_app() -> Option<AppHandle> {
    APP.lock().unwrap().clone()
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_activityVisibilityChanged(
    _env: jni::JNIEnv<'_>,
    _cls: jni::objects::JClass<'_>,
    visible: jni::sys::jboolean,
) {
    if let Some(app) = android_app() {
        shown(&app, visible != 0);
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_ComposerIme_visibilityChanged(
    _env: jni::JNIEnv<'_>,
    _cls: jni::objects::JClass<'_>,
    visible: jni::sys::jboolean,
) {
    if let Some(app) = android_app() {
        let _ = app.emit("composer-ime", visible != 0);
    }
}

/// A push came (Push.kt). A space open in this process pulls now: it shows the message itself and
/// confirms delivery. 0 → no node here, 1 → sync finished, 2 → retry after timeout.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
#[allow(non_snake_case)]
extern "C" fn Java_org_mycel_app_Push_wake(
    _env: *mut std::ffi::c_void,
    _cls: *mut std::ffi::c_void,
) -> i32 {
    let Some(n) = App::process().node().ok() else {
        return 0;
    };
    match tauri::async_runtime::block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(12), n.sync_now()).await
    }) {
        Ok(true) => 1,
        Ok(false) | Err(_) => 2,
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_tokenChanged(
    mut env: jni::JNIEnv<'_>,
    _cls: jni::objects::JClass<'_>,
    token: jni::objects::JString<'_>,
) {
    if let Some(n) = App::process().node().ok()
        && let Ok(t) = env.get_string(&token)
    {
        n.set_push_token(String::from(t));
        tauri::async_runtime::spawn(async move { n.sync_now().await });
    }
}

/// A push came and no node lives in this process (Push.kt): opens the last space with its remembered
/// password, pulls the mailbox (which sends the Delivered receipts) and closes. Returns space, chat,
/// message id, title, body for Push.kt. Empty title and body remove that message's notification.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_pull<'l>(
    mut env: jni::JNIEnv<'l>,
    _cls: jni::objects::JClass<'l>,
    ctx: jni::objects::JObject<'l>,
    root: jni::objects::JString<'l>,
    cache: jni::objects::JString<'l>,
) -> jni::sys::jboolean {
    let res = (|| {
        use jni::objects::JValue;
        let root = PathBuf::from(String::from(env.get_string(&root).ok()?));
        let cache = String::from(env.get_string(&cache).ok()?);
        tmpdir(cache);
        // wake() and pull() are separate JNI calls. The UI may have opened,
        // switched or closed a space between them. Re-check under the gate.
        let (_owner, interrupt) = session::ACCESS.worker()?;
        let state = App::process();
        let list = spaces::List::load(&root).ok()?;
        let id = list.last.clone()?;
        list.space(&id)?;
        if let Some(live) = state.node_for(&id) {
            return Some(tauri::async_runtime::block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(8), live.sync_now())
                    .await
                    .unwrap_or(false)
            }));
        }
        tauri::async_runtime::block_on(state.settled(&id));
        let pw = vault::load_in(&mut env, &root, &id)?;
        Some(tauri::async_runtime::block_on(pull(
            &root,
            &id,
            &pw,
            &list,
            interrupt,
            |chat, message, title, text| {
                let result = env.with_local_frame(8, |env| {
                let space = env.new_string(&id)?;
                let chat = env.new_string(chat)?;
                let message = env.new_string(message)?;
                let title = env.new_string(title)?;
                let text = env.new_string(text)?;
                env.call_static_method(
                    "org/mycel/app/Push",
                    "reportPulled",
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
                    &[JValue::Object(&ctx), JValue::Object(&space), JValue::Object(&chat),
                      JValue::Object(&message), JValue::Object(&title), JValue::Object(&text)],
                )?;
                Ok::<_, jni::errors::Error>(())
            });
                if result.is_err() {
                    let _ = env.exception_clear();
                }
                result.is_ok()
            },
        )))
    })();
    if res.is_none() {
        let _ = env.exception_clear();
    }
    u8::from(res.unwrap_or(false))
}

#[cfg(target_os = "android")]
fn tmpdir(cache: String) {
    if std::env::var_os("TMPDIR").is_none() {
        // SAFETY: as in `run`: core reads it only once a node is open.
        unsafe { std::env::set_var("TMPDIR", cache) };
    }
}

/// A space opened without UI (a push or a notification button with no node in this process).
#[cfg(target_os = "android")]
async fn open_bg(
    root: &Path,
    id: &str,
    pw: &str,
    list: &spaces::List,
    end: tokio::time::Instant,
) -> Option<(Arc<Node>, tokio::sync::mpsc::Receiver<Event>)> {
    let opts = Opts {
        n0: list.n0,
        extra_relays: list.relays.clone(),
        mailbox: list.mailbox.clone(),
        tor: tor_dir(root),
        ..Default::default()
    };
    let (node, rx) = tokio::time::timeout_at(end, Node::open(&spaces::dir(root, id), pw, &opts))
        .await
        .ok()?
        .ok()?;
    if let Ok(t) = std::fs::read_to_string(root.join("push_token")) {
        node.set_push_token(t.trim().to_string());
    }
    node.set_push_notify(root.join("push_notify").exists());
    Some((node, rx))
}

/// A bounded mailbox pull for Android's background worker. Report events as they arrive.
#[cfg(target_os = "android")]
async fn pull(
    root: &Path,
    id: &str,
    pw: &str,
    list: &spaces::List,
    mut interrupt: tokio::sync::watch::Receiver<()>,
    mut report: impl FnMut(&str, &str, &str, &str) -> bool,
) -> bool {
    use tokio::time::{Duration, Instant, sleep_until};
    let end = Instant::now() + Duration::from_secs(8);
    let Some((node, mut rx)) = open_bg(root, id, pw, list, end).await else {
        return false;
    };
    let mut notified = false;
    // Something of a muted chat came: no content-free notice for it either.
    let mut muted = false;
    let done = {
        let sync = node.sync_now();
        let quiet = sleep_until(end);
        tokio::pin!(sync, quiet);
        let mut polled = None;
        loop {
            tokio::select! {
                // Drain events while mailboxes are checked. A slow mirror can use the entire
                // deadline even though a fast one already delivered and stored the message.
                result = &mut sync, if polled.is_none() => {
                    polled = Some(result);
                    quiet.as_mut().reset(end.min(Instant::now() + Duration::from_secs(2)));
                }
                Some(ev) = rx.recv() => {
                    if let Some(message) = removed_notification(&node, &ev) {
                        notified |= report("", &message, "", "");
                        continue;
                    }
                    let Ok((chat, _)) = node.event(&ev.id) else {
                        continue;
                    };
                    if is_call_offer(&ev) && (!fresh_call(&ev) || node.call_busy().await) {
                        continue;
                    }
                    if let Some((title, body)) = note(&node, &ev, &chat) {
                        if spaces::List::arrived(root, id, &chat_id(&chat)) && !node.mentions_me(&ev)
                        {
                            muted = true;
                        } else {
                            notified |= report(&chat_id(&chat), &event_notification_id(&ev), &title, &body);
                        }
                    }
                }
                _ = interrupt.changed() => break,
                _ = &mut quiet => break,
            }
        }
        polled.unwrap_or(false)
    };
    node.close().await;
    done || muted || notified
}

/// A notification's Reply (`text`) or Read (`text` null) button (Push.kt): through the node open in
/// this process, else the space is opened without UI as in `Push_pull`, given a moment to post, closed.
/// 0 → it failed.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_mycel_app_Push_act<'l>(
    mut env: jni::JNIEnv<'l>,
    _cls: jni::objects::JClass<'l>,
    root: jni::objects::JString<'l>,
    cache: jni::objects::JString<'l>,
    space: jni::objects::JString<'l>,
    chat: jni::objects::JString<'l>,
    message: jni::objects::JString<'l>,
    text: jni::objects::JString<'l>,
) -> u8 {
    use tokio::time::{Duration, Instant, sleep, timeout_at};
    let res = (|| {
        let mut get = |s: &jni::objects::JString| env.get_string(s).ok().map(String::from);
        let (root, cache, space, chat, message) = (
            get(&root)?,
            get(&cache)?,
            get(&space)?,
            get(&chat)?,
            get(&message)?,
        );
        let text = if text.is_null() {
            None
        } else {
            Some(get(&text)?)
        };
        let act = |n: &Node| {
            let c = chat_of(n, &chat).ok()?;
            match &text {
                Some(t) => {
                    let id = unhex(&message).ok()?;
                    let (event_chat, ev) = n.event(&id).ok()?;
                    if event_chat != c
                        || !matches!(
                            ev.body.msg(),
                            EventBody::Text { .. }
                                | EventBody::Media { .. }
                                | EventBody::Poll { .. }
                        )
                    {
                        return None;
                    }
                    n.send_text(&c, t, Some(id)).map(|_| ())
                }
                None => n.mark_read(&c),
            }
            .ok()
        };
        // Sending posts to the mailbox with tokio::spawn: run inside the runtime.
        let (_owner, _interrupt) = session::ACCESS.worker()?;
        let state = App::process();
        if let Some(n) = state.node_for(&space) {
            return tauri::async_runtime::block_on(async { act(&n) });
        }
        tmpdir(cache);
        let root = PathBuf::from(root);
        let list = spaces::List::load(&root).ok()?;
        list.space(&space)?;
        tauri::async_runtime::block_on(state.settled(&space));
        let pw = vault::load_in(&mut env, &root, &space)?;
        tauri::async_runtime::block_on(async {
            // The BroadcastReceiver must finish quickly even when the mailbox is slow.
            let end = Instant::now() + Duration::from_secs(6);
            let (node, _rx) = open_bg(&root, &space, &pw, &list, end).await?;
            if text.is_none() {
                let sync_end = end.min(Instant::now() + Duration::from_secs(2));
                let _ = timeout_at(sync_end, node.sync_now()).await;
            }
            let r = act(&node);
            // Peers online get it at once; the mailbox post runs in the background.
            sleep(Duration::from_secs(2)).await;
            node.close().await;
            r
        })
    })();
    if res.is_none() {
        let _ = env.exception_clear();
    }
    res.is_some() as u8
}

#[derive(Serialize, Clone)]
struct Msg {
    id: String,
    author: String,
    #[serde(rename = "authorName")]
    author_name: Option<String>,
    mine: bool,
    text: String,
    /// The sticker's id (`<set>/<name>`); `text` is then its emoji.
    sticker: Option<String>,
    ts: u64,
    /// Own messages: 0 ⏱, 1 ✓, 2 ✓✓ (§7.4).
    status: u8,
    /// Separate from the read ticks. Omitted when receipts are private or not applicable.
    #[serde(rename = "voicePlayed", skip_serializing_if = "Option::is_none")]
    voice_played: Option<bool>,
    media: Option<Media>,
    call: Option<CallView>,
    reply: Option<Reply>,
    edited: bool,
    pinned: bool,
    /// (emoji, short ids of who set it).
    reactions: Vec<(String, Vec<String>)>,
    /// Disappears this many seconds after `ts` (0 = never).
    ttl: u32,
    /// «Переслано от …»: the original author's name.
    fwd: Option<String>,
    /// A service line: `text` follows the author's name («включил(а) автоудаление: 1 день»).
    service: bool,
    /// The link preview the sender attached.
    link: Option<LinkView>,
    poll: Option<PollView>,
}

#[derive(Serialize, Clone)]
struct PollView {
    options: Vec<String>,
    multi: bool,
    anonymous: bool,
    closed: bool,
    /// Votes per option.
    counts: Vec<usize>,
    /// Own choices.
    mine: Vec<u8>,
    /// Short ids of who chose each option (empty when anonymous).
    voters: Vec<Vec<String>>,
    /// How many voted.
    total: usize,
}

#[derive(Serialize, Clone)]
struct LinkView {
    url: String,
    title: String,
    desc: String,
    /// A small WebP.
    image: Option<Vec<u8>>,
}

/// The quoted message above a reply.
#[derive(Serialize, Clone)]
struct Reply {
    id: String,
    author: String,
    text: String,
}

/// What a history says about its messages beyond their own events.
struct Ctx<'a> {
    calls: HashMap<String, CallView>,
    edits: HashMap<EventId, String>,
    pins: Vec<EventId>,
    reactions: HashMap<EventId, mycel_core::Reactions>,
    links: HashMap<EventId, mycel_core::LinkPreview>,
    polls: HashMap<EventId, mycel_core::PollState>,
    by_id: HashMap<EventId, &'a Event>,
    profiles: &'a HashMap<[u8; 32], mycel_core::Profile>,
}

impl<'a> Ctx<'a> {
    fn new(
        n: &Node,
        hist: &'a [Event],
        chat: &str,
        profiles: &'a HashMap<[u8; 32], mycel_core::Profile>,
    ) -> Self {
        let (edits, pins) = edits_and_pins(hist, |d| n.account_of(d));
        Ctx {
            calls: calls(n, hist, chat),
            edits,
            pins,
            reactions: reactions(hist, |d| n.account_of(d)),
            links: mycel_core::links(hist),
            polls: mycel_core::polls(hist),
            by_id: hist.iter().map(|e| (e.id, e)).collect(),
            profiles,
        }
    }

    /// Text (or caption) after edits.
    fn text(&self, ev: &Event) -> String {
        if let Some(t) = self.edits.get(&ev.id) {
            return t.clone();
        }
        match ev.body.msg() {
            EventBody::Text { text, .. } => text.clone(),
            EventBody::Media { caption, .. } => caption.clone().unwrap_or_default(),
            EventBody::Poll { question, .. } => format!("📊 {question}"),
            _ => String::new(),
        }
    }
}

/// A call as the chat feed and the Calls tab show it (built from its Call events).
#[derive(Serialize, Clone)]
struct CallView {
    id: String,
    #[serde(skip)]
    event_id: [u8; 32],
    video: bool,
    /// The offerer.
    author: String,
    /// "" = the space chat (group call), else the 1:1 partner.
    chat: String,
    mine: bool,
    ts: u64,
    /// From the first answer to the last hang-up.
    duration_ms: Option<u64>,
    /// Nobody answered.
    missed: bool,
    /// Someone is still in it.
    active: bool,
}

/// `call` event for the UI: one Call event from someone else.
#[derive(Serialize, Clone)]
struct CallSignal {
    id: String,
    space: String,
    /// offer | accept | reject | end
    action: &'static str,
    video: bool,
    own: bool,
    ring: bool,
    author: String,
    name: String,
    /// The author's device (short id), as call frames name it.
    device: String,
    chat: String,
    ts: u64,
}

/// `typing` event for the UI: someone is typing (`voice`: recording) in `chat`.
#[derive(Serialize, Clone)]
struct TypingSignal {
    space: String,
    chat: String,
    author: String,
    voice: bool,
    /// Their message arrived: the indicator goes out at once.
    done: bool,
}

#[derive(Serialize, Clone)]
struct Media {
    /// file | photo | video | voice | videonote
    kind: &'static str,
    name: Option<String>,
    mime: String,
    size: u64,
    blurhash: Option<String>,
    /// 64 levels 0..255 (voice).
    wave: Option<Vec<u8>>,
    duration_ms: Option<u32>,
    dims: Option<(u32, u32)>,
    /// Shared by the media of one album.
    album: Option<String>,
    /// The decrypted file, once downloaded.
    path: Option<String>,
}

#[derive(Serialize)]
struct Status {
    generation: u64,
    spaces: Vec<SpaceRow>,
    last: Option<String>,
    /// The open space, if any.
    current: Option<String>,
    /// Its data folder.
    dir: String,
    in_space: bool,
}

#[derive(Serialize)]
struct SpaceRow {
    id: String,
    name: String,
    /// The password is in the OS keystore: opens without asking.
    remembered: bool,
    #[serde(rename = "archiveOnly")]
    archive_only: bool,
    #[serde(rename = "profileOwner")]
    profile_owner: Option<String>,
}

#[derive(Serialize)]
struct Member {
    id: String,
    me: bool,
    admin: bool,
    /// The space creator: names the other admins.
    owner: bool,
    /// From the member's profile; None until they set one.
    name: Option<String>,
    avatar: String,
    #[serde(rename = "photoRevision")]
    photo_revision: Option<String>,
    color: Option<u8>,
    /// "direct" / "relay" / None (no connection right now).
    link: Option<&'static str>,
    /// In the app right now, as far as the privacy settings of both sides allow.
    online: bool,
    /// Unix ms they were last active; only roughly right when `hidden`.
    seen: Option<u64>,
    hidden: bool,
    /// Removed from «Люди» on this device; still named in chats.
    removed: bool,
}

/// A row of the chat list.
#[derive(Serialize)]
struct ChatRow {
    /// "" = the space chat, else the partner's short id.
    id: String,
    name: Option<String>,
    #[serde(rename = "readOnly")]
    read_only: bool,
    last: Option<Msg>,
    unread: usize,
    /// No notifications on this device.
    muted: bool,
    /// An unread message mentions us.
    mention: bool,
    /// Place among the pinned chats.
    pin: Option<usize>,
    archived: bool,
}

#[derive(Serialize)]
struct Invite {
    link: String,
    svg: String,
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn short(id: &[u8; 32]) -> String {
    id[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Short id of the account a device belongs to: the UI shows one person per account (§4.4).
fn who(n: &Node, dev: &[u8; 32]) -> String {
    short(&n.account_of(dev))
}

/// The UI names a chat by "" (space chat) or the partner's short id.
fn chat_id(c: &Chat) -> String {
    c.as_ref().map(short).unwrap_or_default()
}

fn chat_of(n: &Node, s: &str) -> R<Chat> {
    if s.is_empty() {
        return Ok(None);
    }
    // Include history-only chats from a restored backup; they have no current MLS membership.
    let all = n
        .members()
        .into_iter()
        .chain(n.contacts().unwrap_or_default());
    if let Some(m) = all.into_iter().find(|m| short(m) == s) {
        return Ok(Some(m));
    }
    n.dms()
        .map_err(err)?
        .into_iter()
        .find(|m| short(m) == s)
        .map(Some)
        .ok_or_else(|| "no such member".into())
}

/// Display name of a device (notifications).
fn name_of(n: &Node, dev: &[u8; 32]) -> String {
    let p = n.profiles().unwrap_or_default();
    p.get(dev)
        .map(|p| p.0.clone())
        .or_else(|| n.directory_contact_name(dev))
        .unwrap_or_else(|| format!("Участник {}", short(dev)))
}

fn msg(n: &Node, ev: &Event, cx: &Ctx) -> Option<Msg> {
    if let EventBody::Call {
        call_id,
        action: CallAction::Offer { .. } | CallAction::Invite { .. },
    } = &ev.body
    {
        let c = cx.calls.get(&hex(call_id))?.clone();
        if c.event_id != ev.id {
            return None;
        }
        return Some(Msg {
            id: hex(&ev.id),
            author: who(n, &ev.author_device),
            author_name: cx.profiles.get(&ev.author_device).map(|p| p.0.clone()),
            mine: c.mine,
            text: String::new(),
            sticker: None,
            ts: ev.timestamp_ms,
            status: 2,
            voice_played: None,
            media: None,
            call: Some(c),
            reply: None,
            edited: false,
            pinned: false,
            reactions: vec![],
            ttl: 0,
            fwd: None,
            service: false,
            link: None,
            poll: None,
        });
    }
    if let EventBody::ChatMeta {
        disappearing: Some(d),
        ..
    } = &ev.body
    {
        let text = match d.as_secs() {
            0 => "выключил(а) автоудаление".into(),
            s => format!("включил(а) автоудаление: {}", ttl_label(s)),
        };
        return Some(Msg {
            id: hex(&ev.id),
            author: who(n, &ev.author_device),
            author_name: cx.profiles.get(&ev.author_device).map(|p| p.0.clone()),
            mine: n.account_of(&ev.author_device) == n.account(),
            text,
            sticker: None,
            ts: ev.timestamp_ms,
            status: 2,
            voice_played: None,
            media: None,
            call: None,
            reply: None,
            edited: false,
            pinned: false,
            reactions: vec![],
            ttl: 0,
            fwd: None,
            service: true,
            link: None,
            poll: None,
        });
    }
    let (mv, reply_to) = match ev.body.msg() {
        EventBody::Text { reply_to, .. } => (None, reply_to),
        EventBody::Media {
            kind,
            blob,
            reply_to,
            ..
        } => (Some(media_view(n, *kind, blob)), reply_to),
        EventBody::Poll { .. } => (None, &None),
        _ => return None,
    };
    let reply = reply_to.map(|r| match cx.by_id.get(&r) {
        Some(t) => Reply {
            id: hex(&r),
            author: who(n, &t.author_device),
            text: match (cx.text(t), media(t)) {
                (s, Some((_, b))) if s.is_empty() => b.name.clone().unwrap_or("Медиа".into()),
                (s, _) => s,
            },
        },
        None => Reply {
            id: hex(&r),
            author: String::new(),
            text: "Сообщение удалено".into(),
        },
    });
    Some(Msg {
        id: hex(&ev.id),
        author: who(n, &ev.author_device),
        author_name: cx.profiles.get(&ev.author_device).map(|p| p.0.clone()),
        mine: n.account_of(&ev.author_device) == n.account(),
        text: cx.text(ev),
        sticker: ev.body.sticker().map(Into::into),
        ts: ev.timestamp_ms,
        status: 0,
        voice_played: None,
        media: mv,
        call: None,
        reply,
        edited: cx.edits.contains_key(&ev.id),
        pinned: cx.pins.contains(&ev.id),
        reactions: cx.reactions.get(&ev.id).map_or(vec![], |r| {
            let r = r
                .iter()
                .map(|(e, who)| (e.clone(), who.iter().map(short).collect()));
            r.collect()
        }),
        ttl: ev.body.ttl_secs(),
        fwd: ev.body.forwarded().map(|f| match f.name.as_str() {
            "" => name_of(n, &f.device),
            s => s.into(),
        }),
        service: false,
        link: cx.links.get(&ev.id).map(|l| LinkView {
            url: l.url.clone(),
            title: l.title.clone(),
            desc: l.desc.clone(),
            image: l.image.clone(),
        }),
        poll: cx.polls.get(&ev.id).map(|p| {
            let me = n.device_id();
            let mut all: Vec<_> = p.votes.iter().flatten().collect();
            all.sort();
            all.dedup();
            PollView {
                options: p.options.clone(),
                multi: p.multi,
                anonymous: p.anonymous,
                closed: p.closed,
                counts: p.votes.iter().map(Vec::len).collect(),
                mine: (0..p.votes.len() as u8)
                    .filter(|&i| p.votes[i as usize].contains(&me))
                    .collect(),
                voters: p
                    .votes
                    .iter()
                    .map(|v| match p.anonymous {
                        true => vec![],
                        false => v.iter().map(|d| who(n, d)).collect(),
                    })
                    .collect(),
                total: all.len(),
            }
        }),
    })
}

/// «1 день» for a timer of `s` seconds (the menu's choices; others in seconds).
fn ttl_label(s: u64) -> String {
    match s {
        86_400 => "1 день".into(),
        604_800 => "1 неделя".into(),
        2_592_000 => "1 месяц".into(),
        s => format!("{s} с"),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> R<[u8; N]> {
    let v: Vec<u8> = (0..s.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect();
    v.try_into().map_err(|_| "bad id".into())
}

fn call_id(s: &str) -> R<[u8; 16]> {
    unhex(s)
}

/// Every call in the history of `chat` by hex id.
fn calls(n: &Node, hist: &[Event], chat: &str) -> HashMap<String, CallView> {
    let me = n.account();
    let mut out: HashMap<String, CallView> = HashMap::new();
    let mut answered: HashMap<String, u64> = HashMap::new();
    // Devices in each call: a group call is active until the last one hangs up.
    let mut inside: HashMap<String, HashSet<[u8; 32]>> = HashMap::new();
    for e in hist {
        let EventBody::Call { call_id, action } = &e.body else {
            continue;
        };
        let id = hex(call_id);
        let devs = inside.entry(id.clone()).or_default();
        if matches!(
            action,
            CallAction::Offer { .. } | CallAction::Accept | CallAction::Invite { .. }
        ) {
            devs.insert(e.author_device);
        } else {
            devs.remove(&e.author_device);
        }
        let active = !devs.is_empty();
        match action {
            CallAction::Offer { video } | CallAction::Invite { video, .. } => {
                let c = out.entry(id.clone()).or_insert_with(|| CallView {
                    id,
                    event_id: e.id,
                    video: *video,
                    author: who(n, &e.author_device),
                    chat: chat.into(),
                    mine: n.account_of(&e.author_device) == me,
                    ts: e.timestamp_ms,
                    duration_ms: None,
                    missed: true,
                    active,
                });
                // Invites repeat the same call in another chat. Keep the original row and
                // only refresh its live state, otherwise one call appears several times.
                c.active = active;
                c.video |= *video;
            }
            CallAction::Accept => {
                if let Some(c) = out.get_mut(&id) {
                    c.missed = false;
                    c.active = active;
                    answered.entry(id).or_insert(e.timestamp_ms);
                }
            }
            CallAction::End | CallAction::Reject => {
                if let Some(c) = out.get_mut(&id) {
                    c.active = active;
                    if !active {
                        c.duration_ms =
                            answered.get(&id).map(|t| e.timestamp_ms.saturating_sub(*t));
                    }
                }
            }
        }
    }
    out
}

fn media_view(n: &Node, kind: MediaKind, b: &BlobRef) -> Media {
    let path = n.media_file(b);
    Media {
        kind: match kind {
            MediaKind::File => "file",
            MediaKind::Photo => "photo",
            MediaKind::Video => "video",
            MediaKind::Voice => "voice",
            MediaKind::VideoNote => "videonote",
        },
        name: b.name.clone(),
        mime: b.mime_type().into(),
        album: b.album().map(Into::into),
        size: b.size,
        blurhash: match &b.preview {
            Some(Preview::Blurhash(h)) => Some(h.clone()),
            _ => None,
        },
        wave: match &b.preview {
            Some(Preview::Waveform(w)) => Some(w.clone()),
            _ => None,
        },
        duration_ms: b.duration_ms,
        dims: b.dims,
        path: path.exists().then(|| path.display().to_string()),
    }
}

/// The Media event with this id, and its blob.
fn find_media(n: &Node, id: &str) -> R<(Event, BlobRef)> {
    let ev = n.event(&unhex(id)?).map_err(err)?.1;
    let b = media(&ev).ok_or("not a media message")?.1.clone();
    Ok((ev, b))
}

/// A fresh temp path: parallel sends must not share one.
fn tmp_file(ext: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("mycel-{}-{n}.{ext}", std::process::id()))
}

fn blob_meta(mime: &str, name: Option<String>) -> BlobRef {
    BlobRef {
        hash: [0; 32],
        size: 0,
        key: [0; 32],
        mime: mime.into(),
        name,
        preview: None,
        duration_ms: None,
        dims: None,
    }
}

fn mime_of(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    }
}

/// (id, status) of own messages in a chat.
fn statuses(n: &Node, chat: &Chat) -> Vec<(String, u8)> {
    let s = n.statuses(chat).unwrap_or_default();
    s.iter().map(|(id, st)| (hex(id), *st)).collect()
}

/// A chat's messages as the UI shows them.
fn chat_msgs(
    n: &Node,
    chat: &Chat,
    profiles: &HashMap<[u8; 32], mycel_core::Profile>,
) -> R<Vec<Msg>> {
    let st: HashMap<_, _> = statuses(n, chat).into_iter().collect();
    let hist = n.history(chat).map_err(err)?;
    let cx = Ctx::new(n, &hist, &chat_id(chat), profiles);
    let played = hist
        .iter()
        .any(|e| matches!(media(e), Some((MediaKind::Voice, _))))
        .then(|| n.played_voices(chat, &hist))
        .flatten();
    Ok(hist
        .iter()
        .filter_map(|e| {
            let mut m = msg(n, e, &cx)?;
            m.status = st.get(&m.id).copied().unwrap_or(0);
            if m.mine && matches!(media(e), Some((MediaKind::Voice, _))) {
                m.voice_played = played.as_ref().map(|ids| ids.contains(&e.id));
            }
            Some(m)
        })
        .collect())
}

#[cfg(test)]
#[tokio::test]
async fn repeated_invites_keep_one_row_per_call() {
    let root = std::env::temp_dir().join(format!("mycel-call-history-{}", spaces::new_id()));
    let (node, _) = Node::open(&root, "test", &Opts::default()).await.unwrap();
    node.create_space().unwrap();
    let (id, offer) = node.call_offer(&None, false).unwrap();
    node.call_invite(&None).unwrap();
    node.call_invite(&None).unwrap();
    node.call_end().unwrap();
    let (other, _) = node.call_offer(&None, false).unwrap();
    let rows: Vec<_> = chat_msgs(&node, &None, &HashMap::new())
        .unwrap()
        .into_iter()
        .filter_map(|m| m.call)
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, hex(&id));
    assert_eq!(rows[0].event_id, offer.id);
    assert!(!rows[0].active);
    assert_eq!(rows[1].id, hex(&other));
    assert!(rows[1].active);
    node.call_end().unwrap();
    node.close().await;
    drop(node);
    let _ = std::fs::remove_dir_all(root);
}

/// `MYCEL_DIR` overrides the data folder (a second profile on one PC, tests).
fn data_dir(app: &AppHandle) -> R<PathBuf> {
    match std::env::var_os("MYCEL_DIR") {
        Some(d) => Ok(d.into()),
        None => app.path().app_data_dir().map_err(|e| e.to_string()),
    }
}

/// Persist the read-only status for history restored before the marker existed.
fn archive_only(root: &Path, id: &str, node: &Node) -> R<bool> {
    if spaces::List::load(root)
        .map_err(|e| e.to_string())?
        .space(id)
        .is_some_and(|s| s.archive_only)
    {
        return Ok(true);
    }
    if node.admin().is_err()
        && (!node.history(&None).map_err(err)?.is_empty() || !node.dms().map_err(err)?.is_empty())
    {
        let mut found = false;
        spaces::List::edit(root, |list| {
            if let Some(space) = list.spaces.iter_mut().find(|s| s.id == id) {
                space.archive_only = true;
                found = true;
            }
        })
        .map_err(|e| e.to_string())?;
        return Ok(found);
    }
    Ok(false)
}

// Commands that touch the node are async: they run on the tokio runtime, which core needs for spawn.
#[tauri::command]
async fn status(app: AppHandle, st: State<'_, App>) -> R<Status> {
    let _owner = session::ACCESS.foreground().await;
    let root = data_dir(&app)?;
    let list = spaces::List::load(&root).map_err(|e| e.to_string())?;
    let open = st.0.lock().unwrap();
    let current = open.as_ref().map(|o| o.id.clone());
    let archive_only = match open.as_ref() {
        Some(o) => archive_only(&root, &o.id, &o.node)?,
        None => false,
    };
    Ok(Status {
        generation: session::ACCESS.generation(),
        spaces: list
            .spaces
            .into_iter()
            .map(|s| SpaceRow {
                remembered: vault::load(&root, &s.id).is_some(),
                archive_only: s.archive_only
                    || (current.as_deref() == Some(s.id.as_str()) && archive_only),
                id: s.id,
                name: s.name,
                profile_owner: s.profile_owner,
            })
            .collect(),
        last: list.last,
        dir: spaces::dir(&root, current.as_deref().unwrap_or(""))
            .display()
            .to_string(),
        in_space: archive_only || open.as_ref().is_some_and(|o| o.node.admin().is_ok()),
        current,
    })
}

/// Opens space `id` (a new one named `name` if None), closing the open one. Without `password` it
/// comes from the keystore; with it, `remember` puts it there or takes it out.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn unlock(
    app: AppHandle,
    st: State<'_, App>,
    id: Option<String>,
    name: String,
    password: Option<String>,
    remember: bool,
    n0: bool,
    anchor: Option<String>,
    relays: Option<Vec<String>>,
    mailbox: Option<String>,
    generation: Option<u64>,
    reconfigure: Option<bool>,
) -> R<bool> {
    let _owner = session::ACCESS.opening(generation).await?;
    // A delayed settings action (e.g. a public-IP lookup) may arrive after
    // logout or a switch. It can reconfigure only the still-current space.
    if reconfigure.unwrap_or(false) && !id.as_deref().is_some_and(|id| st.is_open(id)) {
        return Err("session retired".into());
    }
    if id.is_none() && password.is_none() {
        return Err("no saved password".into());
    }
    let relays = relays.unwrap_or_default();
    for r in &relays {
        r.parse::<mycel_core::RelayUrl>()
            .map_err(|_| format!("неверный адрес сервера: {r}"))?;
    }
    let root = data_dir(&app)?;
    let tor = tor_dir(&root).is_some();
    let mut list = spaces::List::load(&root).map_err(|e| e.to_string())?;
    let id = match id {
        Some(id) if list.space(&id).is_some() => id,
        Some(_) => return Err("session retired".into()),
        None => {
            let id = spaces::new_id();
            list.spaces.push(spaces::Space {
                id: id.clone(),
                name: name.trim().to_string(),
                archive_only: false,
                profile_owner: None,
                muted: vec![],
                pinned: vec![],
                archived: vec![],
                hidden: vec![],
                removed: vec![],
            });
            // A new folder must already be listed before Node creates it.
            list.save(&root).map_err(|e| e.to_string())?;
            id
        }
    };
    // Open already: reopened only to apply changed connection settings (anchor, n0).
    let open =
        st.0.lock()
            .unwrap()
            .as_ref()
            .filter(|o| o.id == id)
            .map(|o| {
                (
                    o.password.clone(),
                    o.anchor == anchor
                        && o.n0 == n0
                        && o.relays == relays
                        && o.mailbox == mailbox
                        && o.tor == tor,
                    o.anchor.clone(),
                )
            });
    let pw = session::credential(
        password.as_deref(),
        open.as_ref().map(|(p, ..)| p.as_str()),
        || vault::load(&root, &id),
    )?;
    if st
        .1
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|o| o.id == id && o.password != pw)
    {
        return Err("wrong password or corrupt database".into());
    }
    // Never persist the requested target or its connection settings before
    // authentication succeeds. A failed switch must not become the next login.
    let record = || -> R<()> {
        if password.is_some() {
            if remember {
                if let Err(e) = vault::save(&root, &id, &pw) {
                    if !cfg!(target_os = "linux") {
                        return Err(e);
                    }
                    eprintln!("mycel: password not remembered (no Secret Service): {e}");
                }
            } else {
                vault::forget(&root, &id);
            }
        }
        spaces::List::edit(&root, |current| {
            current.last = Some(id.clone());
            (current.n0, current.relays, current.mailbox) = (n0, relays.clone(), mailbox.clone());
        })
        .map_err(|e| e.to_string())
    };
    if let Some((_, true, _)) = open {
        let node = st.node()?;
        if password.is_some() {
            record()?;
        }
        return Ok(node.admin().is_ok() || archive_only(&root, &id, &node)?);
    }
    st.close().await;
    // Back to the space whose call runs in the background: its node is still open.
    let bg = st.1.lock().unwrap().take_if(|o| o.id == id);
    if let Some(o) = bg {
        if o.anchor == anchor
            && o.n0 == n0
            && o.relays == relays
            && o.mailbox == mailbox
            && o.tor == tor
        {
            let ready = archive_only(&root, &id, &o.node).and_then(|archive| {
                record()?;
                Ok(o.node.admin().is_ok() || archive)
            });
            if ready.is_ok() {
                *st.0.lock().unwrap() = Some(o);
            } else {
                *st.1.lock().unwrap() = Some(o);
            }
            return ready;
        }
        let _ = o.node.call_end();
        o.node.close().await;
    }
    #[cfg(not(target_os = "android"))]
    match &anchor {
        Some(u) => {
            #[cfg(windows)]
            allow_firewall(port_of(u));
            start_relay(u, &root).await;
        }
        None => {
            let old = RELAY.lock().unwrap().take();
            // In the background: with UPnP off the gateway search alone waits its 3 s timeout.
            if let Some(r) = old {
                let port = port_of(&r.url);
                drop(r);
                *UNMAP.lock().unwrap() = Some(tauri::async_runtime::spawn(async move {
                    let _ = upnp(port, false).await;
                }));
            }
        }
    }
    #[cfg(target_os = "android")]
    if anchor.is_some() {
        return Err("якорь работает только на ПК".into());
    }
    // Anchors' relays come via invite/peer exchange; n0 (Settings, on by default) is the public fallback.
    // An anchor also keeps every blob for members who were offline when it was sent.
    let dir = spaces::dir(&root, &id);
    st.settled(&id).await;
    let (node, mut rx) = session::open(
        &dir,
        &pw,
        &Opts {
            n0,
            own_relay: anchor.clone(),
            keep_blobs: anchor.is_some(),
            extra_relays: relays.clone(),
            mailbox: mailbox.clone(),
            tor: tor_dir(&root),
            ..Default::default()
        },
    )
    .await?;
    // A vault or metadata error after a successful native open must also
    // release the blob store. A Node's event tasks can outlive its last Arc.
    let ready = (|| -> R<bool> {
        let archive = archive_only(&root, &id, &node)?;
        let path = std::path::absolute(dir.join("view")).map_err(|e| e.to_string())?;
        record()?;
        let _ = app.asset_protocol_scope().allow_directory(path, true);
        Ok(archive)
    })();
    let archive = match ready {
        Ok(archive) => archive,
        Err(e) => {
            node.close().await;
            return Err(e);
        }
    };
    // The FCM token MainActivity/PushService wrote (Android): the mailbox wakes this phone.
    if let Ok(t) = std::fs::read_to_string(root.join("push_token")) {
        node.set_push_token(t.trim().to_string());
    }
    node.set_push_notify(root.join("push_notify").exists());
    #[cfg(target_os = "android")]
    node.set_active(can_auto_read(&app));
    #[cfg(not(target_os = "android"))]
    node.set_active(can_auto_read(&app));
    let in_space = node.admin().is_ok();
    let space = id.clone();
    *st.0.lock().unwrap() = Some(Open {
        node: node.clone(),
        id,
        password: pw,
        anchor,
        n0,
        relays,
        mailbox,
        tor,
    });
    tauri::async_runtime::spawn(scheduled_loop(
        app.clone(),
        Arc::downgrade(&node),
        space.clone(),
    ));
    let (mut stored, app2, weak, owner) = (
        node.stored_events(),
        app.clone(),
        Arc::downgrade(&node),
        space.clone(),
    );
    tauri::async_runtime::spawn(async move {
        while stored.changed().await.is_ok() {
            let Some(node) = weak.upgrade() else { break };
            #[cfg(target_os = "android")]
            let app2 = android_app().unwrap_or_else(|| app2.clone());
            if !app2.state::<App>().is_open(&owner) {
                break;
            }
            let chat = *stored.borrow_and_update();
            let _ = app2.emit("status", (&owner, statuses(&node, &chat)));
        }
    });
    let (mut updated, app2, owner) = (node.history_updates(), app.clone(), space.clone());
    tauri::async_runtime::spawn(async move {
        while updated.changed().await.is_ok() {
            #[cfg(target_os = "android")]
            let app2 = android_app().unwrap_or_else(|| app2.clone());
            if !app2.state::<App>().is_open(&owner) {
                break;
            }
            let _ = app2.emit("history-changed", &owner);
        }
    });
    let (mut typing, app2, weak, owner) = (
        node.typing_events(),
        app.clone(),
        Arc::downgrade(&node),
        space.clone(),
    );
    tauri::async_runtime::spawn(async move {
        while let Some(t) = typing.recv().await {
            let Some(node) = weak.upgrade() else { break };
            #[cfg(target_os = "android")]
            let app2 = android_app().unwrap_or_else(|| app2.clone());
            if !app2.state::<App>().is_open(&owner) {
                break;
            }
            let _ = app2.emit(
                "typing",
                TypingSignal {
                    space: owner.clone(),
                    chat: chat_id(&t.chat),
                    author: who(&node, &t.from),
                    voice: t.voice,
                    done: false,
                },
            );
        }
    });
    let weak = Arc::downgrade(&node);
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let Some(node) = weak.upgrade() else { break };
            #[cfg(target_os = "android")]
            let app = android_app().unwrap_or_else(|| app.clone());
            // Another space was opened since: its own loop reports; this one (in a call) only
            // notifies and passes on its call's signals.
            let st = app.state::<App>();
            let is = |n: R<Arc<Node>>| n.is_ok_and(|n| Arc::ptr_eq(&n, &node));
            let current = is(st.node());
            if !current && !is(st.call_node()) {
                break;
            }
            #[cfg(any(windows, target_os = "android"))]
            if let Some(message) = removed_notification(&node, &ev) {
                #[cfg(target_os = "android")]
                {
                    remove_notification(&space, &message);
                    let _ = app.emit("dismiss-alert", (&space, &message));
                }
                #[cfg(windows)]
                windows_notifications::dismiss(&app, String::new(), Some(message));
            }
            let Ok((chat, _)) = node.event(&ev.id) else {
                continue;
            };
            let own = matches!(ev.body, EventBody::Call { .. })
                && node.account_of(&ev.author_device) == node.account();
            let offer = is_call_offer(&ev);
            let ring = offer
                && !own
                && fresh_call(&ev)
                && current
                && !st.call_node().is_ok_and(|n| n.call_id().is_some())
                && !node.call_busy().await
                && !st.call_node().is_ok_and(|n| n.call_id().is_some());
            // Preserve background alerts for a call in another group of
            // this profile, but do not display the retired account's preview
            // if a switch occurred while evaluating a call offer.
            let owns_preview = is(st.node())
                || (is(st.call_node())
                    && st.open().is_ok_and(|(_, active)| {
                        spaces::List::load(&root)
                            .is_ok_and(|list| list.same_profile(&space, &active))
                    }));
            if (!offer || ring)
                && owns_preview
                && let Some((who, text)) = note(&node, &ev, &chat)
                && (!spaces::List::arrived(&root, &space, &chat_id(&chat))
                    || (!cfg!(windows) && node.mentions_me(&ev)))
            {
                notify(&app, &space, &chat_id(&chat), &ev, who, text);
            }
            if !current
                && !matches!(&ev.body, EventBody::Call { call_id, .. } if node.call_id() == Some(*call_id))
            {
                continue;
            }
            if let EventBody::Call { call_id, action } = &ev.body {
                let (action, video) = match action {
                    CallAction::Offer { video } | CallAction::Invite { video, .. } => {
                        ("offer", *video)
                    }
                    CallAction::Accept => ("accept", false),
                    CallAction::Reject => ("reject", false),
                    CallAction::End => ("end", false),
                };
                let _ = app.emit(
                    "call",
                    CallSignal {
                        id: hex(call_id),
                        space: space.clone(),
                        action,
                        video,
                        own,
                        ring,
                        author: who(&node, &ev.author_device),
                        name: name_of(&node, &ev.author_device),
                        device: short(&ev.author_device),
                        chat: chat_id(&chat),
                        ts: ev.timestamp_ms,
                    },
                );
                continue;
            }
            if matches!(
                ev.body.msg(),
                EventBody::Text { .. } | EventBody::Media { .. }
            ) {
                let _ = app.emit(
                    "typing",
                    TypingSignal {
                        space: space.clone(),
                        chat: chat_id(&chat),
                        author: who(&node, &ev.author_device),
                        voice: false,
                        done: true,
                    },
                );
            }
            // The UI reloads on `message` / `changed` (payload: the chat); receipts only move the ticks.
            let _ = match ev.body.msg() {
                EventBody::Text { .. } | EventBody::Media { .. } | EventBody::Poll { .. } => {
                    app.emit("message", (&space, chat_id(&chat)))
                }
                EventBody::Receipt { .. } => app.emit("status", (&space, statuses(&node, &chat))),
                _ => app.emit("changed", (&space, chat_id(&chat))),
            };
        }
    });
    Ok(in_space || archive)
}

/// Windows Firewall blocks the anchor's port on a "Public" network: adds an inbound rule once
/// (one UAC prompt), in the background.
#[cfg(windows)]
fn allow_firewall(port: u16) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const NO_WINDOW: u32 = 0x0800_0000;
    // At most one prompt per run: a declined UAC must not come back on every reopen.
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if ASKED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    std::thread::spawn(move || {
        let name = format!("Mycel-anchor-{port}");
        let has = Command::new("netsh")
            .args(["advfirewall", "firewall", "show", "rule"])
            .arg(format!("name={name}"))
            .creation_flags(NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success());
        if !has {
            let args = format!(
                "advfirewall firewall add rule name={name} dir=in action=allow protocol=TCP localport={port} profile=any"
            );
            let _ = Command::new("powershell")
                .args(["-NoProfile", "-Command"])
                .arg(format!(
                    "Start-Process netsh -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList '{args}'"
                ))
                .creation_flags(NO_WINDOW)
                .status();
        }
    });
}

fn port_of(url: &str) -> u16 {
    url.parse::<mycel_core::RelayUrl>()
        .ok()
        .and_then(|u| u.port())
        .unwrap_or(3340)
}

/// UPnP on the router: opens (or closes) the anchor's TCP `port` to this PC.
// shortcut: a 7-day lease where a permanent one is refused, renewed on each app start.
#[cfg(not(target_os = "android"))]
async fn upnp(port: u16, open: bool) -> anyhow::Result<()> {
    use igd_next::PortMappingProtocol::TCP;
    let gw = gateway().await?;
    if open {
        // The address this PC uses towards the router.
        let s = std::net::UdpSocket::bind("0.0.0.0:0")?;
        s.connect(gw.addr)?;
        let local = std::net::SocketAddr::new(s.local_addr()?.ip(), port);
        if gw.add_port(TCP, port, local, 0, "Mycel").await.is_err() {
            gw.add_port(TCP, port, local, 7 * 86400, "Mycel").await?;
        }
    } else {
        gw.remove_port(TCP, port).await?;
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
async fn gateway() -> anyhow::Result<igd_next::aio::Gateway<igd_next::aio::tokio::Tokio>> {
    let mut o = igd_next::SearchOptions::default();
    o.timeout = Some(std::time::Duration::from_secs(3));
    Ok(igd_next::aio::tokio::search_gateway(o).await?)
}

/// Lets the "send" window show picked photos through the asset protocol.
#[tauri::command]
fn allow_preview(app: AppHandle, paths: Vec<String>) {
    for p in paths {
        let _ = app.asset_protocol_scope().allow_file(p);
    }
}

/// External IPv4 of this network, for the anchor's relay URL: from the router (UPnP), else from ipify.
#[tauri::command]
async fn public_ip() -> R<String> {
    use std::io::{Read, Write};
    #[cfg(not(target_os = "android"))]
    if let Ok(gw) = gateway().await
        && let Ok(std::net::IpAddr::V4(ip)) = gw.get_external_ip().await
        && public_v4(ip)
    {
        return Ok(ip.to_string());
    }
    tauri::async_runtime::spawn_blocking(|| -> std::io::Result<String> {
        let addr = std::net::ToSocketAddrs::to_socket_addrs(&("api.ipify.org", 80))?
            .find(|a| a.is_ipv4())
            .ok_or(std::io::ErrorKind::NotFound)?;
        let t = std::time::Duration::from_secs(10);
        let mut s = std::net::TcpStream::connect_timeout(&addr, t)?;
        s.set_read_timeout(Some(t))?;
        s.write_all(b"GET / HTTP/1.0\r\nHost: api.ipify.org\r\nConnection: close\r\n\r\n")?;
        let mut r = String::new();
        s.read_to_string(&mut r)?;
        Ok(r.rsplit("\r\n\r\n").next().unwrap_or("").trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
    .ok()
    .filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
    .ok_or_else(|| "не удалось узнать внешний IP".into())
}

/// Pull new messages now (the window came back to the foreground).
#[tauri::command]
async fn sync_now(st: State<'_, App>) -> R<()> {
    st.node()?.sync_now().await;
    Ok(())
}

/// The relay this device is reachable through right now (waits up to 5 s for one).
#[tauri::command]
async fn home_relay(st: State<'_, App>) -> R<Option<String>> {
    let n = st.node()?;
    n.relay_connected().await;
    Ok(n.home_relay())
}

/// Settings → Связь: relay, direct / relayed links, external address, last error.
#[tauri::command]
fn net_info(st: State<App>) -> R<mycel_core::NetInfo> {
    Ok(st.node()?.net_info())
}

/// Settings → «Проверить»: per server, the round trip in ms or why it did not answer.
#[tauri::command]
async fn check_servers(urls: Vec<String>, mailbox: bool) -> Vec<(String, Option<u64>, String)> {
    let jobs: Vec<_> = urls
        .into_iter()
        .map(|u| {
            tauri::async_runtime::spawn(async move {
                match mycel_core::check_server(&u, mailbox).await {
                    Ok(ms) => (u, Some(ms), String::new()),
                    Err(e) => (u, None, err(e)),
                }
            })
        })
        .collect();
    let mut out = vec![];
    for j in jobs {
        if let Ok(r) = j.await {
            out.push(r);
        }
    }
    out
}

/// Fails if another program (say a `mycel-server`) holds the anchor's `port`.
#[tauri::command]
fn anchor_port_free(port: u16) -> R<()> {
    #[cfg(not(target_os = "android"))]
    if RELAY
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|r| port_of(&r.url) == port && r.up.load(Ordering::Relaxed))
    {
        return Ok(()); // our own relay listens there
    }
    match std::net::TcpListener::bind(("0.0.0.0", port)) {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            Err(format!("Порт {port} занят (уже работает сервер Mycel?)"))
        }
        _ => Ok(()),
    }
}

/// Not private and not CGNAT (100.64/10): reachable from outside.
fn public_v4(ip: std::net::Ipv4Addr) -> bool {
    !ip.is_private() && !ip.is_loopback() && !(ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)
}

/// [reaches its own relay through the public URL (waits up to 5 s), the router opened the port,
/// the relay server is running].
#[tauri::command]
async fn anchor_check(st: State<'_, App>) -> R<(bool, bool, bool)> {
    #[cfg(not(target_os = "android"))]
    let (url, mapped, up) = RELAY
        .lock()
        .unwrap()
        .as_ref()
        .map(|r| {
            (
                r.url.parse::<mycel_core::RelayUrl>().ok(),
                r.mapped.load(Ordering::Relaxed),
                r.up.load(Ordering::Relaxed),
            )
        })
        .unwrap_or_default();
    #[cfg(target_os = "android")]
    let (url, mapped, up) = (None::<mycel_core::RelayUrl>, false, false);
    let n = st.node()?;
    n.relay_connected().await;
    // Home on our own relay, not on a fallback one.
    let home = n.home_relay().and_then(|h| h.parse().ok());
    Ok((url.is_some() && home == url, mapped, up))
}

#[tauri::command]
async fn create_space(app: AppHandle, st: State<'_, App>) -> R<()> {
    let (node, id) = st.open()?;
    if archive_only(&data_dir(&app)?, &id, &node)? {
        return Err("Восстановленная история доступна только для чтения".into());
    }
    node.create_space().map_err(err)
}

#[tauri::command]
async fn join(app: AppHandle, st: State<'_, App>, link: String) -> R<()> {
    let (n, id) = st.open()?;
    if archive_only(&data_dir(&app)?, &id, &n)? {
        return Err("Восстановленная история доступна только для чтения".into());
    }
    n.join(&link).await.map_err(|e| {
        let t = err(e);
        let why = if t.starts_with(mycel_core::JOIN_BAD_LINK) {
            "Это не ссылка-приглашение Mycel: скопируйте её целиком"
        } else if t.starts_with(mycel_core::JOIN_UNREACHABLE) {
            "Нет связи с тем, кто пригласил: его Mycel должен быть открыт и в сети. Попробуйте ещё раз"
        } else if t.starts_with(mycel_core::JOIN_USED) {
            "Приглашение уже использовано или отменено: попросите новое"
        } else {
            return t;
        };
        format!("{why}
({t})")
    })
}

#[tauri::command]
async fn invite(st: State<'_, App>) -> R<Invite> {
    qr(st.node()?.invite().await.map_err(err)?)
}

/// One-time contact link (DESIGN.md §4.2): anyone can make one.
#[tauri::command]
async fn contact_invite(st: State<'_, App>) -> R<Invite> {
    qr(st.node()?.contact_invite().await.map_err(err)?)
}

/// One-time link that adds a new device to this account (§4.4).
#[tauri::command]
async fn device_invite(st: State<'_, App>) -> R<Invite> {
    qr(st.node()?.device_invite().await.map_err(err)?)
}

#[derive(Serialize)]
struct Device {
    id: String,
    me: bool,
    /// The account's first device: the only one that links and unlinks.
    root: bool,
}

/// Devices of this account, the first one first.
#[tauri::command]
async fn devices(st: State<'_, App>) -> R<Vec<Device>> {
    let n = st.node()?;
    let (me, root) = (n.device_id(), n.account());
    Ok(n.devices()
        .iter()
        .map(|d| Device {
            id: hex(d),
            me: *d == me,
            root: *d == root,
        })
        .collect())
}

#[tauri::command]
async fn unlink_device(st: State<'_, App>, id: String) -> R<()> {
    let (node, dev) = (st.node()?, unhex(&id)?);
    node.unlink_device(dev).map_err(err)?;
    node.dir_revoke(dev).await;
    Ok(())
}

fn qr(link: String) -> R<Invite> {
    let svg = qrcode::QrCode::new(&link)
        .map_err(|e| e.to_string())?
        .render::<qrcode::render::svg::Color>()
        .quiet_zone(true)
        .build();
    Ok(Invite { link, svg })
}

/// Safety code of this device and a member (short id), with its QR (DESIGN.md §4.5).
#[tauri::command]
async fn safety_code(st: State<'_, App>, id: String) -> R<Invite> {
    let n = &st.node()?;
    let peer = chat_of(n, &id)?.ok_or("no such member")?;
    let link = mycel_core::safety_code(&n.device_id(), &peer);
    let svg = qrcode::QrCode::new(&link)
        .map_err(|e| e.to_string())?
        .render::<qrcode::render::svg::Color>()
        .quiet_zone(true)
        .build();
    Ok(Invite { link, svg })
}

#[tauri::command]
async fn history(st: State<'_, App>, chat: String) -> R<Vec<Msg>> {
    let n = &st.node()?;
    let chat = chat_of(n, &chat)?;
    let profiles = n.profiles().map_err(err)?;
    chat_msgs(n, &chat, &profiles)
}

#[derive(Serialize)]
struct Hit {
    chat: String,
    id: String,
    author: String,
    text: String,
    ts: u64,
}

/// Search ignores case and ё/е.
fn fold(s: &str) -> String {
    s.to_lowercase().replace('ё', "е")
}

/// Messages of every chat whose text holds `q` (newest first, at most 50): the chat list's search.
#[tauri::command]
async fn search_all(st: State<'_, App>, q: String) -> R<Vec<Hit>> {
    let q = fold(q.trim());
    if q.is_empty() {
        return Ok(vec![]);
    }
    let n = &st.node()?;
    let profiles = n.profiles().map_err(err)?;
    let mut list = vec![None];
    list.extend(n.dms().map_err(err)?.into_iter().map(Some));
    let mut hits = vec![];
    for c in &list {
        for m in chat_msgs(n, c, &profiles)? {
            if !m.service && m.call.is_none() && fold(&m.text).contains(&q) {
                hits.push(Hit {
                    chat: chat_id(c),
                    id: m.id,
                    author: m.author_name.unwrap_or_default(),
                    text: m.text,
                    ts: m.ts,
                });
            }
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.ts));
    hits.truncate(50);
    Ok(hits)
}

fn can_auto_read(app: &AppHandle) -> bool {
    #[cfg(desktop)]
    return app.get_webview_window("main").is_some_and(|w| {
        w.is_visible().unwrap_or(false)
            && !w.is_minimized().unwrap_or(true)
            && w.is_focused().unwrap_or(false)
    });
    #[cfg(target_os = "android")]
    {
        let _ = app;
        let mut foreground = false;
        let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
            foreground = env
                .call_static_method(
                    class,
                    "isForeground",
                    "(Landroid/content/Context;)Z",
                    &[jni::objects::JValue::Object(ctx)],
                )?
                .z()?;
            Ok(())
        });
        foreground
    }
    #[cfg(all(not(desktop), not(target_os = "android")))]
    return app.state::<Visible>().0.load(Ordering::Relaxed);
}

#[tauri::command]
async fn mark_voice_played(app: AppHandle, st: State<'_, App>, id: String) -> R<()> {
    let (n, space) = st.open()?;
    if !archive_only(&data_dir(&app)?, &space, &n)? {
        n.mark_voice_played(unhex(&id)?).map_err(err)?;
    }
    Ok(())
}

/// A visible chat or an explicit action sends a Read receipt (§7.4).
#[tauri::command]
async fn mark_read(
    app: AppHandle,
    st: State<'_, App>,
    chat: String,
    automatic: Option<bool>,
) -> R<()> {
    if automatic.unwrap_or(false) && !can_auto_read(&app) {
        return Ok(());
    }
    let (n, space) = st.open()?;
    n.mark_read(&chat_of(&n, &chat)?).map_err(err)?;
    #[cfg(target_os = "android")]
    clear_chat_notifications(&space, &chat);
    #[cfg(not(target_os = "android"))]
    let _ = space;
    Ok(())
}

/// The space chat and every 1:1 chat with its last message and unread count.
#[tauri::command]
async fn chats(app: AppHandle, st: State<'_, App>) -> R<Vec<ChatRow>> {
    let (n, space) = &st.open()?;
    let profiles = n.profiles().map_err(err)?;
    let mut spaces = spaces::List::load(&data_dir(&app)?).map_err(|e| e.to_string())?;
    // Mute set on our other device (the later change wins in the node).
    if let Some(m) = n.setting("muted").and_then(|m| String::from_utf8(m).ok()) {
        let m: Vec<String> = m.lines().map(String::from).collect();
        if spaces.space(space).is_some_and(|s| s.muted != m) {
            spaces::List::edit(&data_dir(&app)?, |l| l.set_all_muted(space, m))
                .map_err(|e| e.to_string())?;
            spaces = spaces::List::load(&data_dir(&app)?).map_err(|e| e.to_string())?;
        }
    }
    let flags = spaces.space(space);
    let archive_only = flags.is_some_and(|s| s.archive_only);
    let members = n.members();
    let mut list = vec![None];
    list.extend(n.dms().map_err(err)?.into_iter().map(Some));
    list.iter()
        .map(|c| {
            let id = chat_id(c);
            let msgs = chat_msgs(n, c, &profiles)?;
            let read_only = archive_only
                || c.as_ref()
                    .is_some_and(|id| !members.contains(id) && n.chat_members(&Some(*id)).is_err());
            let new: HashSet<_> = if read_only {
                HashSet::new()
            } else {
                n.unread(c).map_err(err)?.iter().map(|i| hex(i)).collect()
            };
            Ok(ChatRow {
                name: c
                    .as_ref()
                    .and_then(|id| profiles.get(id).map(|p| p.0.clone())),
                read_only,
                // Only messages the feed shows (a call without its view is not one).
                unread: msgs.iter().filter(|m| new.contains(&m.id)).count(),
                mention: new
                    .iter()
                    .filter_map(|i| n.event(&unhex(i).ok()?).ok())
                    .any(|(_, e)| n.mentions_me(&e)),
                last: msgs.into_iter().last(),
                muted: spaces.muted(space, &id),
                pin: flags.and_then(|s| s.pinned.iter().position(|c| *c == id)),
                archived: flags.is_some_and(|s| s.archived.contains(&id)),
                id,
            })
        })
        .filter(|r| {
            !r.as_ref().is_ok_and(|r: &ChatRow| {
                r.last.is_none() && flags.is_some_and(|s| s.hidden.contains(&r.id))
            })
        })
        .collect()
}

/// "Без звука": no system notifications for this chat; our other devices follow.
#[tauri::command]
fn set_muted(app: AppHandle, st: State<App>, chat: String, on: bool) -> R<()> {
    let (n, space) = st.open()?;
    let muted = spaces::List::edit(&data_dir(&app)?, |l| {
        l.set_muted(&space, &chat, on);
        l.space(&space).map(|s| {
            s.muted.join(
                "
",
            )
        })
    })
    .map_err(|e| e.to_string())?;
    n.set_setting("muted", muted.unwrap_or_default().into_bytes())
        .map_err(err)
}

/// Theme and accent shared with our other devices ("theme accent"); the later change wins.
#[tauri::command]
async fn set_look(st: State<'_, App>, space: String, v: String) -> R<()> {
    let valid = v.split_once(' ').is_some_and(|(theme, accent)| {
        ["light", "dark", "system", "amoled"].contains(&theme)
            && ["amber", "blue", "green", "red", "purple", "pink"].contains(&accent)
    });
    if !valid {
        return Err("invalid appearance".into());
    }
    let _owner = session::ACCESS.foreground().await;
    let (n, current) = st.open()?;
    if current != space {
        return Err("session retired".into());
    }
    // Do not block the WebView's command thread on encrypted storage or on
    // the presence fan-out to every connected peer.
    tokio::task::spawn_blocking(move || n.set_setting("look", v.into_bytes()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)
}

#[tauri::command]
async fn get_look(st: State<'_, App>, space: String) -> R<Option<String>> {
    let (n, current) = st.open()?;
    if current != space {
        return Err("session retired".into());
    }
    tokio::task::spawn_blocking(move || n.setting("look").and_then(|m| String::from_utf8(m).ok()))
        .await
        .map_err(|e| e.to_string())
}

/// Pinned and archived chats of the list, on this device only, like `set_muted`.
#[tauri::command]
fn set_pinned(app: AppHandle, st: State<App>, chat: String, on: bool) -> R<()> {
    let (_, space) = st.open()?;
    let fit = spaces::List::edit(&data_dir(&app)?, |l| l.set_pinned(&space, &chat, on))
        .map_err(|e| e.to_string())?;
    if !fit {
        return Err(format!(
            "можно закрепить не больше {} чатов",
            spaces::MAX_PINNED
        ));
    }
    Ok(())
}

#[tauri::command]
fn set_archived(app: AppHandle, st: State<App>, chat: String, on: bool) -> R<()> {
    let (_, space) = st.open()?;
    spaces::List::edit(&data_dir(&app)?, |l| l.set_archived(&space, &chat, on))
        .map_err(|e| e.to_string())
}

/// «Удалить чат»: erases it here and leaves it out of the list until a new message;
/// `contact` also removes the person from «Люди».
#[tauri::command]
async fn delete_chat(
    app: AppHandle,
    st: State<'_, App>,
    space: String,
    chat: String,
    contact: bool,
) -> R<()> {
    let _session = session::ACCESS.foreground().await;
    let n = &st.node_in(&space)?;
    let c = chat_of(n, &chat)?;
    n.delete_chat(&c).map_err(err)?;
    if let Some(peer) = c.filter(|_| contact) {
        n.forget_contact(&peer).map_err(err)?;
    }
    spaces::List::edit(&data_dir(&app)?, |l| {
        if let Some(s) = l.spaces.iter_mut().find(|s| s.id == space) {
            s.pinned.retain(|c| *c != chat);
            s.hidden.retain(|c| *c != chat);
            s.removed.retain(|c| *c != chat);
            s.hidden.push(chat.clone());
            if contact {
                s.removed.push(chat);
            }
        }
    })
    .map_err(|e| e.to_string())
}

/// Space owner: makes a member an admin or takes it back.
#[tauri::command]
async fn set_admin(st: State<'_, App>, id: String, on: bool) -> R<()> {
    let n = &st.node()?;
    let m = chat_of(n, &id)?.ok_or("no such member")?;
    n.set_admin(m, on).map_err(err)
}

#[tauri::command]
async fn open_dm(app: AppHandle, st: State<'_, App>, peer: String) -> R<()> {
    let (n, space) = &st.open()?;
    let p = chat_of(n, &peer)?.ok_or("no such member")?;
    n.open_dm(p).map_err(err)?;
    // Writing to someone removed brings them back to «Люди».
    spaces::List::edit(&data_dir(&app)?, |l| {
        if let Some(s) = l.spaces.iter_mut().find(|s| s.id == *space) {
            s.removed.retain(|c| *c != peer);
        }
    })
    .map_err(|e| e.to_string())
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", content = "bytes", rename_all = "lowercase")]
enum PhotoChange {
    Set(Vec<u8>),
    Remove,
}

#[tauri::command]
async fn set_profile(
    st: State<'_, App>,
    space: String,
    name: String,
    avatar: String,
    color: u8,
    photo: Option<PhotoChange>,
) -> R<()> {
    let image = match photo {
        Some(PhotoChange::Set(bytes)) => {
            mycel_media::validate_avatar_thumb(&bytes).map_err(err)?;
            Some(Some(bytes))
        }
        Some(PhotoChange::Remove) => Some(None),
        None => None,
    };
    let _session = session::ACCESS.foreground().await;
    let n = st.node_in(&space)?;
    n.set_profile(&name, &avatar, color).map_err(err)?;
    if let Some(image) = image {
        n.set_profile_photo(image).map_err(err)?;
    }
    Ok(())
}

/// Native decoder, used for the actual selected file on desktop and Android.
/// Never write the original, and don't accept an arbitrary file path from JS.
#[tauri::command]
async fn prepare_avatar(
    st: State<'_, App>,
    request: tauri::ipc::Request<'_>,
) -> R<tauri::ipc::Response> {
    let space = request
        .headers()
        .get("space")
        .and_then(|v| v.to_str().ok())
        .ok_or("session retired")?;
    drop(st.node_in(space)?);
    let bytes = body(&request)?;
    if bytes.is_empty() || bytes.len() > mycel_media::MAX_AVATAR_INPUT {
        return Err("Выберите изображение до 8 МБ".into());
    }
    let bytes = bytes.into_owned();
    let data = tokio::task::spawn_blocking(move || mycel_media::avatar_thumb(&bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(err)?;
    drop(st.node_in(space)?);
    Ok(tauri::ipc::Response::new(data))
}

#[tauri::command]
async fn profile_avatar(
    st: State<'_, App>,
    space: String,
    member: String,
    revision: String,
) -> R<tauri::ipc::Response> {
    if member.len() != 8
        || revision.len() != 64
        || !member
            .bytes()
            .chain(revision.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return Err("unknown avatar".into());
    }
    let n = st.node_in(&space)?;
    let mut people = n.members();
    people.push(n.account());
    people.extend(n.contacts().map_err(err)?);
    let mut matches: Vec<_> = people
        .iter()
        .map(|d| n.account_of(d))
        .filter(|d| short(d) == member)
        .collect();
    matches.sort_unstable();
    matches.dedup();
    let [account] = matches.as_slice() else {
        return Err("unknown avatar".into());
    };
    let bytes = n
        .profile_photo_bytes(account, &revision)
        .map_err(err)?
        .ok_or("unknown avatar")?;
    if !st.is_open(&space) {
        return Err("session retired".into());
    }
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
/// Returns the new event's id (the UI swaps its pending bubble for it).
#[allow(clippy::too_many_arguments)]
async fn send(
    st: State<'_, App>,
    space: String,
    chat: String,
    text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    sticker: Option<String>,
    preview: Option<bool>,
) -> R<String> {
    do_send(
        &st.node_in(&space)?,
        chat,
        text,
        reply_to,
        mentions,
        sticker,
        preview,
    )
    .await
}

async fn do_send(
    n: &Arc<Node>,
    chat: String,
    text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    sticker: Option<String>,
    preview: Option<bool>,
) -> R<String> {
    let r = reply_to.map(|r| unhex(&r)).transpose()?;
    let chat = chat_of(n, &chat)?;
    if let Some(id) = sticker {
        return Ok(hex(&n.send_sticker(&chat, &id, &text, r).map_err(err)?.id));
    }
    // Members who left since are simply not mentioned.
    let m = mentions.unwrap_or_default();
    let m = m
        .iter()
        .filter_map(|m| chat_of(n, m).ok()?)
        .map(|k| n.account_of(&k))
        .collect();
    let ev = n.send_mention(&chat, &text, r, m).map_err(err)?;
    // Only we touch the site; the preview then travels as an event of its own.
    if let (true, Some(url)) = (preview.unwrap_or(true), first_url(&text)) {
        let (n, id) = (n.clone(), ev.id);
        tokio::spawn(async move {
            if let Some(p) = fetch_preview(&url).await {
                let _ = n.link_preview(id, p);
            }
        });
    }
    Ok(hex(&ev.id))
}

/// «Отправить позже»: kept in this device's database, sent by `scheduled_loop` once due.
#[derive(Serialize, Deserialize, Clone)]
struct Sched {
    id: u64,
    chat: String,
    text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    /// Unix milliseconds.
    at: u64,
}

static SCHED: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Read-modify-write of the list under a lock; `f` returns what to hand back.
fn sched_edit<T>(n: &Node, f: impl FnOnce(&mut Vec<Sched>) -> T) -> R<T> {
    let _g = SCHED.lock().unwrap();
    let mut v: Vec<Sched> = n
        .local_get("scheduled")
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let r = f(&mut v);
    n.local_set(
        "scheduled",
        &serde_json::to_vec(&v).map_err(|e| e.to_string())?,
    )
    .map_err(err)?;
    Ok(r)
}

async fn send_sched(n: &Arc<Node>, s: Sched) -> R<()> {
    do_send(n, s.chat, s.text, s.reply_to, s.mentions, None, None)
        .await
        .map(|_| ())
}

/// Sends what is due (at start: what came due while the app was closed), then every 20 s.
async fn scheduled_loop(app: AppHandle, node: std::sync::Weak<Node>, space: String) {
    loop {
        let Some(n) = node.upgrade() else { return };
        if !app.state::<App>().is_open(&space) {
            return;
        }
        let now = now_ms();
        let due = sched_edit(&n, |v| {
            let (due, rest) = v.drain(..).partition(|s| s.at <= now);
            *v = rest;
            due
        })
        .unwrap_or_default();
        let mut failed = vec![];
        for s in due {
            if send_sched(&n, s.clone()).await.is_err() {
                failed.push(s);
            }
        }
        if !failed.is_empty() {
            // Not lost: the chat may be gone or the node closing; retried on the next round.
            let _ = sched_edit(&n, |v| v.extend(failed));
        }
        let _ = app.emit("scheduled-changed", &space);
        drop(n);
        tokio::time::sleep(std::time::Duration::from_secs(20)).await;
    }
}

#[tauri::command]
fn schedule_send(
    st: State<App>,
    chat: String,
    text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    at: u64,
) -> R<()> {
    let n = st.node()?;
    sched_edit(&n, |v| {
        let mut id = now_ms();
        while v.iter().any(|s| s.id == id) {
            id += 1;
        }
        v.push(Sched {
            id,
            chat,
            text,
            reply_to,
            mentions,
            at,
        });
    })
}

#[tauri::command]
fn scheduled(st: State<App>, chat: String) -> R<Vec<Sched>> {
    let n = st.node()?;
    let mut l = sched_edit(&n, |v| {
        v.iter()
            .filter(|s| s.chat == chat)
            .cloned()
            .collect::<Vec<_>>()
    })?;
    l.sort_by_key(|s| s.at);
    Ok(l)
}

#[tauri::command]
fn cancel_scheduled(st: State<App>, id: u64) -> R<()> {
    let n = st.node()?;
    sched_edit(&n, |v| v.retain(|s| s.id != id))
}

#[tauri::command]
async fn send_scheduled_now(st: State<'_, App>, id: u64) -> R<()> {
    let n = st.node()?;
    let s = sched_edit(&n, |v| {
        v.iter().position(|s| s.id == id).map(|i| v.remove(i))
    })?;
    if let Some(s) = s
        && let Err(e) = send_sched(&n, s.clone()).await
    {
        let _ = sched_edit(&n, |v| v.push(s));
        return Err(e);
    }
    Ok(())
}

fn first_url(text: &str) -> Option<String> {
    let w = text
        .split_whitespace()
        .find(|w| w.starts_with("http://") || w.starts_with("https://"))?;
    Some(w.trim_end_matches(['.', ',', ')', '!', '?', ';']).into())
}

async fn fetch_preview(url: &str) -> Option<mycel_core::LinkPreview> {
    let page = mycel_core::preview::fetch_page(url).await.ok()?;
    if page.title.is_empty() && page.desc.is_empty() {
        return None;
    }
    let image = match page.image {
        Some(i) => match mycel_core::preview::fetch_bytes(&i, 2_000_000).await {
            Ok((_, b)) => mycel_media::thumb(&b).ok().filter(|t| t.len() <= 40_000),
            Err(_) => None,
        },
        None => None,
    };
    Some(mycel_core::LinkPreview {
        url: url.into(),
        title: page.title,
        desc: page.desc,
        image,
    })
}

/// A link card's tap: only web addresses go to the system browser.
#[tauri::command]
async fn open_link(app: AppHandle, url: String) -> R<()> {
    use tauri_plugin_opener::OpenerExt;
    let safe = web::checked(&url)?;
    app.opener()
        .open_url(safe.as_str(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn edit(st: State<'_, App>, id: String, text: String) -> R<()> {
    st.node()?.edit(unhex(&id)?, &text).map_err(err)?;
    Ok(())
}

/// Several at once (selection mode); stops at the first refusal.
#[tauri::command]
async fn delete(st: State<'_, App>, ids: Vec<String>, all: bool) -> R<()> {
    let n = &st.node()?;
    for id in ids {
        n.delete(unhex(&id)?, all).map_err(err)?;
    }
    Ok(())
}

/// To any chat: `to` is "" or a member's short id (a 1:1 chat is opened if there is none).
#[tauri::command]
async fn forward(st: State<'_, App>, ids: Vec<String>, to: String) -> R<()> {
    let n = &st.node()?;
    let to = chat_of(n, &to)?;
    if let Some(p) = to {
        n.open_dm(p).map_err(err)?;
    }
    let ids: Vec<_> = ids.iter().map(|i| unhex(i)).collect::<R<_>>()?;
    n.forward(&ids, &to).map_err(err)
}

/// «Автоудаление»: the chat's timer in seconds (0 = off).
#[tauri::command]
async fn timer(st: State<'_, App>, chat: String) -> R<u32> {
    let n = &st.node()?;
    n.timer(&chat_of(n, &chat)?).map_err(err)
}

#[tauri::command]
async fn set_timer(st: State<'_, App>, chat: String, secs: u32) -> R<()> {
    let n = &st.node()?;
    n.set_timer(&chat_of(n, &chat)?, secs).map_err(err)?;
    Ok(())
}

#[tauri::command]
async fn pin(st: State<'_, App>, id: String, pinned: bool) -> R<()> {
    st.node()?.pin(unhex(&id)?, pinned).map_err(err)?;
    Ok(())
}

/// Starts a poll; returns its id.
#[tauri::command]
async fn send_poll(
    st: State<'_, App>,
    chat: String,
    question: String,
    options: Vec<String>,
    multi: bool,
    anonymous: bool,
) -> R<String> {
    let n = &st.node()?;
    let chat = chat_of(n, &chat)?;
    let ev = n.send_poll(&chat, &question, options, multi, anonymous);
    Ok(hex(&ev.map_err(err)?.id))
}

/// Own choices in a poll (empty takes the vote back).
#[tauri::command]
async fn vote(st: State<'_, App>, id: String, choices: Vec<u8>) -> R<()> {
    st.node()?.vote(unhex(&id)?, choices).map_err(err)?;
    Ok(())
}

#[tauri::command]
async fn close_poll(st: State<'_, App>, id: String) -> R<()> {
    st.node()?.close_poll(unhex(&id)?).map_err(err)?;
    Ok(())
}

/// Toggles own reaction `emoji`.
#[tauri::command]
async fn react(st: State<'_, App>, id: String, emoji: String) -> R<()> {
    st.node()?.react(unhex(&id)?, &emoji).map_err(err)?;
    Ok(())
}

/// A picked file ready to send; `tmp` marks a re-encoded copy to remove afterwards.
struct Prepared {
    kind: MediaKind,
    src: PathBuf,
    meta: BlobRef,
    tmp: bool,
}

/// Photos are re-encoded (no EXIF) unless `original`, then they go as a file.
async fn prepare(n: &Node, path: String, original: bool) -> R<Prepared> {
    let src = PathBuf::from(path);
    let name = src.file_name().map(|s| s.to_string_lossy().into_owned());
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mime = mime_of(&ext);
    n.check_size(&src).map_err(err)?;
    // GIF / animated WebP: as they are, shown as a picture that moves.
    let head = {
        use std::io::Read;
        let mut h = [0u8; 21];
        let got = std::fs::File::open(&src)
            .and_then(|f| f.take(21).read(&mut h))
            .unwrap_or(0);
        h[..got].to_vec()
    };
    if !original && matches!(ext.as_str(), "gif" | "webp") && mycel_media::animated(&head) {
        let s = src.clone();
        let (dims, hash) = tauri::async_runtime::spawn_blocking(move || mycel_media::still(&s))
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?;
        let mut meta = blob_meta(mime, name);
        meta.preview = Some(Preview::Blurhash(hash));
        meta.dims = Some(dims);
        return Ok(Prepared {
            kind: MediaKind::Photo,
            src,
            meta,
            tmp: false,
        });
    }
    if !original && matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
        let s = src.clone();
        let ph = tauri::async_runtime::spawn_blocking(move || mycel_media::photo(&s))
            .await
            .map_err(|e| e.to_string())?
            .map_err(err)?;
        let tmp = tmp_file("webp");
        std::fs::write(&tmp, &ph.webp).map_err(|e| e.to_string())?;
        let mut meta = blob_meta("image/webp", name.map(|n| format!("{n}.webp")));
        meta.preview = Some(Preview::Blurhash(ph.blurhash));
        meta.dims = Some(ph.dims);
        return Ok(Prepared {
            kind: MediaKind::Photo,
            src: tmp,
            meta,
            tmp: true,
        });
    }
    let kind = if mime.starts_with("video/") {
        MediaKind::Video
    } else {
        MediaKind::File
    };
    #[cfg_attr(not(any(target_os = "android", windows)), allow(unused_mut))]
    let mut p = Prepared {
        kind,
        src,
        meta: blob_meta(mime, name),
        tmp: false,
    };
    // Android: Media3 (Video.kt); Windows: MediaTranscoder (video_win.rs). Linux/macOS send it as is.
    #[cfg(any(target_os = "android", windows))]
    if !original && kind == MediaKind::Video {
        let (out, poster) = (tmp_file("mp4"), tmp_file("jpg"));
        let (from, o, po) = (p.src.clone(), out.clone(), poster.clone());
        let r = tauri::async_runtime::spawn_blocking(move || video_prepare(&from, &o, &po))
            .await
            .map_err(|e| e.to_string())?;
        // Failing to prepare a video must not block sending it.
        if let Ok(r) = r {
            let mut it = r.split(',');
            let compressed = it.next() == Some("c");
            let dims = (|| Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?)))();
            p.meta.dims = dims;
            p.meta.preview = mycel_media::blurhash_file(&poster)
                .ok()
                .map(Preview::Blurhash);
            if compressed {
                p.meta.mime = "video/mp4".into();
                p.meta.name = p.meta.name.map(|n| format!("{n}.mp4"));
                p.src = out.clone();
                p.tmp = true;
            }
        }
        let _ = std::fs::remove_file(&poster);
        if !p.tmp {
            let _ = std::fs::remove_file(&out);
        }
    }
    Ok(p)
}

#[cfg(windows)]
use video_win::prepare as video_prepare;

/// Android: poster + re-encode through Video.kt; "c,W,H" / "o,W,H" (see there).
#[cfg(target_os = "android")]
fn video_prepare(from: &Path, to: &Path, poster: &Path) -> Result<String, String> {
    vault::with_class("org.mycel.app.Video", |env, class, ctx| {
        use jni::objects::{JObject, JString, JValue};
        let s = [from, to, poster]
            .map(|p| env.new_string(p.to_string_lossy()).map(JObject::from))
            .into_iter()
            .collect::<jni::errors::Result<Vec<_>>>()?;
        let r = env
            .call_static_method(
                class,
                "prepare",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[
                    JValue::Object(ctx),
                    JValue::Object(&s[0]),
                    JValue::Object(&s[1]),
                    JValue::Object(&s[2]),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(r))?))
    })
}

/// 📎 / drag-and-drop: photos and videos first, up to 10 per album, then the other files.
/// `caption` goes with the first one. Returns the last event's id.
#[tauri::command]
async fn send_files(
    st: State<'_, App>,
    space: String,
    chat: String,
    paths: Vec<String>,
    original: bool,
    caption: String,
    sticker: Option<bool>,
) -> R<String> {
    let n = &st.node_in(&space)?;
    let chat = &chat_of(n, &chat)?;
    let mut files = vec![];
    let sent = async {
        // Everything is prepared before anything goes out: an unreadable file sends nothing.
        for p in paths {
            let mut f = prepare(n, p, original).await?;
            // One's own sticker: a picture with this mime parameter, shown without a bubble.
            if sticker == Some(true) && f.kind == MediaKind::Photo {
                f.meta.mime.push_str(";sticker");
            }
            files.push(f);
        }
        // Stable: the picked order stays within the media and within the files.
        files.sort_by_key(|f| f.kind == MediaKind::File);
        let media = files.iter().filter(|f| f.kind != MediaKind::File).count();
        let mut caption = Some(caption.trim().to_owned()).filter(|c| !c.is_empty());
        let (mut album, mut last) = (String::new(), None);
        for (i, f) in files.iter().enumerate() {
            if !st.is_open(&space) {
                return Err("session retired".into());
            }
            let mut meta = f.meta.clone();
            // A lone item (one picked, or the 11th) is not an album.
            if i < media && media.min(i / 10 * 10 + 10) - i / 10 * 10 > 1 {
                if i % 10 == 0 {
                    album = mycel_core::new_album().map_err(err)?;
                }
                meta.set_album(&album);
            }
            let ev = n.send_media(chat, f.kind, &f.src, meta, caption.take());
            last = Some(hex(&ev.await.map_err(err)?.id));
        }
        last.ok_or_else(|| "no files".to_string())
    }
    .await;
    for f in files.iter().filter(|f| f.tmp) {
        let _ = std::fs::remove_file(&f.src);
    }
    sent
}

/// Raw IPC body; Android's IPC delivers a Uint8Array as a JSON array of numbers instead.
fn body<'a>(request: &'a tauri::ipc::Request<'_>) -> R<std::borrow::Cow<'a, [u8]>> {
    match request.body() {
        tauri::ipc::InvokeBody::Raw(d) => Ok(d.into()),
        tauri::ipc::InvokeBody::Json(v) => serde_json::from_value::<Vec<u8>>(v.clone())
            .map(Into::into)
            .map_err(|e| e.to_string()),
    }
}

/// `space/chat` the user looks at (focused window, chat on screen); empty when none.
struct OpenChat(Mutex<String>);
struct NotificationSound(AtomicBool);

#[cfg(windows)]
fn incoming_sound_path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|p| p.join("incoming-notification-sound"))
}

#[tauri::command]
fn set_notification_sound(app: AppHandle, enabled: bool) {
    app.state::<NotificationSound>()
        .0
        .store(enabled, Ordering::Relaxed);
    // Mirror the existing WebView choice for later cold launches. Until a
    // pre-upgrade preference has been read, err on the side of silence.
    #[cfg(windows)]
    if let Some(path) = incoming_sound_path(&app)
        && let Some(parent) = path.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        let _ = std::fs::write(
            path,
            if enabled {
                b"on".as_slice()
            } else {
                b"off".as_slice()
            },
        );
    }
}

#[tauri::command]
fn set_open_chat(app: AppHandle, st: State<App>, space: String, chat: String) {
    if !st.is_open(&space)
        || (!chat.is_empty() && chat.split_once('/').is_none_or(|(s, _)| s != space))
    {
        return;
    }
    #[cfg(windows)]
    if !chat.is_empty() {
        windows_notifications::dismiss(&app, chat.clone(), None);
    }
    *app.state::<OpenChat>().0.lock().unwrap() = chat;
}

#[tauri::command]
fn set_visible(app: AppHandle, v: bool) {
    shown(&app, v);
}

/// The Tor client's folder while «Скрывать IP через Tor» is on (off by default).
fn tor_dir(root: &Path) -> Option<PathBuf> {
    root.join("tor_on").exists().then(|| root.join("tor"))
}

/// Turns Tor on or off (`on` None: just tells); the UI then reopens the space to apply it.
#[tauri::command]
fn tor(app: AppHandle, on: Option<bool>) -> R<bool> {
    let f = data_dir(&app)?.join("tor_on");
    match on {
        Some(true) => std::fs::write(&f, b"").map_err(|e| e.to_string())?,
        Some(false) if f.exists() => std::fs::remove_file(&f).map_err(|e| e.to_string())?,
        _ => {}
    }
    Ok(f.exists())
}

/// Settings → «Конфиденциальность».
#[tauri::command]
async fn privacy(st: State<'_, App>) -> R<Privacy> {
    Ok(st.node()?.privacy())
}

#[tauri::command]
async fn set_privacy(app: AppHandle, st: State<'_, App>, privacy: Privacy) -> R<()> {
    let (n, space) = st.open()?;
    let refresh = n.privacy().read_receipts != privacy.read_receipts;
    n.set_privacy(privacy).map_err(err)?;
    if refresh {
        // Hide existing DM confirmations now, rather than waiting for the next message.
        let _ = app.emit("history-changed", &space);
    }
    Ok(())
}

/// A file picked in the WebView (Android has no paths): raw body saved as temp/`name`; returns the path for `send_files`.
#[tauri::command]
fn stash(request: tauri::ipc::Request<'_>) -> R<String> {
    let data = &body(&request)?;
    // Header values are ASCII: the UI sends encodeURIComponent(name).
    let name = request.headers().get("name").and_then(|v| v.to_str().ok());
    let name = percent_encoding::percent_decode_str(name.unwrap_or("file")).decode_utf8_lossy();
    // Only the last path part: the name comes from the WebView.
    let name = Path::new(name.as_ref()).file_name().ok_or("bad name")?;
    let p = std::env::temp_dir().join(name);
    std::fs::write(&p, data).map_err(|e| e.to_string())?;
    Ok(p.display().to_string())
}

/// One's own stickers (pictures added in the sticker panel), on this device only.
fn my_stickers_dir(app: &AppHandle) -> R<PathBuf> {
    let d = std::path::absolute(data_dir(app)?.join("my-stickers")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let _ = app.asset_protocol_scope().allow_directory(&d, false);
    Ok(d)
}

/// Their files, oldest first.
#[tauri::command]
fn my_stickers(app: AppHandle) -> R<Vec<String>> {
    let mut l: Vec<_> = std::fs::read_dir(my_stickers_dir(&app)?)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .collect();
    l.sort();
    Ok(l.into_iter().map(|p| p.display().to_string()).collect())
}

/// A picture from the WebView (raw body): an animation is kept as it is, a still one becomes a 512 px WebP.
#[tauri::command]
async fn my_sticker_add(app: AppHandle, request: tauri::ipc::Request<'_>) -> R<String> {
    let data = body(&request)?.into_owned();
    if data.len() > 5 << 20 {
        return Err("Стикер больше 5 МБ".into());
    }
    let dir = my_stickers_dir(&app)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let (to, bytes) = if mycel_media::animated(&data) {
        let ext = if data.starts_with(b"GIF8") {
            "gif"
        } else {
            "webp"
        };
        (dir.join(format!("{stamp}.{ext}")), data)
    } else {
        let tmp = tmp_file("img");
        std::fs::write(&tmp, &data).map_err(|e| e.to_string())?;
        let t = tmp.clone();
        let webp = tauri::async_runtime::spawn_blocking(move || mycel_media::sticker(&t))
            .await
            .map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(&tmp);
        (
            dir.join(format!("{stamp}.webp")),
            webp.map_err(|_| "Это не картинка")?,
        )
    };
    std::fs::write(&to, bytes).map_err(|e| e.to_string())?;
    Ok(to.display().to_string())
}

#[tauri::command]
fn my_sticker_remove(app: AppHandle, path: String) -> R<()> {
    let p = Path::new(&path);
    // Only a file of that folder: the path comes from the WebView.
    if p.parent() != Some(my_stickers_dir(&app)?.as_path()) {
        return Err("bad path".into());
    }
    std::fs::remove_file(p).map_err(|e| e.to_string())
}

/// A recording from the WebView (raw body); headers: chat, kind (voice|videonote), mime, duration, wave (csv).
#[tauri::command]
async fn send_rec(st: State<'_, App>, request: tauri::ipc::Request<'_>) -> R<String> {
    let data = &body(&request)?;
    let h = |k: &str| {
        request
            .headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    };
    let n = &st.node_in(&h("space"))?;
    let kind = if h("kind") == "videonote" {
        MediaKind::VideoNote
    } else {
        MediaKind::Voice
    };
    let mime = h("mime");
    let mut m = blob_meta(&mime, None);
    m.duration_ms = h("duration").parse().ok();
    if kind == MediaKind::Voice && (data.is_empty() || m.duration_ms.is_none_or(|ms| ms < 500)) {
        return Err("Голосовое сообщение короче 0,5 секунды".into());
    }
    let wave: Vec<u8> = h("wave")
        .split(',')
        .filter_map(|v| v.parse().ok())
        .collect();
    if !wave.is_empty() {
        m.preview = Some(Preview::Waveform(wave));
    }
    let chat = chat_of(n, &h("chat"))?;
    let tmp = tmp_file("rec");
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    let r = n.send_media(&chat, kind, &tmp, m, None).await;
    let _ = std::fs::remove_file(&tmp);
    Ok(hex(&r.map_err(err)?.id))
}

#[derive(Serialize, Clone)]
struct Progress {
    space: String,
    id: String,
    done: u64,
}

/// Downloads (resuming) and decrypts a media message; emits `progress`; returns the file path.
#[tauri::command]
async fn fetch_media(app: AppHandle, st: State<'_, App>, space: String, id: String) -> R<String> {
    let n = &st.node_in(&space)?;
    let (ev, b) = find_media(n, &id)?;
    let mut last = 0;
    n.fetch(&b, ev.author_device, |done| {
        // ~1% steps keep the IPC quiet.
        if done.saturating_sub(last) > b.size / 100 && st.is_open(&space) {
            last = done;
            let _ = app.emit(
                "progress",
                Progress {
                    space: space.clone(),
                    id: id.clone(),
                    done,
                },
            );
        }
    })
    .await
    .map_err(err)?;
    let _session = session::ACCESS.foreground().await;
    if !st.is_open(&space) {
        return Err("session retired".into());
    }
    let p = n.media_path(&b).await.map_err(err)?;
    Ok(p.display().to_string())
}

#[tauri::command]
async fn save_media(st: State<'_, App>, id: String, to: String) -> R<()> {
    let n = &st.node()?;
    let p = n.media_path(&find_media(n, &id)?.1).await.map_err(err)?;
    #[cfg(target_os = "android")]
    if to.starts_with("content://") {
        return vault::with_class("org.mycel.app.Save", |env, class, ctx| {
            use jni::objects::{JObject, JValue};
            let from = JObject::from(env.new_string(p.to_string_lossy())?);
            let to = JObject::from(env.new_string(&to)?);
            env.call_static_method(
                class,
                "copy",
                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Object(ctx),
                    JValue::Object(&from),
                    JValue::Object(&to),
                ],
            )?;
            Ok(())
        });
    }
    std::fs::copy(p, to).map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_media(st: State<'_, App>, id: String) -> R<()> {
    let n = &st.node()?;
    let (_, b) = find_media(n, &id)?;
    let p = n.media_path(&b).await.map_err(err)?;
    #[cfg(target_os = "android")]
    let r = vault::with_class("org.mycel.app.Save", |env, class, ctx| {
        use jni::objects::{JObject, JValue};
        let from = JObject::from(env.new_string(p.to_string_lossy())?);
        let name = JObject::from(env.new_string(b.name.clone().unwrap_or_default())?);
        env.call_static_method(
            class,
            "open",
            "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&from),
                JValue::Object(&name),
            ],
        )?;
        Ok(())
    })
    .map_err(|_| "Не удалось открыть файл".to_string());
    #[cfg(not(target_os = "android"))]
    let r = tauri_plugin_opener::open_path(p, None::<&str>).map_err(|e| e.to_string());
    r
}

/// Android "Сохранить": copies the file to Pictures, Movies or Downloads (MediaStore, Save.kt).
/// Returns that folder. Desktop saves through the save dialog instead (`save_media`).
#[tauri::command]
async fn save_download(st: State<'_, App>, id: String) -> R<String> {
    let n = &st.node()?;
    let (_, b) = find_media(n, &id)?;
    let p = n.media_path(&b).await.map_err(err)?;
    #[cfg(target_os = "android")]
    let r = {
        let name = b.name.clone().unwrap_or_else(|| {
            format!("mycel.{}", b.mime.split(['/', ';']).nth(1).unwrap_or("bin"))
        });
        vault::with_class("org.mycel.app.Save", |env, class, ctx| {
            use jni::objects::{JObject, JString, JValue};
            let from = JObject::from(env.new_string(p.to_string_lossy())?);
            let name_j = JObject::from(env.new_string(&name)?);
            let mime = JObject::from(env.new_string(&b.mime)?);
            let out = env
                .call_static_method(
                    class,
                    "download",
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                    &[
                        JValue::Object(ctx),
                        JValue::Object(&from),
                        JValue::Object(&name_j),
                        JValue::Object(&mime),
                    ],
                )?
                .l()?;
            let s: String = env.get_string(&JString::from(out))?.into();
            Ok(s)
        })
        .map_err(|_| "Не удалось сохранить файл".to_string())
    };
    #[cfg(not(target_os = "android"))]
    let r: R<String> = {
        let _ = p;
        Err("Сохранение в папку только на Android".to_string())
    };
    r
}

/// Short haptic tick (voice recording), Android only (Haptics.kt): `navigator.vibrate` gave no feedback there.
#[tauri::command]
fn vibrate(ms: u32) {
    #[cfg(target_os = "android")]
    let _ = vault::with_class("org.mycel.app.Haptics", |env, class, ctx| {
        use jni::objects::JValue;
        env.call_static_method(
            class,
            "vibrate",
            "(Landroid/content/Context;J)V",
            &[JValue::Object(ctx), JValue::Long(ms.into())],
        )?;
        Ok(())
    });
    #[cfg(not(target_os = "android"))]
    let _ = ms;
}

/// None reads the last observed window insets. A request only acknowledges
/// dispatch; Android reports actual visibility separately via composer-ime.
#[tauri::command]
fn composer_ime(show: Option<bool>) -> R<bool> {
    #[cfg(target_os = "android")]
    return vault::with_class("org.mycel.app.ComposerIme", |env, class, _| {
        use jni::objects::JValue;
        match show {
            Some(value) => env
                .call_static_method(class, "request", "(Z)Z", &[JValue::Bool(value.into())])?
                .z(),
            None => env.call_static_method(class, "visible", "()Z", &[])?.z(),
        }
    });
    #[cfg(not(target_os = "android"))]
    {
        let _ = show;
        Ok(false)
    }
}

#[tauri::command]
fn android_notification_settings(action: String) -> R<String> {
    #[cfg(target_os = "android")]
    if !matches!(
        action.as_str(),
        "test"
            | "soundStatus"
            | "backgroundStatus"
            | "vendorStatus"
            | "autostart"
            | "battery"
            | "status"
            | "floating"
            | "wake"
            | "system"
    ) {
        return Err("Неизвестная настройка уведомлений".into());
    }
    #[cfg(target_os = "android")]
    return vault::with_class("org.mycel.app.NotificationSettings", |env, class, ctx| {
        use jni::objects::{JString, JValue};
        let args = [JValue::Object(ctx)];
        if !matches!(
            action.as_str(),
            "test"
                | "soundStatus"
                | "backgroundStatus"
                | "vendorStatus"
                | "autostart"
                | "battery"
                | "status"
        ) {
            let method = match action.as_str() {
                "floating" => "openFloating",
                "wake" => "openWake",
                _ => "open", // checked above; "system"
            };
            env.call_static_method(class, method, "(Landroid/content/Context;)V", &args)?;
            return Ok(String::new());
        }
        let message: JString = env
            .call_static_method(
                class,
                &action,
                "(Landroid/content/Context;)Ljava/lang/String;",
                &args,
            )?
            .l()?
            .into();
        Ok(env.get_string(&message)?.into())
    });
    #[cfg(not(target_os = "android"))]
    {
        let _ = action;
        Err("Настройки уведомлений доступны на Android".into())
    }
}

#[tauri::command]
fn android_background_mode(enabled: Option<bool>) -> R<bool> {
    #[cfg(target_os = "android")]
    return vault::with_class("org.mycel.app.NotificationSettings", |env, class, ctx| {
        use jni::objects::JValue;
        env.call_static_method(
            class,
            "backgroundMode",
            "(Landroid/content/Context;I)Z",
            &[
                JValue::Object(ctx),
                JValue::Int(enabled.map(i32::from).unwrap_or(-1)),
            ],
        )?
        .z()
    });
    #[cfg(not(target_os = "android"))]
    {
        let _ = enabled;
        Ok(false)
    }
}

/// Voice note by the system recorder (Voice.kt), Android only: starts at once; returns the mime type.
#[tauri::command]
fn voice_start() -> R<String> {
    #[cfg(target_os = "android")]
    return vault::with_class("org.mycel.app.Voice", |env, class, ctx| {
        use jni::objects::{JString, JValue};
        let s: JString = env
            .call_static_method(
                class,
                "start",
                "(Landroid/content/Context;)Ljava/lang/String;",
                &[JValue::Object(ctx)],
            )?
            .l()?
            .into();
        Ok(env.get_string(&s)?.into())
    });
    #[cfg(not(target_os = "android"))]
    Err("android only".into())
}

/// Stops the voice note: its bytes (`keep`), or nothing (cancelled / too short).
#[tauri::command]
fn voice_stop(keep: bool) -> R<tauri::ipc::Response> {
    #[cfg(target_os = "android")]
    let path: String = vault::with_class("org.mycel.app.Voice", |env, class, _| {
        use jni::objects::JString;
        let s: JString = env
            .call_static_method(class, "stop", "()Ljava/lang/String;", &[])?
            .l()?
            .into();
        Ok(env.get_string(&s)?.into())
    })?;
    #[cfg(not(target_os = "android"))]
    let path = String::new();
    if path.is_empty() {
        return Ok(tauri::ipc::Response::new(Vec::<u8>::new()));
    }
    let data = if keep {
        std::fs::read(&path).map_err(|e| e.to_string())?
    } else {
        vec![]
    };
    let _ = std::fs::remove_file(&path);
    Ok(tauri::ipc::Response::new(data))
}

/// Peak level of the voice note since the last call, 0..32767.
#[tauri::command]
fn voice_level() -> i32 {
    #[cfg(target_os = "android")]
    return vault::with_class("org.mycel.app.Voice", |env, class, _| {
        env.call_static_method(class, "level", "()I", &[])?.i()
    })
    .unwrap_or(0);
    #[cfg(not(target_os = "android"))]
    0
}

/// Calls tab: newest first.
#[tauri::command]
async fn calls_list(st: State<'_, App>) -> R<Vec<CallView>> {
    let n = &st.node()?;
    let mut list = vec![None];
    list.extend(n.dms().map_err(err)?.into_iter().map(Some));
    let mut unique: HashMap<String, CallView> = HashMap::new();
    for c in list {
        let hist = n.history(&c).map_err(err)?;
        for row in calls(n, &hist, &chat_id(&c)).into_values() {
            match unique.entry(row.id.clone()) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(row);
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let current = slot.get_mut();
                    current.active |= row.active;
                    current.missed &= row.missed;
                    current.video |= row.video;
                    if current.duration_ms.is_none() {
                        current.duration_ms = row.duration_ms;
                    }
                    if row.ts < current.ts {
                        current.ts = row.ts;
                        current.event_id = row.event_id;
                        current.author = row.author;
                        current.chat = row.chat;
                        current.mine = row.mine;
                    }
                }
            }
        }
    }
    let mut v: Vec<_> = unique.into_values().collect();
    v.sort_by_key(|c| std::cmp::Reverse(c.ts));
    Ok(v)
}

/// 📞/📹: sends an Offer to a chat (space chat: group call; 1:1 chat: just that member); returns the call id.
#[tauri::command]
async fn call_start(st: State<'_, App>, chat: String, video: bool) -> R<String> {
    let n = &st.node()?;
    if st.call_node()?.call_id().is_some() || n.call_busy().await {
        return Err("Аккаунт уже участвует в звонке".into());
    }
    Ok(hex(&n
        .call_offer(&chat_of(n, &chat)?, video)
        .map_err(err)?
        .0))
}

#[tauri::command]
/// Returns the other participant accounts already in the call (short ids).
async fn call_accept(st: State<'_, App>, id: String, space: String) -> R<Vec<String>> {
    let (n, current) = st.open()?;
    if current != space {
        return Err("Откройте аккаунт, на который поступил звонок".into());
    }
    let id = call_id(&id)?;
    if st.call_node()?.call_id().is_some() || n.call_busy().await {
        return Err("Аккаунт уже участвует в звонке".into());
    }
    if !st.node().is_ok_and(|open| Arc::ptr_eq(&open, &n)) {
        return Err("Аккаунт звонка закрыт".into());
    }
    n.call_accept(id).map_err(err)?;
    let me = n.account();
    let others = n.call_members(id).map_err(err)?;
    let mut accounts: Vec<_> = others
        .iter()
        .map(|m| n.account_of(m))
        .filter(|m| *m != me)
        .map(|m| short(&m))
        .collect();
    accounts.sort_unstable();
    accounts.dedup();
    Ok(accounts)
}

/// Invites the members of `chat` to the call we are in (people outside the call's chat too).
#[tauri::command]
async fn call_invite(st: State<'_, App>, chat: String) -> R<()> {
    let n = &st.call_node()?;
    n.call_invite(&chat_of(n, &chat)?).map(|_| ()).map_err(err)
}

#[tauri::command]
async fn call_reject(st: State<'_, App>, id: String, space: String) -> R<()> {
    let (node, current) = st.open()?;
    if current != space {
        return Err("Аккаунт звонка закрыт".into());
    }
    node.call_reject(call_id(&id)?).map(|_| ()).map_err(err)
}

/// The user is typing (`voice`: recording) in `chat`; the core throttles to once per 3 s.
#[tauri::command]
async fn typing(st: State<'_, App>, chat: String, voice: bool) -> R<()> {
    let n = &st.node()?;
    n.typing(&chat_of(n, &chat)?, voice).map_err(err)
}

#[tauri::command]
async fn call_end(st: State<'_, App>) -> R<()> {
    let _owner = session::ACCESS.foreground().await;
    if st.1.lock().unwrap().is_some() {
        st.end_bg().await;
        return Ok(());
    }
    st.node()?.call_end().map(|_| ()).map_err(err)
}

#[derive(Serialize)]
struct CallSession {
    id: String,
    waiting_ms: Option<u64>,
}

#[tauri::command]
async fn call_session(st: State<'_, App>) -> R<Option<CallSession>> {
    Ok(st
        .call_node()?
        .call_session()
        .map(|(id, waiting)| CallSession {
            id: hex(&id),
            waiting_ms: waiting.map(|d| d.as_millis() as u64),
        }))
}

#[tauri::command]
async fn call_answered_elsewhere(st: State<'_, App>, space: String) -> R<bool> {
    let (node, current) = st.open()?;
    Ok(current == space && node.call_busy().await)
}

/// One encoded frame from the WebView (raw body); header `kind`: 0 audio, 1 video key, 2 video delta.
#[tauri::command]
async fn call_send(st: State<'_, App>, request: tauri::ipc::Request<'_>) -> R<()> {
    let data = &body(&request)?;
    let kind = request
        .headers()
        .get("kind")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .ok_or("no kind")?;
    st.call_node()?.call_send(kind, data).map_err(err)
}

/// Incoming frames go to `ch` as raw bytes: kind (1), sender short id (4), seq (8, BE), data.
#[tauri::command]
async fn call_listen(st: State<'_, App>, ch: Channel<InvokeResponseBody>, space: String) -> R<()> {
    let (node, current) = st.open()?;
    if current != space {
        return Err("Аккаунт звонка закрыт".into());
    }
    let mut rx = node.call_frames();
    tauri::async_runtime::spawn(async move {
        while let Some(f) = rx.recv().await {
            let mut b = vec![f.kind];
            b.extend_from_slice(&f.from[..4]);
            b.extend_from_slice(&f.seq.to_be_bytes());
            b.extend_from_slice(&f.data);
            if ch.send(InvokeResponseBody::Raw(b)).is_err() {
                break;
            }
        }
    });
    Ok(())
}

#[derive(Serialize)]
struct Link {
    id: String,
    account: String,
    rtt: u32,
    loss: f64,
    relay: bool,
}

/// Link quality per participant (short id); the UI shows it and adapts bitrates to the loss.
#[tauri::command]
async fn call_stats(st: State<'_, App>) -> R<Vec<Link>> {
    let node = st.call_node()?;
    Ok(node
        .call_stats()
        .into_iter()
        .map(|l| Link {
            id: hex(&l.peer[..4]),
            account: who(&node, &l.peer),
            rtt: l.rtt_ms,
            loss: l.loss,
            relay: l.relay,
        })
        .collect())
}

#[tauri::command]
async fn members(app: AppHandle, st: State<'_, App>) -> R<Vec<Member>> {
    let (n, space) = &st.open()?;
    let list = spaces::List::load(&data_dir(&app)?).map_err(|e| e.to_string())?;
    let removed = list.space(space).map_or(&[][..], |s| &s.removed);
    let (me, owner) = (n.account(), n.admin().ok());
    let admins = n.admins().unwrap_or_default();
    let mut prof = n.profiles().map_err(err)?;
    // Space members, then contacts added by link (§4.2).
    let mut all = n.members();
    if !all.contains(&me) && all.contains(&n.device_id()) {
        all.push(me);
    }
    for c in n.contacts().map_err(err)? {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    // One row per account: its other devices are not listed (§4.4).
    all.retain(|m| n.account_of(m) == *m);
    Ok(all
        .iter()
        .map(|m| {
            let p = if *m == me {
                prof.remove(&n.device_id()).or_else(|| prof.remove(m))
            } else {
                prof.remove(m)
            };
            let (link, _) = n.link(m);
            let at = n.presence(m);
            Member {
                link: link.map(|r| if r { "relay" } else { "direct" }),
                online: at.online,
                seen: at.seen,
                hidden: at.hidden,
                removed: removed.contains(&short(m)),
                id: short(m),
                me: *m == me,
                admin: admins.contains(m) || (*m == me && admins.contains(&n.device_id())),
                owner: Some(if *m == me { n.device_id() } else { *m }) == owner,
                avatar: p.as_ref().map(|p| p.1.clone()).unwrap_or_default(),
                photo_revision: n.profile_photo_revision(m).ok().flatten(),
                color: p.as_ref().map(|p| p.2),
                name: p.map(|p| p.0).or_else(|| n.directory_contact_name(m)),
            }
        })
        .collect())
}

#[tauri::command]
async fn peers(st: State<'_, App>) -> R<usize> {
    Ok(st.node()?.peers_online())
}

#[tauri::command]
async fn close_space(app: AppHandle, st: State<'_, App>, clear_last: Option<bool>) -> R<()> {
    let _owner = session::ACCESS.foreground().await;
    session::ACCESS.retire();
    st.close().await;
    // Explicitly returning to the account picker is not an automatic resume.
    // A backup restore, on the other hand, deliberately supplies a new last id.
    if clear_last.unwrap_or(false) {
        spaces::List::edit(&data_dir(&app)?, |list| list.last = None).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Deletes a space's data from this device (the space itself lives on with the others).
#[tauri::command]
async fn remove_space(app: AppHandle, st: State<'_, App>, id: String) -> R<()> {
    let _owner = session::ACCESS.foreground().await;
    session::ACCESS.retire();
    let root = data_dir(&app)?;
    if spaces::List::load(&root)
        .map_err(|e| e.to_string())?
        .space(&id)
        .is_none()
    {
        return Ok(());
    }
    if st.is_open(&id) {
        st.close().await;
    }
    if st.1.lock().unwrap().as_ref().is_some_and(|o| o.id == id) {
        st.end_bg().await;
    }
    st.settled(&id).await;
    let mut list = spaces::List::load(&root).map_err(|e| e.to_string())?;
    list.spaces.retain(|s| s.id != id);
    if list.last.as_deref() == Some(id.as_str()) {
        list.last = None;
    }
    list.save(&root).map_err(|e| e.to_string())?;
    vault::forget(&root, &id);
    // Windows keeps files of a closed node open until its last task ends: retry in the background
    // (List::load also retries at start).
    let dir = spaces::dir(&root, &id);
    std::thread::spawn(move || {
        for _ in 0..120 {
            if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    Ok(())
}

/// Settings: remember the open space's password on this device (no password at start).
#[tauri::command]
async fn set_remember(app: AppHandle, st: State<'_, App>, on: bool) -> R<()> {
    let _owner = session::ACCESS.foreground().await;
    let root = data_dir(&app)?;
    let open = st.0.lock().unwrap();
    let o = open.as_ref().ok_or("locked")?;
    if on {
        vault::save(&root, &o.id, &o.password)
    } else {
        vault::forget(&root, &o.id);
        Ok(())
    }
}

#[tauri::command]
async fn change_password(app: AppHandle, st: State<'_, App>, old: String, new: String) -> R<()> {
    let _owner = session::ACCESS.foreground().await;
    let root = data_dir(&app)?;
    let mut open = st.0.lock().unwrap();
    let o = open.as_mut().ok_or("locked")?;
    if o.password != old {
        return Err("Неверный текущий пароль".into());
    }
    o.node.change_password(&new).map_err(err)?;
    o.password = new;
    if vault::load(&root, &o.id).is_some() {
        vault::save(&root, &o.id, &o.password)?;
    }
    Ok(())
}

/// A file the user saves: the picked path, else (Android: the save dialog gives no path) a temp file
/// that `finish` moves into Download.
fn out_path(to: Option<String>, name: &str) -> PathBuf {
    to.map_or_else(
        || {
            if cfg!(target_os = "android") {
                std::env::temp_dir().join(name)
            } else {
                PathBuf::from("/storage/emulated/0/Download").join(name)
            }
        },
        PathBuf::from,
    )
}

/// Android without a picked path: copies the temp `out` (and the files of `dir`, if any) into
/// Download/Mycel through MediaStore (Save.kt; a plain path into Download works from Android 11 only),
/// removes the temps and returns the shown path. Anywhere else `out` is already final.
fn finish(out: &Path, dir: Option<&Path>, given: bool) -> R<String> {
    #[cfg(target_os = "android")]
    if !given {
        let put = |f: &Path, sub: &str| {
            vault::with_class("org.mycel.app.Save", |env, class, ctx| {
                use jni::objects::{JObject, JString, JValue};
                let name = f.file_name().unwrap_or_default().to_string_lossy();
                let s = [f.to_string_lossy().as_ref(), sub, name.as_ref()]
                    .map(|t| env.new_string(t).map(JObject::from))
                    .into_iter()
                    .collect::<jni::errors::Result<Vec<_>>>()?;
                let r = env
                    .call_static_method(
                        class,
                        "toDownloads",
                        "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                        &[
                            JValue::Object(ctx),
                            JValue::Object(&s[0]),
                            JValue::Object(&s[1]),
                            JValue::Object(&s[2]),
                        ],
                    )?
                    .l()?;
                Ok(String::from(env.get_string(&JString::from(r))?))
            })
            .map_err(|_| "Не удалось сохранить файл".to_string())
        };
        if let Some(d) = dir.filter(|d| d.exists()) {
            let sub = d
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            for f in std::fs::read_dir(d).map_err(|e| e.to_string())? {
                put(&f.map_err(|e| e.to_string())?.path(), &sub)?;
            }
            let _ = std::fs::remove_dir_all(d);
        }
        let folder = put(out, "")?;
        let _ = std::fs::remove_file(out);
        return Ok(format!(
            "{folder}/{}",
            out.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    let _ = (dir, given);
    Ok(out.display().to_string())
}

/// Settings → Резервная копия: every space whose password is known (open or remembered) into one
/// `.mycelbak` sealed by `password`. Returns the file and the names of spaces left out.
#[tauri::command]
async fn backup(
    app: AppHandle,
    st: State<'_, App>,
    to: Option<String>,
    password: String,
    media: bool,
    full: bool,
    phrase: bool,
) -> R<(String, Vec<String>)> {
    let root = data_dir(&app)?;
    let password = if phrase {
        vault::load(&root, PHRASE).ok_or("Сначала создайте фразу восстановления")?
    } else {
        password
    };
    if password.is_empty() {
        return Err("Введите пароль".into());
    }
    let list = spaces::List::load(&root).map_err(|e| e.to_string())?;
    let open =
        st.0.lock()
            .unwrap()
            .as_ref()
            .map(|o| (o.id.clone(), o.password.clone()));
    let (mut with, mut without) = (vec![], vec![]);
    for s in list.spaces {
        let pw = match &open {
            Some((id, pw)) if *id == s.id => Some(pw.clone()),
            _ => vault::load(&root, &s.id),
        };
        match pw {
            Some(pw) => with.push((s.name, spaces::dir(&root, &s.id), pw)),
            None => without.push(s.name),
        }
    }
    if with.is_empty() {
        return Err("Откройте аккаунт или пространство перед созданием копии".into());
    }
    let given = to.is_some();
    let out = out_path(to, &format!("mycel-{}.mycelbak", spaces::new_id()));
    let o = out.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let refs: Vec<_> = with
            .iter()
            .map(|(n, d, p)| (n.as_str(), d.as_path(), p.as_str()))
            .collect();
        mycel_core::backup::write(&o, &password, &refs, media, full)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    Ok((finish(&out, None, given)?, without))
}

/// Vault entry of the recovery phrase (never a space id).
const PHRASE: &str = "recovery-phrase";

#[tauri::command]
async fn enable_account_phrase(app: AppHandle, st: State<'_, App>, server: String) -> R<()> {
    let node = st.node()?;
    let phrase =
        vault::load(&data_dir(&app)?, PHRASE).ok_or("Сначала создайте фразу восстановления")?;
    node.dir_enroll_phrase(&server, &phrase)
        .await
        .map_err(directory::dir_err)
}

#[tauri::command]
async fn save_server_history(app: AppHandle, st: State<'_, App>, server: String) -> R<()> {
    let node = st.node()?;
    let root = data_dir(&app)?;
    let phrase = vault::load(&root, PHRASE).ok_or("Сначала создайте фразу восстановления")?;
    let (id, password) = {
        let open = st.0.lock().unwrap();
        let open = open.as_ref().ok_or("Откройте аккаунт")?;
        (open.id.clone(), open.password.clone())
    };
    let list = spaces::List::load(&root).map_err(|e| e.to_string())?;
    let space = list
        .space(&id)
        .filter(|space| !space.archive_only)
        .ok_or("Откройте действующий аккаунт")?;
    let name = space.name.clone();
    let dir = spaces::dir(&root, &id);
    let path = root.join(format!("archive-{}.tmp", spaces::new_id()));
    let write_phrase = phrase.clone();
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        let result = mycel_core::backup::write_text(&path, &write_phrase, (&name, &dir, &password))
            .and_then(|()| {
                anyhow::ensure!(
                    std::fs::metadata(&path)?.len() <= mycel_core::dir::history::MAX_ARCHIVE as u64,
                    "Текстовая копия больше 16 МБ"
                );
                Ok(std::fs::read(&path)?)
            });
        let _ = std::fs::remove_file(path);
        result
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(err)?;
    node.upload_text_archive(&server, &phrase, bytes)
        .await
        .map_err(err)
}

#[tauri::command]
async fn restore_server_history(app: AppHandle, server: String, phrase: String) -> R<()> {
    let phrase = mycel_core::backup::phrase(&phrase)
        .map_err(|_| "Фраза неверна. Проверьте слова и их порядок")?;
    let bytes = mycel_core::dir::history::download(&server, &phrase)
        .await
        .map_err(|e| {
            if e.to_string() == "no text archive for this phrase" {
                "На этом сервере нет копии для этой фразы".into()
            } else {
                err(e)
            }
        })?;
    let path = data_dir(&app)?.join(format!("archive-{}.tmp", spaces::new_id()));
    let result = match std::fs::write(&path, bytes) {
        Ok(()) => restore_backup(app, path.to_string_lossy().into_owned(), phrase, true).await,
        Err(e) => Err(e.to_string()),
    };
    let _ = std::fs::remove_file(path);
    result
}

/// Settings → Резервная копия → Фраза восстановления: 24 new words, kept only after `set_phrase`.
#[tauri::command]
fn new_phrase() -> R<String> {
    mycel_core::backup::new_phrase().map_err(err)
}

/// The user wrote the words down: backups by phrase now use them.
#[tauri::command]
fn set_phrase(app: AppHandle, phrase: String) -> R<()> {
    let p = mycel_core::backup::phrase(&phrase).map_err(err)?;
    vault::save(&data_dir(&app)?, PHRASE, &p)
}

#[tauri::command]
fn has_phrase(app: AppHandle) -> R<bool> {
    Ok(vault::load(&data_dir(&app)?, PHRASE).is_some())
}

#[tauri::command]
fn phrase_words() -> Vec<&'static str> {
    mycel_core::backup::words().to_vec()
}

/// Restores a backup as new spaces (DESIGN §10): read-only history, or the same device again
/// from a full backup; their password the backup's,
/// remembered; the first one opens next. Nothing is left behind on failure.
/// `phrase`: `password` is the 24 words, then also this device's recovery phrase.
#[tauri::command]
async fn restore_backup(app: AppHandle, path: String, password: String, phrase: bool) -> R<()> {
    let password = if phrase {
        mycel_core::backup::phrase(&password)
            .map_err(|_| "Фраза неверна: проверьте слова и их порядок")?
    } else {
        password
    };
    let root = data_dir(&app)?;
    let r = root.clone();
    let pw = password.clone();
    let made = Arc::new(Mutex::new(Vec::<String>::new()));
    let m = made.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        let names = mycel_core::backup::restore(Path::new(&path), &pw, &pw, |name, full| {
            let id = spaces::new_id();
            // Listed before the folder exists, so List::load never takes it for an orphan.
            spaces::List::edit(&r, |list| {
                list.spaces.push(spaces::Space {
                    id: id.clone(),
                    name: name.into(),
                    archive_only: !full,
                    profile_owner: None,
                    muted: vec![],
                    pinned: vec![],
                    archived: vec![],
                    hidden: vec![],
                    removed: vec![],
                });
            })?;
            m.lock().unwrap().push(id.clone());
            Ok(spaces::dir(&r, &id))
        })?;
        anyhow::ensure!(!names.is_empty(), "В копии нет пространств");
        anyhow::Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| {
        r.map_err(|e| {
            if e.to_string() == mycel_core::backup::BAD_PASSWORD {
                if phrase {
                    "Эта фраза не открывает копию. Проверьте порядок слов и способ шифрования файла"
                        .into()
                } else {
                    "Неверный пароль или файл повреждён".into()
                }
            } else {
                err(e)
            }
        })
    });
    let made = made.lock().unwrap().clone();
    let res = res.and_then(|()| {
        for id in &made {
            vault::save(&root, id, &password)?;
        }
        if phrase && vault::load(&root, PHRASE).is_none() {
            vault::save(&root, PHRASE, &password)?;
        }
        spaces::List::edit(&root, |list| list.last = made.first().cloned())
            .map_err(|e| e.to_string())
    });
    if res.is_err() && !made.is_empty() {
        spaces::List::edit(&root, |list| {
            list.spaces.retain(|s| !made.contains(&s.id));
            if list.last.as_ref().is_some_and(|l| made.contains(l)) {
                list.last = None;
            }
        })
        .map_err(|e| e.to_string())?;
        for id in &made {
            vault::forget(&root, id);
            let _ = std::fs::remove_dir_all(spaces::dir(&root, id));
        }
    }
    res
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A chat as a readable HTML page, unencrypted, its downloaded media in `<name>_files` beside it.
/// Returns the page's path.
/// Offline packet (DESIGN §6, T7): the open space's stored envelopes (ciphertext) as a file to carry
/// to a device without a network.
#[tauri::command]
async fn export_pack(st: State<'_, App>, to: Option<String>) -> R<String> {
    let data = st.node()?.export_pack().map_err(err)?;
    let given = to.is_some();
    let out = out_path(to, &format!("mycel-{}.mycelpack", spaces::new_id()));
    std::fs::write(&out, data).map_err(|e| e.to_string())?;
    finish(&out, None, given)
}

/// An offline packet read in the WebView (raw body): new messages arrive as usual; returns the envelope count.
#[tauri::command]
async fn import_pack(st: State<'_, App>, request: tauri::ipc::Request<'_>) -> R<usize> {
    let n = st.node()?;
    n.import_pack(&body(&request)?).await.map_err(err)
}

#[tauri::command]
async fn export_chat(st: State<'_, App>, chat: String, to: Option<String>) -> R<String> {
    let n = &st.node()?;
    let c = chat_of(n, &chat)?;
    let profiles = n.profiles().map_err(err)?;
    let title = match &c {
        None => "Общий чат".to_string(),
        Some(d) => name_of(n, d),
    };
    let given = to.is_some();
    let out = out_path(to, &format!("mycel-chat-{}.html", spaces::new_id()));
    let stem = out
        .file_stem()
        .ok_or("bad name")?
        .to_string_lossy()
        .into_owned();
    let files = out.with_file_name(format!("{stem}_files"));
    let mut html = format!(
        "<!doctype html><meta charset=utf-8><title>{t}</title>\
         <style>body{{font:15px sans-serif;max-width:46em;margin:auto;padding:1em}}\
         p{{margin:.6em 0}}small{{color:#888}}img,video{{max-width:100%}}</style><h1>{t}</h1>",
        t = esc(&title)
    );
    for m in chat_msgs(n, &c, &profiles)? {
        html += &format!(
            "<p><b>{}</b> <small data-ts={}></small><br>",
            esc(if m.mine {
                "Вы"
            } else {
                m.author_name.as_deref().unwrap_or("Собеседник")
            }),
            m.ts
        );
        if let Some(md) = &m.media {
            let name = md.name.clone().unwrap_or_else(|| md.kind.into());
            match &md.path {
                Some(p) => {
                    let src = Path::new(p);
                    let file = src.file_name().ok_or("bad media")?;
                    std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
                    std::fs::copy(src, files.join(file)).map_err(|e| e.to_string())?;
                    let enc = |s: &str| {
                        percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC)
                            .to_string()
                    };
                    let href = format!(
                        "{}/{}",
                        enc(&format!("{stem}_files")),
                        enc(&file.to_string_lossy())
                    );
                    html += &match md.kind {
                        "photo" => format!("<img src=\"{href}\"><br>"),
                        "video" | "videonote" => {
                            format!("<video controls src=\"{href}\"></video><br>")
                        }
                        "voice" => format!("<audio controls src=\"{href}\"></audio><br>"),
                        _ => format!("📎 <a href=\"{href}\">{}</a><br>", esc(&name)),
                    };
                }
                None => html += &format!("📎 {} <small>(не скачано)</small><br>", esc(&name)),
            }
        }
        html += &esc(&m.text).replace('\n', "<br>");
        html += "</p>";
    }
    html += "<script>for(const e of document.querySelectorAll('[data-ts]'))e.textContent=new Date(+e.dataset.ts).toLocaleString()</script>";
    std::fs::write(&out, html).map_err(|e| e.to_string())?;
    finish(&out, Some(&files), given)
}

/// Brings the window back from the tray.
#[cfg(desktop)]
fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    shown(app, true);
}

/// Like other messengers: lives in the tray, closing the window only hides it.
#[cfg(desktop)]
fn tray(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let show = MenuItem::with_id(app, "show", "Открыть Mycel", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Выйти", true, None::<&str>)?;
    let mut t = TrayIconBuilder::new();
    if let Some(i) = app.default_window_icon() {
        t = t.icon(i.clone());
    }
    t.tooltip("Mycel")
        .menu(&Menu::with_items(app, &[&show, &quit])?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id.as_ref() {
            "show" => show_main(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|t, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                show_main(t.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

/// Start with Windows: `on` None only reads.
#[tauri::command]
fn autostart(app: AppHandle, on: Option<bool>) -> R<bool> {
    #[cfg(desktop)]
    {
        use tauri_plugin_autostart::ManagerExt;
        let m = app.autolaunch();
        match on {
            Some(true) => m.enable().map_err(|e| e.to_string())?,
            Some(false) => m.disable().map_err(|e| e.to_string())?,
            None => {}
        }
        m.is_enabled().map_err(|e| e.to_string())
    }
    #[cfg(mobile)]
    {
        let _ = (app, on);
        Ok(false)
    }
}

/// Push-to-talk key during a call (desktop): a global shortcut, so it works while another window
/// has the focus. `Some(code)` (a KeyboardEvent.code) registers it, `None` releases it; each press
/// and release comes as the event "ptt" with `true` or `false`. Phones keep the in-window keys.
#[tauri::command]
fn ptt_key(app: AppHandle, key: Option<String>) -> R<()> {
    #[cfg(desktop)]
    {
        use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
        let gs = app.global_shortcut();
        gs.unregister_all().map_err(|e| e.to_string())?;
        if let Some(key) = key {
            gs.on_shortcut(key.as_str(), |app, _, ev| {
                let _ = app.emit("ptt", matches!(ev.state, ShortcutState::Pressed));
            })
            .map_err(|e| e.to_string())?;
        }
    }
    #[cfg(not(desktop))]
    let _ = (app, key);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let b = tauri::Builder::default();
    // A second launch (shortcut, autostart) shows the running app instead of opening the database twice.
    #[cfg(desktop)]
    let b = b
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_main(app)
        }))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--hidden"]),
        ))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .on_window_event(|w, e| {
            #[cfg(windows)]
            if w.label() == "main" && matches!(e, tauri::WindowEvent::Focused(true)) {
                windows_notifications::on_focus(w.app_handle());
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
                shown(w.app_handle(), false);
            }
        });
    // Signed updates (`latest.json` of the newest release, update.rs).
    #[cfg(windows)]
    let b = b.plugin(tauri_plugin_updater::Builder::new().build());
    b.plugin(tauri_plugin_dialog::init())
        // Use the OS bridge on Android too. Only our checked open_link command
        // can open a URL; don't install an additional JS click handler.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        // mycel://join/… links; a second launch hands them over through single-instance.
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
        .manage(App::process())
        .manage(Visible(AtomicBool::new(true)))
        .manage(OpenChat(Mutex::default()))
        .manage(NotificationSound(AtomicBool::new(false)))
        .invoke_handler(tauri::generate_handler![
            tor,
            stt::stt_model,
            stt::stt_download,
            stt::stt_delete,
            stt::transcript,
            stt::transcribe,
            stt::read_media,
            ptt_key,
            save_download,
            vibrate,
            composer_ime,
            android_notification_settings,
            android_background_mode,
            status,
            unlock,
            backup,
            restore_backup,
            save_server_history,
            enable_account_phrase,
            restore_server_history,
            new_phrase,
            set_phrase,
            has_phrase,
            phrase_words,
            export_chat,
            export_pack,
            import_pack,
            public_ip,
            anchor_check,
            anchor_port_free,
            home_relay,
            net_info,
            check_servers,
            sync_now,
            allow_preview,
            create_space,
            join,
            directory::dir_register,
            directory::dir_enroll_password,
            directory::dir_password_login,
            directory::dir_account_link_state,
            directory::dir_resume_account_link,
            directory::dir_phrase_login,
            directory::dir_cluster,
            directory::dir_search,
            directory::dir_add,
            directory::dir_name_of,
            directory::space_chats,
            directory::forward_to_space,
            directory::create_group,
            directory::join_group,
            invite,
            contact_invite,
            device_invite,
            devices,
            unlink_device,
            safety_code,
            history,
            search_all,
            chats,
            open_dm,
            set_admin,
            delete_chat,
            set_profile,
            prepare_avatar,
            profile_avatar,
            send,
            edit,
            delete,
            forward,
            timer,
            set_timer,
            schedule_send,
            scheduled,
            cancel_scheduled,
            send_scheduled_now,
            pin,
            react,
            send_poll,
            vote,
            close_poll,
            send_files,
            my_stickers,
            my_sticker_add,
            my_sticker_remove,
            send_rec,
            fetch_media,
            save_media,
            open_media,
            open_link,
            calls_list,
            call_start,
            call_accept,
            call_reject,
            call_invite,
            voice_start,
            voice_stop,
            voice_level,
            call_end,
            call_session,
            call_answered_elsewhere,
            call_send,
            call_listen,
            typing,
            call_stats,
            members,
            peers,
            set_visible,
            set_open_chat,
            set_notification_sound,
            set_present,
            privacy,
            set_privacy,
            mark_read,
            mark_voice_played,
            set_muted,
            set_look,
            get_look,
            set_pinned,
            set_archived,
            stash,
            close_space,
            remove_space,
            set_remember,
            change_password,
            autostart,
            update::update_check,
            update::update_install
        ])
        .setup(|_app| {
            #[cfg(windows)]
            if let Some(path) = incoming_sound_path(_app.handle())
                && std::fs::read(path).is_ok_and(|value| value == b"on")
            {
                _app.state::<NotificationSound>()
                    .0
                    .store(true, Ordering::Relaxed);
            }
            #[cfg(desktop)]
            {
                tray(_app)?;
                // Started with Windows: straight to the tray.
                if std::env::args().any(|a| a == "--hidden")
                    && let Some(w) = _app.get_webview_window("main")
                {
                    let _ = w.hide();
                    _app.state::<Visible>().0.store(false, Ordering::Relaxed);
                }
                // On by default, once: like other messengers (Settings turns it off).
                let mark = _app.path().app_data_dir()?.join("autostart-default");
                if !mark.exists() {
                    use tauri_plugin_autostart::ManagerExt;
                    let _ = _app.autolaunch().enable();
                    let _ = std::fs::create_dir_all(mark.parent().unwrap_or(&mark));
                    let _ = std::fs::write(&mark, b"");
                }
            }
            #[cfg(mobile)]
            _app.handle().plugin(tauri_plugin_barcode_scanner::init())?;
            // The installer registers the scheme; a dev build has none.
            #[cfg(all(debug_assertions, any(windows, target_os = "linux")))]
            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let _ = _app.deep_link().register_all();
            }
            // Android has no writable temp dir by default; core and send_* use temp_dir().
            #[cfg(target_os = "android")]
            // SAFETY: set once at startup, before any command can read it.
            unsafe {
                std::env::set_var("TMPDIR", _app.path().app_cache_dir()?)
            };
            #[cfg(target_os = "android")]
            let _ = APP.lock().unwrap().replace(_app.handle().clone());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("tauri app failed");
}
