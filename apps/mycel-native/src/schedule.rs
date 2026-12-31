use super::*;
use serde::{Deserialize, Serialize};

// On-disk format shared with 0.6.3. Only serve() mutates this queue.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scheduled {
    pub id: u64,
    pub chat: String,
    pub text: String,
    reply_to: Option<String>,
    mentions: Option<Vec<String>>,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
pub fn queue(n: &Node) -> Result<Vec<Scheduled>> {
    let Some(raw) = n.local_get("scheduled") else {
        return Ok(vec![]);
    };
    serde_json::from_slice(&raw)
        .context("Не удалось прочитать очередь. Она сохранена без изменений")
}
fn save(n: &Node, v: &[Scheduled]) -> Result<()> {
    n.local_set("scheduled", &serde_json::to_vec(v)?)
}
pub(super) fn schedule(n: &Node, c: Chat, text: String, reply: Option<Id>, at: u64) -> Result<()> {
    let now = chrono::Utc::now().timestamp_millis() as u64;
    ensure!(
        at > now && !text.trim().is_empty(),
        "Укажите текст и время в будущем"
    );
    let mut v = queue(n)?;
    let mut id = now;
    while v.iter().any(|m| m.id == id) {
        id += 1;
    }
    v.push(Scheduled {
        id,
        chat: c.as_ref().map(short).unwrap_or_default(),
        text,
        reply_to: reply.map(|v| v.iter().map(|b| format!("{b:02x}")).collect()),
        mentions: None,
        at,
        error: None,
    });
    v.sort_by_key(|m| m.at);
    save(n, &v)
}
fn deliver(n: &Node, m: &Scheduled) -> Result<()> {
    let mut peers = n.members();
    peers.extend(n.contacts()?);
    peers.extend(n.dms()?);
    peers.sort_unstable();
    peers.dedup();
    let resolve = |key: &str| -> Result<Id> {
        let mut matches = peers.iter().copied().filter(|id| short(id) == key);
        let id = matches.next().context("Получатель недоступен")?;
        ensure!(matches.next().is_none(), "Неоднозначный адрес");
        Ok(id)
    };
    let chat = if m.chat.is_empty() {
        None
    } else {
        Some(resolve(&m.chat)?)
    };
    let mentions = m
        .mentions
        .iter()
        .flatten()
        .filter_map(|s| resolve(s).ok())
        .map(|id| n.account_of(&id))
        .collect();
    let reply = m
        .reply_to
        .as_ref()
        .map(|s| -> Result<Id> {
            ensure!(
                s.len() == 64 && s.is_ascii(),
                "Неверный идентификатор ответа"
            );
            let mut bytes = [0; 32];
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)?;
            }
            Ok(bytes)
        })
        .transpose()?;
    n.send_mention(&chat, &m.text, reply, mentions)?;
    Ok(())
}
pub(super) fn process(n: &Node, id: u64, send: bool) -> Result<()> {
    let mut v = queue(n)?;
    let i = v
        .iter()
        .position(|m| m.id == id)
        .context("Задание уже выполнено")?;
    let mut m = v.remove(i);
    save(n, &v)?;
    if send && let Err(e) = deliver(n, &m) {
        m.error = Some(e.to_string());
        v.insert(i, m);
        save(n, &v)?;
        return Err(e);
    }
    Ok(())
}
#[tokio::test]
async fn legacy_queue_survives_failure_and_sends_once() {
    let root = tempfile::tempdir().unwrap();
    let s = Login {
        credentials: Default::default(),
        network: None,
        root: root.path().into(),
        id: None,
        name: "Тест".into(),
        password: Zeroizing::new("test".into()),
        remember: false,
        invite: String::new(),
    }
    .open()
    .await
    .unwrap();
    let n = &s.node;
    n.local_set("scheduled",br#"[{"id":1,"chat":"","text":"one","reply_to":null,"mentions":null,"at":5},{"id":2,"chat":"deadbeef","text":"two","at":7}]"#).unwrap();
    process(n, 1, true).unwrap();
    assert!(process(n, 1, true).is_err());
    assert!(process(n, 2, true).is_err());
    assert!(queue(n).unwrap()[0].error.is_some());
    process(n, 2, false).unwrap();
    assert!(queue(n).unwrap().is_empty());
    assert_eq!(
        n.history(&None)
            .unwrap()
            .iter()
            .filter(|e| matches!(e.body.msg(),Body::Text{text,..} if text=="one"))
            .count(),
        1
    );
    n.local_set("scheduled", b"bad").unwrap();
    assert!(schedule(n, None, "test".into(), None, u64::MAX).is_err());
    assert_eq!(n.local_get("scheduled").unwrap(), b"bad");
    n.close().await;
}
