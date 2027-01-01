use crate::{
    spaces::{self, List, Space},
    vault,
};
use anyhow::{Context, Result, ensure};
use mycel_core::{
    Chat, Node, Opts, edits_and_pins,
    mycel_proto::{BlobRef, CallAction, EventBody as Body, EventId, MediaKind},
    polls, reactions,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroizing;
#[path = "account.rs"]
pub mod account;
#[cfg(windows)]
#[path = "anchor.rs"]
pub mod anchor;
#[path = "archive.rs"]
pub mod archive;
#[path = "groups.rs"]
pub mod groups;
#[path = "schedule.rs"]
mod schedule;
#[path = "traffic.rs"]
pub(crate) mod traffic;
pub use schedule::Scheduled;
pub type Id = [u8; 32];
pub type Call = [u8; 16];

pub fn list(root: &Path) -> Result<List> {
    let file = root.join("spaces.json");
    if file.try_exists()? {
        let l: List = serde_json::from_slice(&fs::read(file)?)?;
        let mut ids = HashSet::new();
        for s in &l.spaces {
            ensure!(
                !s.id.is_empty()
                    && s.id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    && ids.insert(&s.id),
                "Некорректный список профилей"
            );
        }
        Ok(l)
    } else {
        ensure!(
            !root.join("mycel.db").try_exists()? && !root.join("spaces").try_exists()?,
            "Найдены данные без списка профилей. Автоматическая инициализация отключена"
        );
        Ok(List {
            n0: true,
            ..Default::default()
        })
    }
}
// A 0.5.7 index can contain profileOwner and other fields unknown to 0.6.
fn save_index(root: &Path, l: &List) -> Result<()> {
    let path = root.join("spaces.json");
    if !path.try_exists()? {
        l.save(root)?;
        return Ok(());
    }
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let entries = raw["spaces"]
        .as_array_mut()
        .context("Повреждён список профилей")?;
    for s in &l.spaces {
        if let Some(old) = entries
            .iter_mut()
            .find(|e| e["id"].as_str() == Some(s.id.as_str()))
        {
            old["name"] = s.name.clone().into();
            old["pinned"] = serde_json::to_value(&s.pinned)?;
            old["archived"] = serde_json::to_value(&s.archived)?;
            old["muted"] = serde_json::to_value(&s.muted)?;
            old["hidden"] = serde_json::to_value(&s.hidden)?;
            old["removed"] = serde_json::to_value(&s.removed)?;
        } else {
            entries.push(serde_json::to_value(s)?);
        }
    }
    raw["last"] = serde_json::to_value(&l.last)?;
    raw["n0"] = l.n0.into();
    raw["relays"] = serde_json::to_value(&l.relays)?;
    raw["mailbox"] = serde_json::to_value(&l.mailbox)?;
    write_index(root, &raw)
}
fn write_index(root: &Path, raw: &serde_json::Value) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer_pretty(tmp.as_file(), raw)?;
    tmp.as_file().sync_all()?;
    tmp.persist(root.join("spaces.json"))?;
    Ok(())
}
/// Only called on the locked accounts screen, after a separate confirmation.
pub fn remove_profile(root: &Path, id: &str) -> Result<()> {
    let l = list(root)?;
    ensure!(l.space(id).is_some(), "Профиль не найден");
    let dir = spaces::dir(root, id);
    let parent = root.join("spaces");
    ensure!(
        fs::canonicalize(&dir)? == fs::canonicalize(root)?.join("spaces").join(id)
            && !fs::symlink_metadata(&dir)?.is_symlink()
            && !fs::symlink_metadata(&parent)?.is_symlink(),
        "Проверьте расположение данных профиля"
    );
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(root.join("spaces.json"))?)?;
    let rows = raw["spaces"]
        .as_array_mut()
        .context("Повреждён список профилей")?;
    rows.retain(|v| v["id"].as_str() != Some(id));
    if raw["last"].as_str() == Some(id) {
        raw["last"] = serde_json::Value::Null;
    }
    let staging = tempfile::tempdir_in(root)?;
    let removed = staging.path().join("removed");
    fs::rename(&dir, &removed)
        .context("Не удалось закрыть профиль. Дождитесь окончания синхронизации")?;
    if let Err(e) = write_index(root, &raw) {
        // Keep the original data even if the rollback itself is interrupted.
        if fs::rename(&removed, &dir).is_err() {
            let _ = staging.keep();
        }
        return Err(e);
    }
    vault::forget(root, id);
    staging
        .close()
        .context("Не все файлы профиля удалось удалить")?;
    Ok(())
}
pub fn space_label(list: &List, space: &Space) -> String {
    let mut title = space.name.clone();
    if space.archive_only && !title.ends_with("· Архив") {
        title.push_str(" · Архив");
    }
    if list.spaces.iter().filter(|s| s.name == space.name).count() > 1 {
        title.push_str(" · ");
        title.push_str(&space.id[space.id.len().saturating_sub(6)..]);
    }
    title
}
pub fn short(id: &Id) -> String {
    id[..4].iter().map(|b| format!("{b:02x}")).collect()
}
pub struct Login {
    pub credentials: account::Credentials,
    pub network: Option<account::Network>,
    pub root: PathBuf,
    pub id: Option<String>,
    pub name: String,
    pub password: Zeroizing<String>,
    pub remember: bool,
    pub invite: String,
}
pub struct Session {
    #[cfg(windows)]
    anchor: Option<anchor::Anchor>,
    secret: std::sync::Mutex<Zeroizing<String>>,
    pub warning: Option<String>,
    pub node: Arc<Node>,
    pub id: String,
    pub root: PathBuf,
    pub readonly: bool,
    pub events: tokio::sync::mpsc::Receiver<mycel_core::mycel_proto::Event>,
}
fn existing(dir: &Path) -> Result<()> {
    let db = dir.join("mycel.db");
    ensure!(
        fs::metadata(&db).is_ok_and(|m| m.is_file() && m.len() > 0)
            && fs::read(dir.join("salt")).is_ok_and(|s| s.len() == 16),
        "Нет базы или файла salt. Создание пустой базы отменено"
    );
    Ok(())
}
impl Login {
    pub async fn open(mut self) -> Result<Session> {
        let mut l = list(&self.root)?;
        let new = self.id.is_none();
        let id = self.id.unwrap_or_else(spaces::new_id);
        let dir = spaces::dir(&self.root, &id);
        if new {
            self.credentials
                .validate(&self.name, &self.password, &self.invite)?;
            if let Some(mut net) = self.network {
                if matches!(
                    self.credentials.method,
                    account::Method::Password | account::Method::Register | account::Method::Phrase
                ) {
                    net.add_server(&self.credentials.directory.server)?;
                }
                net.apply(&mut l)?;
            }
            ensure!(!dir.try_exists()?, "Профиль уже существует");
            // A failed invitation must not turn a clean first launch into an orphaned index.
            if !self.root.join("spaces.json").try_exists()? {
                l.save(&self.root)?;
            }
        } else {
            ensure!(l.space(&id).is_some(), "Профиль отсутствует");
            existing(&dir)?;
            #[cfg(windows)]
            {
                // Node::close releases the blob store before its last SQLite reader exits.
                use std::os::windows::fs::OpenOptionsExt;
                for attempt in 0..=30 {
                    match fs::File::options()
                        .read(true)
                        .share_mode(0)
                        .open(dir.join("blobs").join("blobs.db"))
                    {
                        Ok(_) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                        Err(e) if e.raw_os_error() == Some(32) && attempt < 30 => {
                            tokio::time::sleep(Duration::from_millis(100)).await
                        }
                        Err(e) => {
                            return Err(e).context("База занята. Закройте другой экземпляр Mycel");
                        }
                    }
                }
            }
        }
        let explicit = !self.password.is_empty();
        let pw = if explicit {
            self.password
        } else {
            Zeroizing::new(vault::load(&self.root, &id).context("Введите пароль профиля")?)
        };
        let mut warning = None;
        #[cfg(windows)]
        let plan = if new || l.space(&id).is_some_and(|s| s.archive_only) {
            None
        } else {
            anchor::Config::plan(&dir).unwrap_or_else(|e| {
                warning = Some(format!("Якорь выключен · {e}"));
                None
            })
        };
        let opts = Opts {
            #[cfg(windows)]
            own_relay: plan.as_ref().map(|a| a.url.clone()),
            #[cfg(windows)]
            keep_blobs: plan.is_some(),
            n0: l.n0,
            extra_relays: l.relays.clone(),
            mailbox: l.mailbox.clone(),
            ..Default::default()
        };
        let (node, events) = Node::open(&dir, &pw, &opts)
            .await
            .context("Не удалось открыть базу. Проверьте пароль и доступ к файлам")?;
        let result: Result<()> = async {
            if new {
                let (name, notice) = self
                    .credentials
                    .provision(&node, &self.name, &pw, &self.invite)
                    .await?;
                warning = notice;
                l.spaces.push(Space {
                    id: id.clone(),
                    name,
                    archive_only: false,
                    muted: vec![],
                    pinned: vec![],
                    archived: vec![],
                    hidden: vec![],
                    removed: vec![],
                });
            }
            if new || l.last.as_deref() != Some(&id) {
                l.last = Some(id.clone());
                save_index(&self.root, &l)?;
            }
            if explicit && self.remember {
                vault::save(&self.root, &id, &pw).map_err(anyhow::Error::msg)?;
            }
            Ok(())
        }
        .await;
        if let Err(e) = result {
            node.close().await;
            return Err(e);
        }
        let readonly = l.space(&id).is_some_and(|s| s.archive_only) || node.admin().is_err();
        Ok(Session {
            #[cfg(windows)]
            anchor: plan.map(|cfg| anchor::Anchor::start(cfg, self.root.clone())),
            secret: std::sync::Mutex::new(pw),
            warning,
            node,
            id,
            root: self.root,
            readonly,
            events,
        })
    }
}

