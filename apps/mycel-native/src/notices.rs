use crate::model::{Id, short};
use mycel_core::{
    Chat, Node,
    mycel_proto::{CallAction, Event, EventBody, MediaKind},
};
use serde::{Deserialize, Serialize};
#[path = "../../mycel-app/src-tauri/src/notification_text.rs"]
mod content;
use content::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub enabled: bool,
    pub preview: bool,
    pub sound: bool,
    pub sent: bool,
    pub links: bool,
    pub auto_photos: bool,
    pub data_saver: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            preview: true,
            sound: true,
            sent: true,
            links: true,
            auto_photos: true,
            data_saver: false,
        }
    }
}
impl Preferences {
    pub fn load(n: &Node) -> Self {
        n.local_get("native-notifications")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    pub fn save(self, n: &Node) -> anyhow::Result<()> {
        n.local_set("native-notifications", &serde_json::to_vec(&self)?)
    }
}
pub struct Notice {
    pub chat: Chat,
    pub id: Id,
    pub title: String,
    pub body: String,
    pub call: bool,
}
pub fn chat_id(c: &Chat) -> String {
    c.as_ref().map(short).unwrap_or_default()
}
pub fn key(id: &Id) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}
fn name_of(n: &Node, id: &Id) -> String {
    n.profiles()
        .ok()
        .and_then(|p| p.get(id).map(|p| p.0.clone()))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| short(id))
}

pub fn notice(n: &Node, ev: &Event, chat: Chat, muted: bool) -> Option<Notice> {
    if muted && !n.mentions_me(ev)
        || ev
            .expires_ms()
            .is_some_and(|t| t <= chrono::Utc::now().timestamp_millis() as u64)
    {
        return None;
    }
    let call = is_call_offer(ev);
    if call
        && (!fresh_call(ev)
            || matches!(ev.body,EventBody::Call{call_id,..} if n.call_id()==Some(call_id)))
    {
        return None;
    }
    let prefs = Preferences::load(n);
    if !prefs.enabled && !call {
        return None;
    }
    let (mut title, mut body) = note(n, ev, &chat)?;
    if !prefs.preview {
        title = "Mycel".to_owned();
        if !call {
            body = "Новое сообщение".to_owned();
        }
    }
    Some(Notice {
        chat,
        id: ev.id,
        title,
        body: body.chars().take(240).collect(),
        call,
    })
}
#[cfg(windows)]
pub fn show(
    ctx: &eframe::egui::Context,
    notice: Notice,
    prefs: Preferences,
    tx: tokio::sync::mpsc::UnboundedSender<crate::model::Action>,
) {
    let ctx = ctx.clone();
    let chat = notice.chat;
    crate::win_popup::notify(
        "org.mycel.app",
        chat_id(&chat),
        key(&notice.id),
        notice.title,
        notice.body,
        prefs.sound && !notice.call,
        move || {
            crate::shell::show(&ctx);
            let _ = tx.send(crate::model::Action::Go(chat));
            ctx.request_repaint();
        },
        |_, _| {},
    );
}
#[cfg(target_os = "android")]
#[path = "push.rs"]
pub mod push;
