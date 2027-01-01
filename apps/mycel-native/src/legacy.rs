//! One-time import of 0.6.3 display settings, folders and unsent drafts.
//! Never open the live LevelDB for writing or scan unrelated browser profiles.
use super::*;
use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusty_leveldb::DB;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

pub(crate) const DONE: &str = "native-preferences-imported";
const ORIGINS: [&str; 3] = [
    "https://tauri.localhost",
    "http://tauri.localhost",
    "tauri://localhost",
];

fn path(root: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    let profile = {
        // MYCEL_DIR is also used for isolated instances and diagnostics.
        if root != PathBuf::from(std::env::var_os("APPDATA")?).join("org.mycel.app") {
            return None;
        }
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("org.mycel.app/EBWebView")
    };
    #[cfg(not(windows))]
    let profile = root.join("app_webview");
    let path = profile.join("Default/Local Storage/leveldb");
    path.join("CURRENT").is_file().then_some(path)
}

fn snapshot(dir: &Path) -> Result<DB> {
    // Recovery/compaction is confined to a bounded in-memory copy, including
    // the latest write log. No LOCK, temporary files or edits in the old app.
    let mut opt = rusty_leveldb::in_memory();
    opt.create_if_missing = false;
    let base = Path::new("mycel");
    let mut remaining = 32 * 1024 * 1024;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let f = Path::new(&name);
        if name != "CURRENT"
            && !name.to_string_lossy().starts_with("MANIFEST-")
            && !matches!(
                f.extension().and_then(|e| e.to_str()),
                Some("ldb" | "sst" | "log")
            )
        {
            continue;
        }
        let file = fs::File::open(entry.path())?;
        let size = file.metadata()?.len();
        ensure!(size <= remaining, "Объём старых настроек превышает 32 МБ");
        remaining -= size;
        let mut to = opt.env.open_writable_file(&base.join(f))?;
        ensure!(
            std::io::copy(&mut file.take(size), &mut to)? == size,
            "Настройки изменились при чтении"
        );
        to.flush()?;
    }
    Ok(DB::open(base, opt)?)
}

fn decode(data: &[u8]) -> Option<String> {
    let (&tag, bytes) = data.split_first()?;
    match tag {
        1 => Some(bytes.iter().map(|&b| char::from(b)).collect()),
        0 if bytes.len().is_multiple_of(2) => char::decode_utf16(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b)),
        )
        .collect::<Result<_, _>>()
        .ok(),
        _ => None,
    }
}

fn read(db: &mut DB, key: &str) -> Option<String> {
    ORIGINS.iter().find_map(|origin| {
        let bytes = db.get(format!("_{origin}\0\x01{key}").as_bytes())?;
        decode(&bytes)
    })
}

pub(super) fn account_names(
    root: &Path,
    spaces: &[crate::spaces::Space],
) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut old = None;
    for space in spaces
        .iter()
        .filter(|s| s.name == "Личные чаты" && !s.archive_only)
    {
        let cached = crate::vault::load(root, &space.id).and_then(|pw| {
            Node::saved_profile_name(&crate::spaces::dir(root, &space.id), &Zeroizing::new(pw))
                .ok()
                .flatten()
        });
        let name = cached.or_else(|| {
            let db = old.get_or_insert_with(|| path(root).and_then(|dir| snapshot(&dir).ok()));
            read(db.as_mut()?, &format!("acct_name:{}", space.id))
        });
        if let Some(name) = name.filter(|s| !s.trim().is_empty() && s.len() <= 512) {
            names.insert(space.id.clone(), name);
        }
    }
    names
}

pub(crate) fn import(root: &Path, id: &str, n: &Node) -> Result<()> {
    let Some(dir) = path(root) else { return Ok(()) };
    let mut db = snapshot(&dir)?;
    migrate(&mut db, id, n)?;
    n.local_set(DONE, &[1])?;
    Ok(())
}

#[derive(serde::Deserialize)]
struct LegacyFolder {
    name: String,
    chats: Vec<String>,
}