#[path = "attachments.rs"]
pub mod attachments;
use attachments::*;

pub struct Message {
    pub media: Option<Media>,
    pub id: EventId,
    pub author: String,
    pub author_id: Id,
    pub mine: bool,
    pub ts: u64,
    pub text: String,
    pub status: u8,
    pub quote: Option<String>,
    pub reply: Option<Id>,
    pub forwarded: Option<String>,
    pub sticker: Option<String>,
    pub link: Option<mycel_core::LinkPreview>,
    pub edited: bool,
    pub video_call: bool,
    pub attachment: Option<MediaKind>,
    pub transcript: Option<String>,
    pub editable: bool,
    pub reactions: Vec<(String, usize, bool)>,
    pub options: Vec<(String, usize)>,
    pub choices: Vec<u8>,
    pub multi: bool,
    pub anonymous: bool,
    pub closed: bool,
    pub pinned: bool,
    pub call: Option<Call>,
    pub expires: Option<u64>,
}
pub struct Row {
    pub chat: Chat,
    pub title: String,
    pub unread: usize,
    pub timer: u32,
    pub muted: bool,
    pub archived: bool,
    pub pin: Option<usize>,
    pub readonly: bool,
    pub messages: Vec<Message>,
    pub lobby: Option<Lobby>,
}
#[derive(Default)]
pub struct Inbox {
    pub look: Option<String>,
    pub scheduled: Vec<Scheduled>,
    pub devices: Vec<Id>,
    pub admins: Vec<Id>,
    pub owner: Option<Id>,
    pub members: Vec<Id>,
    pub photos: HashMap<Id, (u64, Option<Vec<u8>>)>,
    pub me: Id,
    pub rows: Vec<Row>,
    pub people: Vec<(Id, String)>,
    pub skipped: usize,
    pub name: String,
    pub profile: String,
    pub avatars: HashMap<Id, (String, u8)>,
    pub accounts: HashMap<Id, Id>,
}
pub fn inbox(n: &Node, s: &Space, readonly: bool) -> Result<Inbox> {
    let mycel_core::InboxHistory {
        profiles,
        skipped,
        mut chats,
    } = n.inbox_history()?;
    let me = n.account();
    let label = |id: &Id| {
        profiles
            .get(id)
            .or_else(|| profiles.get(&n.account_of(id)))
            .map(|p| p.0.clone())
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| short(id))
    };
    let members = n.members();
    let admins = n.admins().unwrap_or_default();
    let mut people: Vec<_> = members
        .iter()
        .copied()
        .chain(n.contacts()?)
        .map(|d| n.account_of(&d))
        .filter(|d| *d != me && !s.removed.contains(&short(d)))
        .map(|d| (d, label(&d)))
        .collect();
    people.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    people.dedup();
    let mut rows = vec![];
    let mut devices = n.devices();
    devices.extend(profiles.keys().chain(members.iter()).copied());
    devices.extend(people.iter().map(|(id, _)| *id));
    devices.push(me);
    devices.sort_unstable();
    devices.dedup();
    let mut photos = n.cached_profile_photos(&devices);
    let mut accounts = HashMap::new();
    for chat in std::iter::once(None).chain(n.dms()?.into_iter().map(Some)) {
        let key = chat.as_ref().map(short).unwrap_or_default();
        let hist = chats.remove(&chat).unwrap_or_default();
        let ro = readonly
            || chat.is_some_and(|d| !members.contains(&d) && n.chat_members(&chat).is_err());
        let unread: HashSet<_> = if ro {
            HashSet::new()
        } else {
            n.unread_in(&chat, &hist)?.into_iter().collect()
        };
        let statuses: HashMap<_, _> = n.statuses_in(&chat, &hist).into_iter().collect();
        let (edits, pins) = edits_and_pins(&hist);
        let reacts = reactions(&hist);
        let mut links = mycel_core::links(&hist);
        let mut times: HashMap<Call, CallTime> = HashMap::new();
        let mut polls = polls(&hist);
        let mut calls = HashSet::new();
        let mut roster = Roster::default();
        let mut messages: Vec<Message> = vec![];
        let played = n.played_voices(&chat, &hist);
        let mut albums: HashMap<Id, (&str, usize)> = HashMap::new();
        let mut quotes = HashMap::new();
        let mut title = chat.as_ref().map(label).unwrap_or_else(|| s.name.clone());
        for e in &hist {
            if let Body::Call { call_id, action } = &e.body {
                roster.apply(*call_id, e.author_device, action, e.timestamp_ms, e.lamport);
                times
                    .entry(*call_id)
                    .or_default()
                    .apply(action, e.timestamp_ms, e.author_device);
            }
            if let Body::ProfilePhoto { changed_ms, image } = &e.body {
                if *changed_ms <= e.timestamp_ms.saturating_add(60000)
                    && image.as_ref().is_none_or(|b| b.len() <= 256 * 1024)
                {
                    let entry = photos.entry(n.account_of(&e.author_device)).or_default();
                    if *changed_ms > entry.0 || (*changed_ms == entry.0 && image.is_none()) {
                        *entry = (*changed_ms, image.clone());
                    }
                }
                continue;
            }
            let mut options = vec![];
            let (mut multi, mut anonymous, mut closed) = (false, false, false);
            let mut choices = vec![];
            let mut call = None;
            let (mut text, reply) = match e.body.msg() {
                Body::Text { text, reply_to, .. } => (text.clone(), *reply_to),
                Body::Media {
                    kind,
                    blob,
                    caption,
                    reply_to,
                } => {
                    let kind = match kind {
                        MediaKind::Photo => "Фото",
                        MediaKind::Voice => "Голосовое",
                        MediaKind::Video => "Видео",
                        MediaKind::VideoNote => "Видеосообщение",
                        MediaKind::File => "Файл",
                    };
                    (
                        format!(
                            "{kind}  {} {}",
                            blob.name.as_deref().unwrap_or_default(),
                            caption.as_deref().unwrap_or_default()
                        ),
                        *reply_to,
                    )
                }
                Body::Poll { question, .. } => {
                    if let Some(p) = polls.remove(&e.id) {
                        multi = p.multi;
                        anonymous = p.anonymous;
                        closed = p.closed;
                        choices = p
                            .votes
                            .iter()
                            .enumerate()
                            .filter(|(_, v)| v.contains(&n.device_id()))
                            .map(|(i, _)| i as u8)
                            .collect();
                        options = p
                            .options
                            .into_iter()
                            .zip(p.votes.iter().map(Vec::len))
                            .collect();
                    }
                    (question.clone(), None)
                }
                Body::Call {
                    call_id,
                    action: CallAction::Offer { video } | CallAction::Invite { video, .. },
                } if calls.insert(*call_id) => {
                    call = Some(*call_id);
                    (
                        if *video {
                            "Видеозвонок"
                        } else {
                            "Голосовой звонок"
                        }
                        .to_owned(),
                        None,
                    )
                }
                Body::ChatMeta { name: Some(t), .. } if chat.is_none() => {
                    if admins.contains(&n.account_of(&e.author_device))
                        && (1..=96).contains(&t.chars().count())
                    {
                        title = t.clone();
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(t) = edits.get(&e.id) {
                text = t.clone();
            }
            quotes.insert(e.id, text.chars().take(92).collect::<String>());
            let mut media = if let Body::Media { blob, caption, .. } = e.body.msg() {
                Some(Media::from_blob(
                    blob,
                    caption,
                    played.as_ref().map(|ids| ids.contains(&e.id)),
                ))
            } else {
                None
            };
            if call.is_none() {
                let prev = albums.remove(&e.author_device);
                if let Body::Media {
                    kind: MediaKind::Photo | MediaKind::Video,
                    blob,
                    ..
                } = e.body.msg()
                    && let Some(group) = blob.album().filter(|s| !s.is_empty())
                {
                    let i = messages.len();
                    let mut head = i;
                    if let Some((id, j)) = prev
                        && id == group
                        && let Some(first) = messages[j].media.as_mut()
                        && first.tiles.len() < 9
                    {
                        head = j;
                        first.tiles.push(i);
                        if let Some(tile) = &mut media {
                            tile.head = Some(j);
                        }
                    }
                    albums.insert(e.author_device, (group, head));
                }
            }
            let author_id = *accounts
                .entry(e.author_device)
                .or_insert_with(|| n.account_of(&e.author_device));
            messages.push(Message {
                media,
                id: e.id,
                author: label(&e.author_device),
                author_id,
                mine: author_id == me,
                ts: e.timestamp_ms,
                text,
                status: *statuses.get(&e.id).unwrap_or(&0),
                quote: reply.and_then(|id| quotes.get(&id).cloned()),
                reply,
                forwarded: e.body.forwarded().map(|f| f.name.clone()),
                sticker: e.body.sticker().map(str::to_owned),
                edited: edits.contains_key(&e.id),
                link: links.remove(&e.id),
                video_call: matches!(
                    e.body,
                    Body::Call {
                        action: CallAction::Offer { video: true }
                            | CallAction::Invite { video: true, .. },
                        ..
                    }
                ),
                attachment: mycel_core::media(e).map(|p| p.0),
                transcript: if matches!(
                    e.body.msg(),
                    Body::Media {
                        kind: MediaKind::Voice,
                        ..
                    }
                ) {
                    n.transcript(&crate::speech::key(&e.id))?
                } else {
                    None
                },
                editable: e.body.sticker().is_none() && matches!(e.body.msg(), Body::Text { .. }),
                reactions: reacts
                    .get(&e.id)
                    .map(|v| {
                        v.iter()
                            .map(|(k, who)| (k.clone(), who.len(), who.contains(&n.device_id())))
                            .collect()
                    })
                    .unwrap_or_default(),
                options,
                choices,
                multi,
                anonymous,
                closed,
                pinned: pins.contains(&e.id),
                call,
                expires: e.expires_ms(),
            });
        }
        for message in &mut messages {
            if let Some(id) = message.call
                && let Some(t) = times.get(&id)
            {
                message.text = t.label(&message.text, message.mine, n.call_id() == Some(id));
            }
        }
        if messages.is_empty() && s.hidden.contains(&key) {
            continue;
        }
        let mut lobby = roster.lobby(chrono::Utc::now().timestamp_millis() as u64, |d| {
            n.account_of(d) == me
        });
        if let Some(l) = &mut lobby {
            for id in &mut l.peers {
                *id = n.account_of(id);
            }
            l.peers.sort_unstable();
            l.peers.dedup();
        }
        rows.push(Row {
            chat,
            title,
            lobby,
            muted: s.muted.contains(&key),
            timer: hist
                .iter()
                .rev()
                .find_map(|e| match &e.body {
                    Body::ChatMeta {
                        disappearing: Some(t),
                        ..
                    } => Some(t.as_secs() as u32),
                    _ => None,
                })
                .unwrap_or_default(),
            unread: messages.iter().filter(|m| unread.contains(&m.id)).count(),
            archived: s.archived.contains(&key),
            pin: s.pinned.iter().position(|k| k == &key),
            readonly: ro,
            messages,
        });
    }
    rows.sort_by_key(|r| {
        (
            r.pin.unwrap_or(usize::MAX),
            std::cmp::Reverse(r.messages.last().map(|m| m.ts)),
        )
    });
    for id in members.iter().chain(profiles.keys()) {
        accounts.entry(*id).or_insert_with(|| n.account_of(id));
    }
    Ok(Inbox {
        accounts,
        look: n.setting("look").and_then(|b| String::from_utf8(b).ok()),
        devices: n.devices(),
        admins,
        owner: n.admin().ok(),
        members,
        scheduled: schedule::queue(n).unwrap_or_default(),
        photos,
        me,
        rows,
        people,
        skipped,
        name: s.name.clone(),
        profile: label(&n.device_id()),
        avatars: profiles
            .iter()
            .map(|(id, (_, avatar, color, _))| (n.account_of(id), (avatar.clone(), *color)))
            .collect(),
    })
}

pub const WALL_KEYS: [&str; 2] = ["native-wallpaper", "native-wallpaper-light"];

pub fn wallpaper_image(raw: &[u8]) -> Result<eframe::egui::ColorImage> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(raw)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1920);
    limits.max_image_height = Some(1920);
    limits.max_alloc = Some(32 << 20);
    r.limits(limits);
    let im = r.decode()?.into_rgba8();
    Ok(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [im.width() as usize, im.height() as usize],
        im.as_raw(),
    ))
}
pub fn photo(path: &Path, max: u32) -> Result<eframe::egui::ColorImage> {
    let mut r = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 << 20);
    r.limits(limits);
    let im = r.decode()?.thumbnail(max, max).into_rgba8();
    Ok(eframe::egui::ColorImage::from_rgba_unmultiplied(
        [im.width() as usize, im.height() as usize],
        im.as_raw(),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_index_does_not_remove_history() {
        let t = tempfile::tempdir().unwrap();
        let d = spaces::dir(t.path(), "main");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("mycel.db"), b"original").unwrap();
        assert!(list(t.path()).is_err());
        assert!(existing(&d).is_err());
        assert_eq!(fs::read(d.join("mycel.db")).unwrap(), b"original");
        assert!(!d.join("salt").exists());
    }
    #[tokio::test]
    async fn existing_profile_reopens_in_native_client() {
        let t = tempfile::tempdir().unwrap();
        let login = |id| Login {
            credentials: Default::default(),
            network: None,
            root: t.path().into(),
            id,
            name: "Имя".into(),
            password: Zeroizing::new("pw".into()),
            remember: false,
            invite: String::new(),
        };
        let s = login(None).open().await.unwrap();
        let e = s.node.send_text(&None, "история", None).unwrap();
        s.node.edit(e.id, "после правки").unwrap();
        let id = s.id.clone();
        s.node.close().await;
        drop(s);
        let s = login(Some(id)).open().await.unwrap();
        let l = list(t.path()).unwrap();
        let i = inbox(&s.node, l.space(&s.id).unwrap(), false).unwrap();
        assert_eq!(i.rows[0].messages.last().unwrap().text, "после правки");
        s.node.close().await;
    }
}
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
pub enum Action {
    Reload,
    Active(bool),
    Go(Chat),
    Read(Chat),
    Dm(Id),
    Text(Chat, String, Option<Id>, Option<Id>, Vec<Id>),
    Sticker(Chat, String, String, Option<Id>),
    React(Id, String),
    Delete(Id, bool),
    Pin(Chat, bool),
    Archive(Chat, bool),
    Profile(String, String, u8),
    Avatar(Option<PathBuf>),
    Account(account::Directory, account::Command),
    Network(account::Network, bool),
    #[cfg(windows)]
    Anchor(anchor::Config),
    Password(Zeroizing<String>, Zeroizing<String>),
    Remember(bool),
    Invite(bool),
    Join(String),
    Group(groups::Group),
    RenameGroup(String),
    Sync,
    Start(Chat, bool),
    Accept(Call),
    Reject(Call),
    Hang(Call),
    Vote(Id, Vec<u8>),
    Poll(Chat, String, Vec<String>, bool, bool),
    ClosePoll(Id),
    Forward(Vec<Id>, Chat),
    Timer(Chat, u32),
    Mark(Id, bool),
    Mute(Chat, bool),
    Schedule(Chat, String, Option<Id>, u64),
    Process(u64, bool),
    DeviceInvite,
    Unlink(Id),
    Admin(Id, bool),
    Typing(Chat, bool),
    DeleteChat(Chat, bool),
    InviteCall(Chat),
    #[cfg(target_os = "android")]
    Picked(Chat, Vec<Source>),
    Upload(Batch),
    Wallpaper(PathBuf, bool),
    Note(Chat, crate::voice::Recording, Option<Id>),
    Speech(crate::speech::Job),
    Load(Id, attachments::Load),
    Played(Id),
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Download(Id, PathBuf),
    #[cfg(target_os = "android")]
    Export(Id, fs::File),
    Records(archive::Job),
    Lock,
}
pub enum Update {
    Remembered(bool),
    Open(Arc<Node>),
    #[cfg(windows)]
    Notice(crate::notices::Notice),
    #[cfg(windows)]
    RemoveNotice(Id),
    Account(Result<account::Response>),
    Records(Result<archive::Outcome>),
    Group(Result<groups::Created>),
    Reopen(groups::Created),
    Locked,
    Error(String),
    Inbox(Arc<Inbox>),
    DraftSent(Chat),
    DraftFailed(Chat),
    Chime,
    Link(String),
    DeviceLink(String),
    Typing(mycel_core::Typing),
    Info(String),
    Speech(crate::speech::Progress),
    #[cfg(target_os = "android")]
    Picked(Chat, Vec<Source>),
    Uploaded(Batch, Result<()>),
    Loaded(Id, Load, Result<Loaded>),
    Progress(Id, u8),
    Wallpaper(eframe::egui::ColorImage, bool),
    Ring(Call, Chat, Id, bool, u64),
    Stop(Call),
    CallError(String),
    Live(Call, Chat, bool),
    Select(Chat),
    Presence(HashMap<Id, mycel_core::Presence>, String),
    Stats(Call, mycel_core::CallPeerState, Vec<mycel_core::LinkStats>),
}
#[derive(Clone)]
pub struct Pipe {
    pub tx: UnboundedSender<Update>,
    pub ctx: eframe::egui::Context,
}
impl Pipe {
    pub(crate) fn send(&self, u: Update) {
        let _ = self.tx.send(u);
        self.ctx.request_repaint();
    }
}
impl Session {
    fn reopen(&self) -> groups::Created {
        groups::Created {
            id: self.id.clone(),
            password: self.secret.lock().unwrap().clone(),
            warning: None,
        }
    }
    fn incoming(&self, e: &mycel_core::mycel_proto::Event, _p: &Pipe) -> Result<()> {
        let n = &self.node;
        if let Body::Delete { target } = e.body {
            if n.event_removed(&target)? {
                #[cfg(windows)]
                _p.send(Update::RemoveNotice(target));
                #[cfg(target_os = "android")]
                crate::notices::push::remove_notification(&self.id, &crate::notices::key(&target));
            }
            return Ok(());
        }
        if !matches!(
            e.body.msg(),
            Body::Text { .. }
                | Body::Media { .. }
                | Body::Poll { .. }
                | Body::Call {
                    action: CallAction::Offer { .. } | CallAction::Invite { .. },
                    ..
                }
        ) || n.account_of(&e.author_device) == n.account()
        {
            return Ok(());
        }
        let (chat, _) = n.event(&e.id)?;
        if let Body::Call {
            call_id,
            action: CallAction::Offer { video } | CallAction::Invite { video, .. },
        } = &e.body
        {
            if !n.call_should_ring(e) {
                return Ok(());
            }
            _p.send(Update::Ring(
                *call_id,
                chat,
                e.author_device,
                *video,
                e.timestamp_ms,
            ));
        }
        let key = crate::notices::chat_id(&chat);
        let mut l = list(&self.root)?;
        let muted = l.muted(&self.id, &key);
        if !muted && l.space(&self.id).is_some_and(|v| v.archived.contains(&key)) {
            l.set_archived(&self.id, &key, false);
            save_index(&self.root, &l)?;
        }
        if let Some(notice) = crate::notices::notice(n, e, chat, muted) {
            #[cfg(windows)]
            _p.send(Update::Notice(notice));
            #[cfg(target_os = "android")]
            crate::notices::push::show(&self.id, notice);
        }
        Ok(())
    }
    // A background worker may already have stored the offer and closed its node.
    // The next activity will see no live event for that invitation.
    fn pending_ring(&self, i: &Inbox) -> Option<Update> {
        if self.readonly || self.node.call_id().is_some() {
            return None;
        }
        let now = chrono::Utc::now().timestamp_millis() as u64;
        i.rows
            .iter()
            .filter_map(|row| {
                let lobby = row.lobby.as_ref()?;
                let msg = row
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.call == Some(lobby.id))?;
                (!msg.mine && msg.ts.abs_diff(now) < 45_000).then_some((row.chat, lobby.id, msg))
            })
            .filter_map(|(chat, id, msg)| {
                let (_, e) = self.node.event(&msg.id).ok()?;
                self.node.call_should_ring(&e).then_some((
                    msg.ts,
                    Update::Ring(id, chat, e.author_device, msg.video_call, msg.ts),
                ))
            })
            .max_by_key(|(ts, _)| *ts)
            .map(|(_, u)| u)
    }
    fn refresh(&self, p: &Pipe, first: bool) -> Result<Option<u64>> {
        let l = list(&self.root)?;
        let s = l.space(&self.id).context("Профиль удалён")?;
        let i = inbox(&self.node, s, self.readonly)?;
        let expiry = i
            .rows
            .iter()
            .flat_map(|r| &r.messages)
            .filter_map(|m| m.expires)
            .min();
        if first && let Some(ring) = self.pending_ring(&i) {
            p.send(ring);
        }
        p.send(Update::Inbox(Arc::new(i)));
        Ok(expiry)
    }
    async fn action(&self, a: Action, p: &Pipe) -> Result<bool> {
        use Action::*;
        let n = &self.node;
        #[cfg(target_os = "android")]
        let export = matches!(a, Export(..));
        #[cfg(not(target_os = "android"))]
        let export = false;
        if self.readonly && !export {
            ensure!(
                matches!(
                    &a,
                    Reload
                        | Active(_)
                        | Go(_)
                        | Pin(..)
                        | Archive(..)
                        | Download(..)
                        | Network(..)
                        | Remember(_)
                        | Password(..)
                        | Speech(_)
                        | Load(..)
                        | Played(..)
                        | Records(..)
                        | Lock
                ),
                "Архив доступен только для чтения"
            )
        }
        match a {
            Records(job) => {
                p.send(Update::Records(
                    archive::run(job, &self.root, Some(self)).await,
                ));
                return Ok(false);
            }
            Lock => return Ok(false),
            Reload => {}
            Go(chat) => {
                p.send(Update::Select(chat));
                return Ok(false);
            }
            Active(active) => {
                n.set_active(active);
                return Ok(false);
            }
            Sticker(c, id, emoji, reply) => {
                n.send_sticker(&c, &id, &emoji, reply)?;
                p.send(Update::Chime);
            }
            Text(c, t, reply, edit, mentions) => {
                ensure!(!t.trim().is_empty(), "Пустое сообщение");
                if let Some(id) = edit {
                    n.edit(id, t.trim())?;
                } else {
                    let event = n.send_mention(&c, t.trim(), reply, mentions)?;
                    if let Some(url) = crate::link_preview::first_url(&t)
                        && crate::notices::Preferences::load(n).links
                    {
                        let weak = Arc::downgrade(n);
                        tokio::spawn(async move {
                            if let Some(preview) = crate::link_preview::fetch_preview(&url).await
                                && let Some(n) = weak.upgrade()
                            {
                                let _ = n.link_preview(event.id, preview);
                            }
                        });
                    }
                }
                p.send(Update::DraftSent(c));
                if edit.is_none() {
                    p.send(Update::Chime);
                }
            }
            React(id, e) => {
                n.react(id, &e)?;
            }
            Delete(id, all) => {
                n.delete(id, all)?;
            }
            Read(c) => {
                n.mark_read(&c)?;
            }
            Dm(d) => {
                n.open_dm(d)?;
                self.restore_contact(d)?;
                p.send(Update::Select(Some(d)));
            }
            Avatar(path) => {
                let image = if let Some(path) = path {
                    Some(
                        tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                            use std::io::Read;
                            #[cfg(target_os = "android")]
                            let _cleanup = tempfile::TempPath::try_from_path(path.clone())?;
                            let mut raw = Vec::new();
                            fs::File::open(path)?
                                .take(mycel_media::MAX_AVATAR_INPUT as u64 + 1)
                                .read_to_end(&mut raw)?;
                            mycel_media::avatar_thumb(&raw)
                        })
                        .await??,
                    )
                } else {
                    None
                };
                let removed = image.is_none();
                n.set_profile_photo(image)?;
                p.send(Update::Info(
                    if removed {
                        "Фото удалено"
                    } else {
                        "Фото профиля обновлено"
                    }
                    .into(),
                ));
            }
            Profile(t, avatar, color) => {
                ensure!(!t.trim().is_empty(), "Введите имя");
                n.set_profile(t.trim(), &avatar, color.min(7))?;
                p.send(Update::Info("Профиль сохранён".into()));
            }
            Account(d, cmd) => {
                let reply = account::execute(n, d, cmd).await;
                let added = matches!(reply, Ok(account::Response::Added(_)));
                if let Ok(account::Response::Added(id)) = &reply {
                    self.restore_contact(*id)?;
                }
                p.send(Update::Account(reply));
                return Ok(added);
            }
            #[cfg(windows)]
            Anchor(cfg) => {
                let dir = spaces::dir(&self.root, &self.id);
                cfg.store(&dir, self.anchor.as_ref().map(|a| a.port))?;
                p.send(Update::Reopen(self.reopen()));
                return Ok(false);
            }
            Network(net, reopen) => {
                let mut l = list(&self.root)?;
                net.apply(&mut l)?;
                save_index(&self.root, &l)?;
                if reopen {
                    p.send(Update::Reopen(self.reopen()));
                } else {
                    p.send(Update::Info(
                        "Параметры сети сохранены. Изменения вступят в силу при следующем входе"
                            .into(),
                    ));
                }
                return Ok(false);
            }
            Password(old, new) => {
                ensure!(!new.is_empty(), "Введите новый пароль");
                let mut secret = self.secret.lock().unwrap();
                ensure!(*secret == old, "Неверный текущий пароль");
                let saved = vault::load(&self.root, &self.id).is_some();
                n.change_password(&new)?;
                *secret = new;
                if saved && let Err(e) = vault::save(&self.root, &self.id, &secret) {
                    vault::forget(&self.root, &self.id);
                    anyhow::bail!(
                        "Пароль изменён, но не сохранился на устройстве. Для нового входа введите новый пароль. {e}"
                    );
                }
                p.send(Update::Info("Пароль на этом устройстве изменён".into()));
                return Ok(false);
            }
            Remember(on) => {
                if on {
                    vault::save(&self.root, &self.id, &self.secret.lock().unwrap())
                        .map_err(anyhow::Error::msg)?;
                } else {
                    vault::forget(&self.root, &self.id);
                }
                p.send(Update::Remembered(on));
                p.send(Update::Info(
                    if on {
                        "Пароль сохранён"
                    } else {
                        "Пароль больше не сохраняется"
                    }
                    .into(),
                ));
                return Ok(false);
            }
            Pin(c, on) | Archive(c, on) | Mute(c, on) => {
                let mut l = list(&self.root)?;
                let k = c.as_ref().map(short).unwrap_or_default();
                if matches!(a, Mute(..)) {
                    l.set_muted(&self.id, &k, on);
                } else if matches!(a, Pin(..)) {
                    ensure!(
                        l.set_pinned(&self.id, &k, on),
                        "Достигнут предел закреплённых чатов"
                    )
                } else {
                    l.set_archived(&self.id, &k, on)
                }
                save_index(&self.root, &l)?;
            }
            Invite(group) => {
                p.send(Update::Link(if group {
                    n.invite().await?
                } else {
                    n.contact_invite().await?
                }));
                return Ok(false);
            }
            Group(request) => {
                p.send(Update::Group(self.create_group(request).await));
                return Ok(false);
            }
            RenameGroup(name) => {
                n.set_group_name(&name)?;
                let mut l = list(&self.root)?;
                if let Some(space) = l.spaces.iter_mut().find(|s| s.id == self.id) {
                    space.name = name.trim().into();
                }
                save_index(&self.root, &l)?;
            }
            Join(link) => {
                ensure!(
                    link.trim().starts_with("mycel://contact/"),
                    "Для входа в другую группу создайте отдельный профиль"
                );
                let prev = n.contacts()?;
                n.join(link.trim()).await?;
                for id in n.contacts()?.into_iter().filter(|id| !prev.contains(id)) {
                    self.restore_contact(id)?;
                    p.send(Update::Select(Some(n.account_of(&id))));
                }
            }
            Sync => {
                let _ = n.sync_now().await;
            }
            Schedule(c, text, reply, at) => {
                schedule::schedule(n, c, text, reply, at)?;
                p.send(Update::DraftSent(c));
            }
            Process(id, send) => {
                if let Err(e) = schedule::process(n, id, send) {
                    p.send(Update::Error(e.to_string()));
                }
            }
            Typing(c, voice) => {
                let _ = n.typing(&c, voice);
                return Ok(false);
            }
            Timer(c, secs) => {
                n.set_timer(&c, secs)?;
            }
            Mark(id, on) => {
                n.pin(id, on)?;
            }
            Forward(ids, c) => {
                if let Some(d) = c {
                    n.open_dm(d)?;
                }
                n.forward(&ids, &c)?;
                p.send(Update::Select(c));
            }
            ClosePoll(id) => {
                n.close_poll(id)?;
            }
            InviteCall(c) => {
                n.call_invite(&c)?;
            }
            DeviceInvite => {
                p.send(Update::DeviceLink(n.device_invite().await?));
                return Ok(false);
            }
            Unlink(id) => {
                n.unlink_device(id)?;
                n.dir_revoke(id).await;
            }
            Admin(id, on) => {
                n.set_admin(id, on)?;
            }
            DeleteChat(c, remove) => {
                let mut l = list(&self.root)?;
                let space = l
                    .spaces
                    .iter_mut()
                    .find(|s| s.id == self.id)
                    .context("Профиль удалён")?;
                let key = c.as_ref().map(short).unwrap_or_default();
                n.delete_chat(&c)?;
                if let Some(peer) = c.filter(|_| remove) {
                    n.forget_contact(&peer)?;
                    space.removed.retain(|d| *d != key);
                    space.removed.push(key.clone());
                }
                space.pinned.retain(|d| *d != key);
                space.hidden.retain(|d| *d != key);
                space.hidden.push(key);
                save_index(&self.root, &l)?;
            }
            Poll(c, q, opts, multi, anonymous) => {
                n.send_poll(&c, &q, opts, multi, anonymous)?;
            }
            Vote(id, i) => {
                n.vote(id, i)?;
            }
            Start(..) | Accept(_) => {
                ensure!(
                    n.call_id().is_none() && !n.call_busy().await,
                    "Вы уже участвуете в звонке"
                );
                let camera = matches!(a, Start(_, true));
                let (id, c) = if let Start(c, video) = a {
                    (n.call_offer(&c, video)?.0, c)
                } else if let Accept(id) = a {
                    let c = n.call_chat(id)?;
                    ensure!(
                        n.call_members(id)?
                            .iter()
                            .any(|d| n.account_of(d) != n.account()),
                        "Звонок завершён"
                    );
                    n.call_accept(id)?;
                    (id, c)
                } else {
                    unreachable!()
                };
                p.send(Update::Live(id, c, camera));
            }
            Reject(id) => {
                n.call_reject(id)?;
                p.send(Update::Stop(id));
            }
            Hang(id) => {
                n.call_end_if(id)?;
                p.send(Update::Stop(id));
            }
            Wallpaper(path, light) => {
                let (raw, image) = tokio::task::spawn_blocking(move || -> Result<_> {
                    let source = photo(&path, 1600);
                    #[cfg(target_os = "android")]
                    let _ = fs::remove_file(path);
                    let source = source?;
                    let mut raw = vec![];
                    let rgb: Vec<u8> = source
                        .pixels
                        .iter()
                        .flat_map(|p| [p.r(), p.g(), p.b()])
                        .collect();
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut raw, 88).encode(
                        &rgb,
                        source.width() as u32,
                        source.height() as u32,
                        image::ExtendedColorType::Rgb8,
                    )?;
                    Ok((raw, source))
                })
                .await??;
                n.local_set(WALL_KEYS[light as usize], &raw)?;
                p.send(Update::Wallpaper(image, light));
                return Ok(false);
            }
            Note(c, recording, reply) => {
                let crate::voice::Recording {
                    file,
                    duration,
                    wave,
                } = recording;
                let meta = BlobRef {
                    hash: [0; 32],
                    key: [0; 32],
                    size: 0,
                    mime: "audio/ogg; codecs=opus".into(),
                    name: Some("voice.ogg".into()),
                    preview: Some(mycel_core::mycel_proto::Preview::Waveform(wave)),
                    duration_ms: Some(duration),
                    dims: None,
                };
                n.send_media_reply(&c, MediaKind::Voice, file.path(), meta, None, reply)
                    .await?;
                p.send(Update::Chime);
            }
            Speech(job) => {
                let result = crate::speech::execute(self, job, p).await;
                let changed = result.is_ok();
                p.send(Update::Speech(crate::speech::Progress::Done(result)));
                return Ok(changed);
            }
            Load(id, mode) => {
                let res = attachments::load(n, id, mode, p).await;
                p.send(Update::Loaded(id, mode, res));
                return Ok(false);
            }
            Played(id) => {
                if !self.readonly {
                    n.mark_voice_played(id)?;
                }
                return Ok(false);
            }
            #[cfg(target_os = "android")]
            Picked(chat, files) => {
                p.send(Update::Picked(chat, files));
                return Ok(false);
            }
            Upload(mut batch) => {
                let result = batch.upload(n, self.root.join("tmp")).await;
                p.send(Update::Uploaded(batch, result));
            }
            #[cfg(target_os = "android")]
            Export(id, mut to) => {
                let (_, e) = n.event(&id)?;
                let (_, blob) = mycel_core::media(&e).context("Вложение недоступно")?;
                n.fetch(blob, e.author_device, |_| {}).await?;
                std::io::copy(&mut fs::File::open(n.media_path(blob).await?)?, &mut to)?;
                p.send(Update::Info("Файл сохранён".into()));
                return Ok(false);
            }
            Download(id, path) => {
                let (_, e) = n.event(&id)?;
                let (_, blob) = mycel_core::media(&e).context("Вложение недоступно")?;
                n.fetch(blob, e.author_device, |_| {}).await?;
                let src = n.media_path(blob).await?;
                let mut from = fs::File::open(src)?;
                let mut to = fs::File::create_new(&path)?;
                std::io::copy(&mut from, &mut to)?;
                p.send(Update::Info(format!("Сохранено в {}", path.display())));
                return Ok(false);
            }
        }
        Ok(true)
    }
}
pub async fn serve(login: Login, p: Pipe, mut actions: UnboundedReceiver<Action>) {
    #[cfg(target_os = "android")]
    let _guard = crate::notices::push::PROFILE.lock().await;
    let existing_profile = login.id.is_some();
    let mut s = match login.open().await {
        Ok(v) => v,
        Err(e) => {
            p.send(Update::Error(format!("{e:#}")));
            p.send(Update::Locked);
            return;
        }
    };
    #[cfg(target_os = "android")]
    crate::notices::push::opened(&s);
    let mut events = std::mem::replace(&mut s.events, tokio::sync::mpsc::channel(1).1);
    let mut transfers = tokio::task::JoinSet::new();
    if existing_profile && s.node.local_get(crate::ui::legacy::DONE).is_none() {
        let root = s.root.clone();
        let id = s.id.clone();
        let node = s.node.clone();
        // A corrupt legacy preferences file must never prevent access to the chats.
        let result =
            tokio::task::spawn_blocking(move || crate::ui::legacy::import(&root, &id, &node)).await;
        if !matches!(result, Ok(Ok(()))) && s.warning.is_none() {
            s.warning = Some(
                "Не удалось перенести настройки из 0.6.3. История открывается отдельно.".into(),
            );
        }
    }
    let warning = s.warning.take();
    let s = Arc::new(s);
    let n = &s.node;
    n.set_data_saver(crate::notices::Preferences::load(n).data_saver);
    let mut traffic = traffic::Traffic::load(n);
    let mut typing = n.typing_events();
    let mut scheduled = tokio::time::interval(Duration::from_secs(20));
    scheduled.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut history = n.history_updates();
    let mut stored = n.stored_events();
    n.set_active(false);
    p.send(Update::Open(n.clone()));
    if let Some(w) = warning {
        p.send(Update::Error(w));
    }
    let mut dirty = true;
    let mut first = true;
    let mut expiry = None;
    let mut paint = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut active = None;
    let mut visible = false;
    let mut last_net = Instant::now()
        .checked_sub(Duration::from_secs(10))
        .unwrap_or_else(Instant::now);
    loop {
        tokio::select! {
            a=actions.recv()=>{
                let Some(a)=a else{break};
                if matches!(a,Action::Lock){break}
                if let Action::Active(on)=&a {
                    visible = *on;
                    if visible{last_net=Instant::now()-Duration::from_secs(10);}
                }
                let file=matches!(a,Action::Records(archive::Job::Write(..)|archive::Job::Upload(_))|Action::Group(..)|Action::Join(..)|Action::Account(..)|Action::Speech(_)|Action::Download(..)|Action::Upload(..)|Action::Avatar(..)|Action::Wallpaper(..)|Action::Load(..)|Action::Note(..)|Action::Sync|Action::Invite(_)|Action::DeviceInvite|Action::Unlink(_));
                #[cfg(target_os="android")]
                let file=file||matches!(a,Action::Export(..));
                if file{
                    let (session,pipe)=(s.clone(),p.clone());
                    transfers.spawn(async move{session.action(a,&pipe).await});
                }else{
                    let joining=matches!(a,Action::Start(..)|Action::Accept(_));
                    let draft=match &a {Action::Text(c,..)|Action::Schedule(c,..)=>Some(*c),_=>None};
                    match s.action(a,&p).await{
                        Ok(refresh)=>{
                            dirty|=refresh;
                            if joining {active=n.call_id();}
                        }
                        Err(e)=>{
                            if let Some(c)=draft{p.send(Update::DraftFailed(c));}
                            if joining {p.send(Update::CallError(format!("{e:#}")));}else{p.send(Update::Error(format!("{e:#}")));}
                        }
                    }
                }
            }
            Some(result)=transfers.join_next(),if !transfers.is_empty()=>{
                match result{
                    Ok(Ok(refresh))=>dirty|=refresh,
                    Ok(Err(e))=>p.send(Update::Error(format!("{e:#}"))),
                    Err(e)=>p.send(Update::Error(e.to_string())),
                }
            }
            Some(t)=typing.recv()=>p.send(Update::Typing(t)),
            _=scheduled.tick(),if !s.readonly=>{
                let now=chrono::Utc::now().timestamp_millis() as u64;
                match schedule::queue(n){
                    Ok(items)=>for m in items.into_iter().filter(|m|m.at<=now&&m.error.is_none()){
                        if let Err(e)=schedule::process(n,m.id,true){p.send(Update::Error(format!("Отложенное сообщение: {e}")));}
                        dirty=true;
                    },
                    Err(e)=>p.send(Update::Error(e.to_string())),
                }
            }
            e=events.recv()=>{
                let Some(e)=e else{break};
                if let Body::Call{call_id:id,action}=&e.body{
                    let mine=n.account_of(&e.author_device)==n.account();
                    match action{
                        CallAction::End|CallAction::Reject|CallAction::Accept if mine&&n.call_id()!=Some(*id)=>p.send(Update::Stop(*id)),
                        CallAction::End|CallAction::Reject=>{
                            if n.call_id()!=Some(*id) && let Ok(m)=n.call_members(*id) && m.iter().all(|d|n.account_of(d)==n.account()){
                                p.send(Update::Stop(*id));
                            }
                        },
                        _=>{}
                    }
                }
                if let Err(e)=s.incoming(&e,&p){eprintln!("Mycel notification: {e}");}
                dirty|=!matches!(e.body,Body::Typing{..});
            }
            _=history.changed()=>dirty=true,
            _=stored.changed()=>dirty=true,
            _=tick.tick()=>{
                if let Some(id)=active && n.call_id()!=Some(id){p.send(Update::Stop(id));}
                active=n.call_id();
                if let Some(id)=active && let Some(state)=n.call_peer_state(id){p.send(Update::Stats(id,state,n.call_stats()));}
                if last_net.elapsed()>=Duration::from_secs(if visible||active.is_some(){4}else{25}){
                    last_net=Instant::now();
                    let identities:HashSet<_>=n.members().into_iter()
                        .chain(n.contacts().unwrap_or_default()).chain(n.dms().unwrap_or_default()).collect();
                    let devices:Vec<_>=identities.into_iter().map(|d|(d,n.account_of(&d))).collect();
                    let mut keys:Vec<_>=devices.iter().map(|p|p.1).collect();
                    keys.sort_unstable(); keys.dedup();
                    let mut online=n.presences(&keys);
                    for (device,account) in devices {
                        if device!=account && let Some(&v)=online.get(&account){online.insert(device,v);}
                    }
                    let stats=traffic.sample(n,false);
                    #[cfg(windows)]
                    let stats=if let Some(anchor)=&s.anchor{format!("{}\n\n{}",anchor.status(),stats)}else{stats};
                    p.send(Update::Presence(online,stats));
                }
                if expiry.is_some_and(|t|chrono::Utc::now().timestamp_millis() as u64>=t){dirty=true;}
            }
            _=tokio::time::sleep_until(paint.into()),if dirty=>{
                match s.refresh(&p,first){Ok(ts)=>{first=false;expiry=ts},Err(e)=>{expiry=None;p.send(Update::Error(format!("{e:#}")))}}
                dirty=false;paint=Instant::now()+Duration::from_millis(300);
            }
        }
    }
    transfers.shutdown().await;
    traffic.sample(n, true);
    #[cfg(target_os = "android")]
    crate::notices::push::closed();
    n.set_active(false);
    let _ = n.call_end();
    n.close().await;
    #[cfg(windows)]
    if let Some(anchor) = &s.anchor {
        anchor.shutdown().await;
    }
    p.send(Update::Locked)
}
#[derive(Clone, Debug)]
pub struct Lobby {
    pub id: Call,
    pub peers: Vec<Id>,
    pub until: u64,
}
#[derive(Default)]
struct CallTime {
    inside: HashSet<Id>,
    together: Option<u64>,
    elapsed: u64,
    answered: bool,
}
impl CallTime {
    fn apply(&mut self, action: &CallAction, t: u64, from: Id) {
        match action {
            CallAction::Offer { .. } | CallAction::Invite { .. } | CallAction::Accept => {
                self.inside.insert(from);
            }
            _ => {
                self.inside.remove(&from);
            }
        }
        if self.inside.len() > 1 {
            self.together.get_or_insert(t);
            self.answered = true;
        } else if let Some(start) = self.together.take() {
            self.elapsed = self.elapsed.saturating_add(t.saturating_sub(start));
        }
    }
    fn label(&self, kind: &str, mine: bool, live: bool) -> String {
        if live {
            return "Идёт звонок".into();
        }
        if self.answered {
            let seconds = self.elapsed / 1000;
            if self.together.is_some() && self.elapsed == 0 {
                return kind.into();
            }
            return format!("{kind}  ·  {:02}:{:02}", seconds / 60, seconds % 60);
        }
        if mine {
            "Исходящий вызов".into()
        } else {
            "Пропущенный вызов".into()
        }
    }
}
#[derive(Default)]
struct Roster(HashMap<Call, HashMap<Id, (u64, u64, bool)>>);
impl Roster {
    fn apply(&mut self, id: Call, peer: Id, action: &CallAction, ts: u64, clock: u64) {
        let state = self.0.entry(id).or_default().entry(peer).or_default();
        if clock >= state.0 {
            *state = (
                clock,
                ts,
                !matches!(action, CallAction::Reject | CallAction::End),
            );
        }
    }
    fn lobby(self, now: u64, mine: impl Fn(&Id) -> bool) -> Option<Lobby> {
        self.0
            .into_iter()
            .filter_map(|(id, states)| {
                let last = states.values().map(|x| x.1).max()?;
                let peers: Vec<_> = states
                    .iter()
                    .filter_map(|(id, (_, _, inside))| (*inside && !mine(id)).then_some(*id))
                    .collect();
                let until = last.saturating_add(if states.values().filter(|x| x.2).count() == 1 {
                    180_000
                } else {
                    86_400_000
                });
                (!peers.is_empty() && now < until).then_some((last, Lobby { id, peers, until }))
            })
            .max_by_key(|x| x.0)
            .map(|x| x.1)
    }
}
#[test]
fn refusal_or_local_hangup_keeps_the_remote_lobby() {
    for action in [CallAction::Reject, CallAction::End] {
        let (me, them, id) = ([1; 32], [2; 32], [3; 16]);
        let mut r = Roster::default();
        r.apply(id, them, &CallAction::Offer { video: false }, 10, 1);
        r.apply(id, me, &action, 12, 3);
        let lobby = r.lobby(14, |d| d == &me).unwrap();
        assert_eq!(lobby.id, id);
        assert_eq!(lobby.peers, vec![them]);
        let mut r = Roster::default();
        r.apply(id, them, &CallAction::End, 16, 5);
        r.apply(id, them, &CallAction::Accept, 15, 4);
        assert!(r.lobby(20, |d| d == &me).is_none());
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_nodes_decline_join_leave_and_redial() {
    use tokio::time::{sleep, timeout};
    let temp = tempfile::tempdir().unwrap();
    let (a, _) = Node::open(&temp.path().join("a"), "local", &Opts::default())
        .await
        .unwrap();
    a.create_space().unwrap();
    let root = temp.path().join("b");
    let login = Login {
        credentials: Default::default(),
        network: None,
        root: root.clone(),
        id: None,
        name: "B".into(),
        password: Zeroizing::new("local".into()),
        remember: false,
        invite: a.invite().await.unwrap(),
    };
    let mut b = login.open().await.unwrap();
    let l = list(&root).unwrap();
    let node = b.node.clone();
    let flags = l.space(&b.id).unwrap();
    let snapshot = || {
        inbox(&node, flags, false)
            .unwrap()
            .rows
            .into_iter()
            .find(|r| r.chat.is_none())
            .unwrap()
            .lobby
    };
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    let p = Pipe {
        tx,
        ctx: Default::default(),
    };
    timeout(Duration::from_secs(30), async {
        let photo = mycel_media::avatar_thumb(include_bytes!("../../mycel-app/src-tauri/icons/StoreLogo.png")).unwrap();
        for image in [Some(photo), None] {
            a.set_profile_photo(image.clone()).unwrap();
            loop {
                let event = b.events.recv().await.unwrap();
                if let Body::ProfilePhoto {image: received,..} = event.body {
                    assert_eq!(received,image);
                    assert_eq!(node.cached_profile_photos(&[a.device_id()])[&a.account()].1,image);
                    break;
                }
            }
        }
        for i in 0..2 {
            let (id, _) = a.call_offer(&None, false).unwrap();
            let offer = loop {
                let e = b.events.recv().await.unwrap();
                if matches!(e.body,Body::Call{call_id,action:CallAction::Offer{..}} if call_id==id)
                {
                    break e;
                }
            };
            assert!(b.node.call_should_ring(&offer));
            let unattended = inbox(&node, flags, false).unwrap();
            assert!(matches!(b.pending_ring(&unattended), Some(Update::Ring(call, None, _, false, _)) if call == id));
            assert!(a.call_peer_state(id) == Some(mycel_core::CallPeerState::Waiting));
            b.action(Action::Reject(id), &p).await.unwrap();
            assert!(!b.node.call_should_ring(&offer));
            assert!(b.pending_ring(&inbox(&node, flags, false).unwrap()).is_none());
            while a.call_peer_state(id) != Some(mycel_core::CallPeerState::Declined) {
                sleep(Duration::from_millis(40)).await;
            }
            assert_eq!(snapshot().unwrap().id, id);
            assert_eq!(a.call_id(), Some(id));
            if i == 0 {
                b.action(Action::Accept(id), &p).await.unwrap();
                while b.node.call_stats().is_empty() {
                    sleep(Duration::from_millis(40)).await;
                }
                assert!(b.node.call_peer_state(id) == Some(mycel_core::CallPeerState::Joined));
                let mut frames = b.node.call_frames();
                let mut opus =
                    opus::Encoder::new(48000, opus::Channels::Mono, opus::Application::Voip)
                        .unwrap();
                let mut packet = [0_u8; 1024];
                let len = opus.encode_float(&[0.0; 960], &mut packet[6..]).unwrap();
                packet[4..6].copy_from_slice(&(len as u16).to_be_bytes());
                while a.call_stats().is_empty() {
                    sleep(Duration::from_millis(40)).await;
                }
                a.call_send_if(id, mycel_core::AUDIO, &packet[..6 + len])
                    .unwrap();
                let got = frames.recv().await.unwrap();
                assert_eq!(got.data, &packet[..6 + len]);
                b.action(Action::Hang(id), &p).await.unwrap();
                assert_eq!(snapshot().unwrap().id, id);
            }
            a.call_end_if(id).unwrap();
            while snapshot().is_some() {
                sleep(Duration::from_millis(60)).await;
            }
        }
    })
    .await
    .unwrap();
    b.node.close().await;
    a.close().await;
}
#[test]
fn legacy_profile_association_survives_pin() {
    let t = tempfile::tempdir().unwrap();
    let f = t.path().join("spaces.json");
    fs::write(&f,br#"{"spaces":[{"id":"abc","name":"Chat","profileOwner":"old"}],"last":"abc","futureFlag":true}"#).unwrap();
    let mut l = list(t.path()).unwrap();
    assert!(l.set_pinned("abc", "", true));
    l.set_muted("abc", "peer", true);
    l.spaces[0].hidden.push("hidden".into());
    l.spaces[0].removed.push("removed".into());
    save_index(t.path(), &l).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&fs::read(f).unwrap()).unwrap();
    assert_eq!(json["spaces"][0]["profileOwner"], "old");
    assert_eq!(json["futureFlag"], true);
    assert_eq!(json["spaces"][0]["pinned"][0], "");
    let restored = list(t.path()).unwrap();
    assert!(restored.muted("abc", "peer"));
    assert_eq!(restored.spaces[0].hidden, ["hidden"]);
    assert_eq!(restored.spaces[0].removed, ["removed"]);
}
#[tokio::test]
async fn backup_import_never_replaces_active_profile() {
    let t = tempfile::tempdir().unwrap();
    let login = Login {
        credentials: Default::default(),
        network: None,
        root: t.path().into(),
        id: None,
        name: "Тест".into(),
        password: Zeroizing::new("one".into()),
        remember: false,
        invite: String::new(),
    };
    let s = login.open().await.unwrap();
    let before = s.node.send_text(&None, "история", None).unwrap();
    let path = t.path().join("copy.mycel");
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    let pipe = Pipe {
        tx,
        ctx: Default::default(),
    };
    s.action(
        Action::Records(archive::Job::Write(
            archive::Pick::Save {
                key: Zeroizing::new("second".into()),
                media: true,
                all: false,
            },
            fs::File::create_new(&path).unwrap(),
        )),
        &pipe,
    )
    .await
    .unwrap();
    #[cfg(target_os = "android")]
    let path = std::sync::Arc::new(tempfile::TempPath::try_from_path(path).unwrap());
    let import = |key: &str| archive::Job::Import(Zeroizing::new(key.into()), path.clone());
    assert!(archive::run(import("wrong"), t.path(), None).await.is_err());
    assert_eq!(list(t.path()).unwrap().spaces.len(), 1);
    let fresh = tempfile::tempdir().unwrap();
    archive::run(import("second"), fresh.path(), None)
        .await
        .unwrap();
    let recovered = list(fresh.path()).unwrap();
    assert_eq!(recovered.spaces.len(), 1);
    assert!(recovered.spaces[0].archive_only);
    archive::run(import("second"), t.path(), Some(&s))
        .await
        .unwrap();
    let l = list(t.path()).unwrap();
    assert_eq!(l.last.as_deref(), Some(s.id.as_str()));
    assert_eq!(l.spaces.len(), 2);
    assert!(l.spaces[1].archive_only);
    assert!(s.node.history(&None).unwrap().contains(&before));
    let (archive, _) = Node::open(
        &spaces::dir(t.path(), &l.spaces[1].id),
        "second",
        &Opts::default(),
    )
    .await
    .unwrap();
    assert!(archive.visible_history(&None).unwrap().contains(&before));
    archive.close().await;
    s.node.close().await;
}

#[cfg(windows)]
#[test]
#[ignore = "Requires a separate frozen profile snapshot and its existing Windows vault entry"]
fn verify_offline_snapshot() -> Result<()> {
    // No Node or network. SQLCipher may update the WAL, so only open disposable copies.
    let saved =
        PathBuf::from(std::env::var_os("MYCEL_SNAPSHOT").context("Missing MYCEL_SNAPSHOT")?);
    let source = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("org.mycel.app");
    ensure!(
        saved.canonicalize()? != source.canonicalize()?,
        "Use a snapshot"
    );
    let l = list(&saved)?;
    let mut verified = 0;
    for (i, s) in l.spaces.iter().enumerate() {
        let src = spaces::dir(&saved, &s.id);
        existing(&src)?;
        let Some(pw) = vault::load(&source, &s.id) else {
            println!("Profile {} requires manual unlock", i + 1);
            continue;
        };
        let pw = Zeroizing::new(pw);
        let tmp = tempfile::tempdir()?;
        for f in ["mycel.db", "mycel.db-wal", "mycel.db-journal", "salt"] {
            if src.join(f).try_exists()? {
                fs::copy(src.join(f), tmp.path().join(f))?;
            }
        }
        let store = mycel_store::Store::open(tmp.path(), &pw)?;
        let history = store.all_events()?;
        let unreadable = history
            .iter()
            .filter(|(_, body)| {
                postcard::from_bytes::<mycel_core::mycel_proto::Event>(body).is_err()
            })
            .count();
        let dms = history
            .iter()
            .filter_map(|(chat, _)| (chat.len() == 32).then_some(chat))
            .collect::<HashSet<_>>();
        println!(
            "Profile {} selected={} pair histories={} events={} unreadable={}",
            i + 1,
            l.last.as_ref() == Some(&s.id),
            dms.len(),
            history.len(),
            unreadable
        );
        ensure!(unreadable == 0, "Unreadable events");
        // Optional aggregate for comparing a particular day with Windows data usage.
        // Never log addresses, event contents or participant identifiers.
        if let Ok(date) = std::env::var("MYCEL_TRAFFIC_DAY") {
            let mut media = 0u64;
            let mut serialized = 0usize;
            let mut timeline = vec![];
            let mut video = 0;
            for (_, bytes) in &history {
                let event: mycel_core::mycel_proto::Event = postcard::from_bytes(bytes)?;
                let day = chrono::DateTime::from_timestamp_millis(event.timestamp_ms as i64)
                    .context("Invalid event time")?
                    .with_timezone(&chrono::Local)
                    .date_naive()
                    .to_string();
                if day != date {
                    continue;
                }
                serialized += bytes.len();
                if let Some((_, blob)) = mycel_core::media(&event) {
                    media = media.saturating_add(blob.size);
                }
                if let Body::Call { call_id, action } = event.body {
                    video += usize::from(matches!(
                        action,
                        CallAction::Offer { video: true } | CallAction::Invite { video: true, .. }
                    ));
                    timeline.push((event.timestamp_ms, call_id, event.author_device, action));
                }
            }
            timeline.sort_by_key(|e| e.0);
            let mut calls = HashMap::<Call, CallTime>::new();
            for (ms, id, from, action) in timeline {
                calls.entry(id).or_default().apply(&action, ms, from);
            }
            let minutes = calls.values().map(|t| t.elapsed).sum::<u64>() / 60_000;
            let open = calls.values().filter(|t| t.together.is_some()).count();
            println!(
                "Day {date} event bytes={serialized} media bytes={media} calls={} video offers={video} joined minutes={minutes} incomplete={open}",
                calls.len()
            );
        }
        // Verify that the current client can export and import without losing events.
        let out = tempfile::tempdir()?;
        let archive = out.path().join("copy.mycelbak");
        let key = Zeroizing::new(mycel_core::backup::new_phrase()?);
        mycel_core::backup::write(&archive, &key, &[("Offline", tmp.path(), &pw)], false)?;
        let reloaded = out.path().join("archive");
        mycel_core::backup::restore(&archive, &key, &key, |_| Ok(reloaded.clone()))?;
        let imported = mycel_store::Store::open(&reloaded, &key)?;
        let orig: HashSet<_> = history.into_iter().collect();
        let copy: HashSet<_> = imported.all_events()?.into_iter().collect();
        println!(
            "Profile {} exported={} outside original={}",
            i + 1,
            copy.len(),
            copy.difference(&orig).count()
        );
        ensure!(copy == orig, "Archive changed the set of records");
        verified += 1;
    }
    ensure!(verified > 0, "No saved profile password");
    Ok(())
}
