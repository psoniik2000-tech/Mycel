use super::{
    Chat, Event, EventBody, Node, Notice, Preferences, chat_id,
    content::{fresh_call, is_call_offer},
    key, short,
};
use crate::{
    model::{self, Id, Session},
    spaces, vault,
};
use jni::objects::{JClass, JObject, JString, JValue};
use mycel_core::Opts;
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};
use tokio::runtime::Handle;
#[path = "../../mycel-app/src-tauri/src/android_background.rs"]
mod background;
#[path = "../../mycel-app/src-tauri/src/android_notice.rs"]
mod system;
pub(crate) use system::{clear_chat_notifications, remove_notification};

struct Active {
    node: Weak<Node>,
    space: String,
    rt: Handle,
}
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);
// Workers and an activity being started must not open the same SQLCipher store concurrently.
pub(crate) use background::PROFILE;
static ROUTE: Mutex<Option<(String, String)>> = Mutex::new(None);

pub fn opened(s: &Session) {
    if s.readonly {
        return;
    }
    if let Ok(t) = std::fs::read_to_string(s.root.join("push_token")) {
        s.node.set_push_token(t.trim().to_owned());
    }
    message_sound(&s.id, Preferences::load(&s.node).sound);
    s.node.set_push_notify(s.root.join("push_notify").exists());
    *ACTIVE.lock().unwrap() = Some(Active {
        node: Arc::downgrade(&s.node),
        space: s.id.clone(),
        rt: Handle::current(),
    });
}
pub fn closed() {
    *ACTIVE.lock().unwrap() = None;
}
fn bg_live() -> Option<(Arc<Node>, String)> {
    let lock = ACTIVE.lock().ok()?;
    let v = lock.as_ref()?;
    Some((v.node.upgrade()?, v.space.clone()))
}
fn bg_block_on<T>(future: impl Future<Output = T>) -> T {
    let live = ACTIVE.lock().unwrap().as_ref().map(|a| a.rt.clone());
    if let Some(rt) = live {
        return rt.block_on(future);
    }
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}
fn bg_list(root: &Path) -> Option<spaces::List> {
    model::list(root).ok()
}
fn bg_muted(root: &Path, id: &str, chat: &Chat, n: &Node, e: &Event) -> bool {
    (is_call_offer(e) && !n.call_should_ring(e))
        || (!Preferences::load(n).enabled && !is_call_offer(e))
        || (model::list(root).is_ok_and(|l| l.muted(id, &chat_id(chat))) && !n.mentions_me(e))
}
fn note(n: &Node, ev: &Event, chat: &Chat) -> Option<(String, String)> {
    let pair = super::content::note(n, ev, chat)?;
    Some(if Preferences::load(n).preview {
        pair
    } else {
        (
            "Mycel".into(),
            if is_call_offer(ev) {
                "Входящий звонок"
            } else {
                "Новое сообщение"
            }
            .into(),
        )
    })
}
fn removed_notification(n: &Node, e: &Event) -> Option<String> {
    if let EventBody::Delete { target } = e.body
        && n.event_removed(&target).ok()?
    {
        Some(key(&target))
    } else {
        None
    }
}
fn event_notification_id(e: &Event) -> String {
    if is_call_offer(e) {
        String::new()
    } else {
        key(&e.id)
    }
}
fn chat_of(n: &Node, chat: &str) -> anyhow::Result<Chat> {
    if chat.is_empty() {
        return Ok(None);
    }
    let mut ids = n.dms()?.into_iter().filter(|d| short(d) == chat);
    let id = ids.next().ok_or_else(|| anyhow::anyhow!("Нет чата"))?;
    anyhow::ensure!(ids.next().is_none(), "Уточните чат");
    Ok(Some(id))
}
fn unhex(s: &str) -> anyhow::Result<Id> {
    anyhow::ensure!(s.len() == 64 && s.is_ascii(), "Неверный ID");
    let mut id = [0; 32];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
    }
    Ok(id)
}

pub fn message_sound(space: &str, enabled: bool) {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        let id = env.new_string(space)?;
        env.call_static_method(
            class,
            "messageSound",
            "(Landroid/content/Context;Ljava/lang/String;Z)V",
            &[
                JValue::Object(ctx),
                JValue::Object(&id),
                JValue::Bool(enabled.into()),
            ],
        )?;
        Ok(())
    });
}
pub fn call_finished() {
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        env.call_static_method(
            class,
            "callFinished",
            "(Landroid/content/Context;)V",
            &[JValue::Object(ctx)],
        )?;
        Ok(())
    });
}
pub fn show(space: &str, notice: Notice) {
    let message = if notice.call {
        String::new()
    } else {
        key(&notice.id)
    };
    let chat = chat_id(&notice.chat);
    let _ = vault::with_class("org.mycel.app.Push", |env, class, ctx| {
        let vals = [space, &chat, &message, &notice.title, &notice.body]
            .into_iter()
            .map(|v| env.new_string(v).map(JObject::from))
            .collect::<jni::errors::Result<Vec<_>>>()?;
        let mut args = vec![JValue::Object(ctx)];
        args.extend(vals.iter().map(JValue::Object));
        env.call_static_method(class,"show","(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",&args)?;
        Ok(())
    });
}
pub fn route(space: &str, n: &Node) -> Option<Chat> {
    let mut route = ROUTE.lock().ok()?;
    if route.as_ref()?.0 != space {
        return None;
    }
    chat_of(n, &route.take()?.1).ok()
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_notification(
    mut env: jni::JNIEnv,
    _: JObject,
    space: JString,
    chat: JString,
) {
    if let (Ok(s), Ok(c)) = (env.get_string(&space), env.get_string(&chat)) {
        *ROUTE.lock().unwrap() = Some((String::from(s), String::from(c)));
        crate::android::repaint();
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_Push_activityVisibilityChanged(
    _: jni::JNIEnv,
    _: JClass,
    visible: jni::sys::jboolean,
) {
    if let Some((n, _)) = bg_live() {
        let rt = ACTIVE.lock().unwrap().as_ref().map(|a| a.rt.clone());
        if let Some(rt) = rt {
            let _entered = rt.enter();
            n.set_active(visible != 0 || n.call_id().is_some());
        }
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_Push_wake(_: jni::JNIEnv, _: JClass) -> i32 {
    let Some((n, _)) = bg_live() else {
        return 0;
    };
    if matches!(
        bg_block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(12), n.sync_now()).await
        }),
        Ok(true)
    ) {
        1
    } else {
        2
    }
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_Push_tokenChanged(
    mut env: jni::JNIEnv,
    _: JClass,
    token: JString,
) {
    if let Some((n, _)) = bg_live()
        && let Ok(t) = env.get_string(&token)
    {
        n.set_push_token(String::from(t));
        if let Some(a) = ACTIVE.lock().unwrap().as_ref() {
            a.rt.spawn(async move { n.sync_now().await });
        }
    }
}

static INVITE: Mutex<Option<String>> = Mutex::new(None);
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_mycel_app_NativeActivity_inviteLink(
    mut env: jni::JNIEnv,
    _: JObject,
    value: JString,
) {
    if let Ok(v) = env.get_string(&value) {
        let value = String::from(v);
        if value.len() <= 16384
            && !value.chars().any(char::is_control)
            && ["mycel://contact/", "mycel://join/", "mycel://device/"]
                .iter()
                .any(|k| value.starts_with(k))
        {
            *INVITE.lock().unwrap() = Some(value);
            crate::android::repaint();
        }
    }
}
pub fn invite() -> Option<String> {
    INVITE.lock().ok()?.take()
}