fn migrate(db: &mut DB, id: &str, n: &Node) -> Result<()> {
    if n.local_get("native-appearance").is_none() {
        let mut look = Appearance::default();
        let theme = read(db, "theme");
        let accent = read(db, "accent");
        if theme.is_some() || accent.is_some() {
            look.set_look(&format!(
                "{} {}",
                theme.as_deref().unwrap_or("system"),
                accent.as_deref().unwrap_or("amber")
            ));
        }
        if let Some(size) = read(db, "msg_size").and_then(|s| s.parse::<u8>().ok()) {
            look.size = size.clamp(12, 24);
        }
        look.animations = read(db, "mycel.animations")
            .or_else(|| read(db, "animations"))
            .as_deref()
            != Some("off");
        for (i, key) in ["wall_dark", "wall_light"].iter().enumerate() {
            let Some(v) = read(db, key) else { continue };
            let wall = match v.as_str() {
                "" | "plain" => Wallpaper::Plain,
                "mycel" => Wallpaper::Mycel,
                "lilac" => Wallpaper::Lilac,
                "mint" => Wallpaper::Mint,
                "dawn" => Wallpaper::Dawn,
                "sky" => Wallpaper::Sky,
                "sage" => Wallpaper::Sage,
                "dots" => Wallpaper::Dots,
                _ if v.starts_with("data:image/") && v.len() <= 8 * 1024 * 1024 => {
                    let Some(raw) = v
                        .split_once(";base64,")
                        .and_then(|(_, data)| STANDARD.decode(data).ok())
                    else {
                        continue;
                    };
                    if wallpaper_image(&raw).is_err() {
                        continue;
                    }
                    if n.local_get(WALL_KEYS[i]).is_none() {
                        n.local_set(WALL_KEYS[i], &raw)?;
                    }
                    Wallpaper::Photo
                }
                _ => continue,
            };
            *look.wallpaper(i == 1) = wall;
        }
        n.local_set("native-appearance", &serde_json::to_vec(&look)?)?;
    }
    if n.local_get("native-notifications").is_none() {
        let sound = read(db, "incomingSound");
        let sent = read(db, "messageSound");
        let links = read(db, "link_preview");
        if sound.is_some() || sent.is_some() || links.is_some() {
            crate::notices::Preferences {
                sound: sound.as_deref() != Some("off"),
                sent: sent.as_deref() != Some("off"),
                links: links.as_deref() != Some("0"),
                ..Default::default()
            }
            .save(n)?;
        }
    }
    if n.local_get("native-spaces-mode").is_none()
        && let Some(mode) = read(db, "mode")
    {
        n.local_set("native-spaces-mode", &[u8::from(mode == "spaces")])?;
    }
    if n.local_get("native-emoji-recent").is_none()
        && let Some(mut recent) =
            read(db, "mycel.recentEmoji").and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok())
    {
        recent.truncate(24);
        n.local_set("native-emoji-recent", &serde_json::to_vec(&recent)?)?;
    }
    let mut chats = HashMap::from([(String::new(), None)]);
    let mut ambiguous = HashSet::new();
    for peer in n.dms()? {
        let short = short(&peer);
        if chats.insert(short.clone(), Some(peer)).is_some() {
            ambiguous.insert(short);
        }
    }
    // Never associate a draft with the wrong conversation.
    chats.retain(|key, _| !ambiguous.contains(key));
    if n.local_get("native-folders").is_none()
        && let Some(items) = read(db, &format!("folders:{id}"))
            .and_then(|v| serde_json::from_str::<Vec<LegacyFolder>>(&v).ok())
    {
        let items: Vec<_> = items
            .into_iter()
            .map(|f| folders::Folder {
                title: f.name,
                chats: f
                    .chats
                    .iter()
                    .filter_map(|s| chats.get(s).copied())
                    .collect(),
            })
            .collect();
        n.local_set("native-folders", &serde_json::to_vec(&items)?)?;
    }
    if n.local_get("native-drafts").is_none() {
        let drafts: Vec<_> = chats
            .into_iter()
            .filter_map(|(key, chat)| {
                let text = read(db, &format!("draft:{id}:{key}"))?;
                (!text.is_empty()).then_some((
                    chat,
                    Draft {
                        text,
                        ..Default::default()
                    },
                ))
            })
            .collect();
        if !drafts.is_empty() {
            n.local_set("native-drafts", &serde_json::to_vec(&drafts)?)?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn copies_only_the_unlocked_space_without_overwriting_native_values() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let opt = rusty_leveldb::in_memory();
    let env = opt.env.clone();
    {
        let mut db = DB::open("fixture", opt)?;
        for (k, v) in [
            ("theme", "light"),
            ("accent", "blue"),
            ("msg_size", "21"),
            ("wall_light", "mint"),
            ("incomingSound", "off"),
            (
                "folders:demo",
                r#"[{"name":"Друзья","chats":["","deadbeef"]}]"#,
            ),
            ("draft:demo:", "Тест 📞"),
            ("draft:other:", "не импортировать"),
        ] {
            let bytes: Vec<u8> = std::iter::once(0)
                .chain(v.encode_utf16().flat_map(u16::to_le_bytes))
                .collect();
            db.put(
                format!("_https://tauri.localhost\0\x01{k}").as_bytes(),
                &bytes,
            )?;
        }
        db.put(b"_https://example.org\0\x01messageSound", b"\x01off")?;
        db.put(b"_https://tauri.localhost\0\x01link_preview", b"\x010")?;
        db.flush()?;
    }
    let base = Path::new("fixture");
    for name in env.children(base)? {
        let mut from = env.open_sequential_file(&base.join(&name))?;
        let mut to = fs::File::create(dir.path().join(name))?;
        std::io::copy(&mut from, &mut to)?;
    }
    let mut db = snapshot(dir.path())?;
    let (n, _) = Node::open(
        &dir.path().join("node"),
        "fixture",
        &mycel_core::Opts::default(),
    )
    .await?;
    n.create_space()?;
    migrate(&mut db, "demo", &n)?;
    let mut appearance: Appearance =
        serde_json::from_slice(&n.local_get("native-appearance").unwrap())?;
    assert_eq!(appearance.size, 21);
    assert_eq!(appearance.look(), "light blue");
    assert!(*appearance.wallpaper(true) == Wallpaper::Mint);
    let prefs = crate::notices::Preferences::load(&n);
    assert!(!prefs.sound && prefs.sent && !prefs.links);
    let folders: Vec<folders::Folder> =
        serde_json::from_slice(&n.local_get("native-folders").unwrap())?;
    assert_eq!(folders[0].title, "Друзья");
    assert_eq!(folders[0].chats, [None]);
    let drafts: Vec<(Chat, Draft)> =
        serde_json::from_slice(&n.local_get("native-drafts").unwrap())?;
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].1.text, "Тест 📞");
    n.local_set("native-drafts", b"[]")?;
    migrate(&mut db, "other", &n)?;
    assert_eq!(n.local_get("native-drafts").unwrap(), b"[]");
    n.close().await;
    Ok(())
}

#[cfg(windows)]
#[test]
#[ignore = "read only the old Mycel display preferences from an explicit path"]
fn check_old_display_storage() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("MYCEL_OLD_DISPLAY_STORE").unwrap());
    let mut db = snapshot(&dir)?;
    let count = [
        "theme",
        "accent",
        "msg_size",
        "wall_light",
        "wall_dark",
        "mode",
        "mycel.animations",
        "incomingSound",
        "link_preview",
    ]
    .iter()
    .filter(|k| read(&mut db, k).is_some())
    .count();
    eprintln!("Recognized {count} display settings");
    let root = PathBuf::from(std::env::var_os("APPDATA").unwrap()).join("org.mycel.app");
    let list = list(&root)?;
    let names = account_names(&root, &list.spaces);
    eprintln!(
        "Account names found: {} / {}",
        names.len(),
        list.spaces
            .iter()
            .filter(|s| s.name == "Личные чаты")
            .count()
    );
    Ok(())
}
