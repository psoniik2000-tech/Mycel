//! Spaces on this device: each has its own data folder `<root>/spaces/<id>` (DB, node, media),
//! listed with names in `<root>/spaces.json`.

use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Serialize, Deserialize, Clone)]
pub struct Space {
    pub id: String,
    pub name: String,
    /// Imported history without its original MLS group; it must remain read-only.
    #[serde(default, rename = "archiveOnly")]
    pub archive_only: bool,
    /// Personal profile under which this group was created or joined. Legacy
    /// groups did not record that association; None leaves them separately
    /// openable from the account picker, never guessed into a profile.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "profileOwner"
    )]
    pub profile_owner: Option<String>,
    /// Chats without notifications on this device (the UI's chat ids).
    #[serde(default)]
    pub muted: Vec<String>,
    /// Chats at the top of the list, in pinning order, at most `MAX_PINNED`.
    #[serde(default)]
    pub pinned: Vec<String>,
    /// Chats moved to the archive; a new message brings one back unless it is muted.
    #[serde(default)]
    pub archived: Vec<String>,
    /// Deleted chats: left out of the list while they have no messages.
    #[serde(default)]
    pub hidden: Vec<String>,
    /// People removed from «Люди» on this device (the protocol has no kick).
    #[serde(default)]
    pub removed: Vec<String>,
}

pub const MAX_PINNED: usize = 5;

#[derive(Serialize, Deserialize, Default)]
pub struct List {
    pub spaces: Vec<Space>,
    /// Opened last: the app opens it at start.
    pub last: Option<String>,
    /// Connection settings of the last unlock: a push opens that space without the UI (lib.rs `pull`).
    #[serde(default)]
    pub n0: bool,
    #[serde(default)]
    pub relays: Vec<String>,
    #[serde(default)]
    pub mailbox: Option<String>,
}

/// What a node keeps in its folder; `salt` goes last, so an interrupted move is redone next start.
const DATA: [&str; 8] = [
    "mycel.db",
    "mycel.db-wal",
    "mycel.db-shm",
    "mycel.db-journal",
    "blobs",
    "media",
    "tmp",
    "salt",
];

pub fn dir(root: &Path, id: &str) -> PathBuf {
    root.join("spaces").join(id)
}

pub fn new_id() -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:x}", t.as_nanos())
}

