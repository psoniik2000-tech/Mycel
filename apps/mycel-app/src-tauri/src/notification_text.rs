use super::*;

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
pub(super) fn note(n: &Node, ev: &Event, chat: &Chat) -> Option<(String, String)> {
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

pub(super) fn is_call_offer(ev: &Event) -> bool {
    matches!(
        ev.body,
        EventBody::Call {
            action: CallAction::Offer { .. } | CallAction::Invite { .. },
            ..
        }
    )
}

pub(super) fn fresh_call(ev: &Event) -> bool {
    std::time::UNIX_EPOCH
        .elapsed()
        .is_ok_and(|now| now.as_millis().saturating_sub(u128::from(ev.timestamp_ms)) < 180_000)
}