impl List {
    /// Reads the list. Data from before spaces (right in `<root>`) becomes space `main`; folders of
    /// removed spaces that could not be deleted then (files still open) are deleted now.
    pub fn load(root: &Path) -> Result<Self> {
        let mut l: Self = match std::fs::read(root.join("spaces.json")) {
            Ok(b) => {
                serde_json::from_slice(&b).map_err(|e| Error::new(ErrorKind::InvalidData, e))?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e),
        };
        if root.join("salt").exists() {
            let d = dir(root, "main");
            std::fs::create_dir_all(&d)?;
            for f in DATA {
                if root.join(f).exists() {
                    std::fs::rename(root.join(f), d.join(f))?;
                }
            }
            if !l.spaces.iter().any(|s| s.id == "main") {
                l.spaces.insert(
                    0,
                    Space {
                        id: "main".into(),
                        name: "Моё пространство".into(),
                        archive_only: false,
                        profile_owner: None,
                        muted: vec![],
                        pinned: vec![],
                        archived: vec![],
                        hidden: vec![],
                        removed: vec![],
                    },
                );
                l.last = Some("main".into());
            }
            l.save(root)?;
        }
        if let Ok(rd) = std::fs::read_dir(root.join("spaces")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !l.spaces.iter().any(|s| s.id == name) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        Ok(l)
    }

    pub fn space(&self, id: &str) -> Option<&Space> {
        self.spaces.iter().find(|s| s.id == id)
    }

    pub fn profile(&self, id: &str) -> Option<&str> {
        let space = self.space(id)?;
        if space.archive_only {
            return None;
        }
        if space.name == "Личные чаты" {
            return Some(&space.id);
        }
        let p = self.space(space.profile_owner.as_deref()?)?;
        (p.name == "Личные чаты" && !p.archive_only).then_some(p.id.as_str())
    }

    /// Auto-open or forward only within the same account. Explicitly opening
    /// another local space remains available from the account picker.
    pub fn same_profile(&self, a: &str, b: &str) -> bool {
        match (self.profile(a), self.profile(b)) {
            (Some(a), Some(b)) => a == b,
            (None, None) => [a, b].iter().all(|id| {
                self.space(id)
                    .is_some_and(|s| !s.archive_only && s.profile_owner.is_none())
            }),
            _ => false,
        }
    }

    pub fn muted(&self, space: &str, chat: &str) -> bool {
        let s = self.space(space);
        s.is_some_and(|s| s.muted.iter().any(|c| c == chat))
    }

    pub fn set_muted(&mut self, space: &str, chat: &str, on: bool) {
        if let Some(s) = self.spaces.iter_mut().find(|s| s.id == space) {
            s.muted.retain(|c| c != chat);
            if on {
                s.muted.push(chat.into());
            }
        }
    }

    pub fn set_all_muted(&mut self, space: &str, chats: Vec<String>) {
        if let Some(s) = self.spaces.iter_mut().find(|s| s.id == space) {
            s.muted = chats;
        }
    }

    /// False: `MAX_PINNED` chats are pinned already.
    pub fn set_pinned(&mut self, space: &str, chat: &str, on: bool) -> bool {
        let Some(s) = self.spaces.iter_mut().find(|s| s.id == space) else {
            return true;
        };
        if !on {
            s.pinned.retain(|c| c != chat);
        } else if !s.pinned.iter().any(|c| c == chat) {
            if s.pinned.len() >= MAX_PINNED {
                return false;
            }
            s.pinned.push(chat.into());
        }
        true
    }

    /// Archiving also unpins.
    pub fn set_archived(&mut self, space: &str, chat: &str, on: bool) {
        if let Some(s) = self.spaces.iter_mut().find(|s| s.id == space) {
            s.archived.retain(|c| c != chat);
            if on {
                s.pinned.retain(|c| c != chat);
                s.archived.push(chat.into());
            }
        }
    }

    /// Load, change, save, one at a time: a command and an arriving message must not undo each other.
    pub fn edit<T>(root: &Path, f: impl FnOnce(&mut Self) -> T) -> Result<T> {
        static LOCK: Mutex<()> = Mutex::new(());
        let _one = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = Self::load(root)?;
        let out = f(&mut l);
        l.save(root)?;
        Ok(out)
    }

    /// Something new came to `chat`: an archived chat with sound returns to the list.
    /// True if the chat is muted (no notification then).
    pub fn arrived(root: &Path, space: &str, chat: &str) -> bool {
        let Ok(l) = Self::load(root) else {
            return false;
        };
        let muted = l.muted(space, chat);
        let s = l.space(space);
        if !muted && s.is_some_and(|s| s.archived.iter().any(|c| c == chat)) {
            // A failed write only leaves the chat in the archive: the notification still shows.
            let _ = Self::edit(root, |l| l.set_archived(space, chat, false));
        }
        muted
    }

    /// Written via a temp file, so a crash never leaves a broken list.
    pub fn save(&self, root: &Path) -> Result<()> {
        std::fs::create_dir_all(root)?;
        let tmp = root.join("spaces.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, root.join("spaces.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_profile_list_keeps_identity_last_space_and_unassigned_groups() {
        let old = r#"{"last":"a","n0":false,"spaces":[
            {"id":"a","name":"Личные чаты","muted":["1011"],"pinned":["1112"]},
            {"id":"b","name":"Личные чаты","archived":["2022"]},
            {"id":"legacy","name":"Неизвестный прежний владелец"},
            {"id":"archive","name":"Личные чаты","archiveOnly":true}
        ]}"#;
        let mut records: List = serde_json::from_str(old).unwrap();
        assert_eq!(records.last.as_deref(), Some("a"));
        assert_eq!(records.profile("a"), Some("a"));
        assert_eq!(records.profile("b"), Some("b"));
        assert_eq!(records.profile("legacy"), None);
        assert_eq!(records.profile("archive"), None);
        assert!(records.muted("a", "1011"));
        assert!(!records.muted("b", "1011"));
        assert!(!records.same_profile("a", "b"));
        assert!(!records.same_profile("a", "legacy"));
        // Old groups stay in the explicit picker; their owner is not guessed.
        assert!(records.space("legacy").is_some());
        let new: Space =
            serde_json::from_str(r#"{"id":"new","name":"New Group","profileOwner":"b"}"#).unwrap();
        records.spaces.push(new);
        let reloaded: List =
            serde_json::from_slice(&serde_json::to_vec(&records).unwrap()).unwrap();
        assert!(reloaded.same_profile("b", "new"));
        assert!(!reloaded.same_profile("a", "new"));
        assert_eq!(reloaded.space("a").unwrap().pinned, ["1112"]);
        assert_eq!(reloaded.space("b").unwrap().archived, ["2022"]);
        assert!(!reloaded.same_profile("archive", "legacy"));
    }

    #[test]
    fn moves_old_data_into_main_and_drops_orphans() {
        let root = std::env::temp_dir().join(format!("mycel-spaces-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("blobs")).unwrap();
        std::fs::write(root.join("salt"), b"s").unwrap();
        std::fs::write(root.join("mycel.db"), b"db").unwrap();
        std::fs::write(root.join("blobs").join("x"), b"x").unwrap();
        std::fs::create_dir_all(dir(&root, "gone")).unwrap();

        let l = List::load(&root).unwrap();
        assert_eq!(l.spaces.len(), 1);
        assert_eq!(l.last.as_deref(), Some("main"));
        let d = dir(&root, "main");
        assert_eq!(std::fs::read(d.join("mycel.db")).unwrap(), b"db");
        assert_eq!(std::fs::read(d.join("blobs").join("x")).unwrap(), b"x");
        assert!(!root.join("salt").exists() && !dir(&root, "gone").exists());

        let mut l = List::load(&root).unwrap();
        assert_eq!(l.spaces.len(), 1);
        assert!(d.join("salt").exists());

        l.set_muted("main", "", true);
        l.set_muted("main", "", true);
        l.save(&root).unwrap();
        let mut l = List::load(&root).unwrap();
        assert!(l.muted("main", "") && !l.muted("main", "ab") && !l.muted("gone", ""));
        l.set_muted("main", "", false);
        assert!(!l.muted("main", ""));

        for c in ["a", "b", "c", "d", "e"] {
            assert!(l.set_pinned("main", c, true));
        }
        // The limit holds; pinning again keeps the place; archiving unpins.
        assert!(!l.set_pinned("main", "f", true) && l.set_pinned("main", "a", true));
        l.set_archived("main", "b", true);
        assert_eq!(l.spaces[0].pinned, ["a", "c", "d", "e"]);
        l.set_archived("main", "q", true);
        l.set_muted("main", "q", true);
        l.save(&root).unwrap();

        // A new message: the muted chat stays archived, the one with sound comes back.
        assert!(List::arrived(&root, "main", "q"));
        assert!(!List::arrived(&root, "main", "b"));
        assert_eq!(List::load(&root).unwrap().spaces[0].archived, ["q"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
