//! Encrypted text archives. A saved recovery phrase can open the archive after a username change.

use super::{
    DIR_ALPN, DIR_BUSY, DIR_TIMEOUT, Db, DirReq, DirResp, Node, device_cert_msg, password::respond,
    resolve,
};
use crate::{backup, serverbox::Rate};
use anyhow::{Result, bail, ensure};
use mycel_crypto::{SecretKey, verify_bytes};
use mycel_net::{Connection, EndpointAddr, Net, SendStream};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub const MAX_ARCHIVE: usize = 16 << 20;
const MAX_STORAGE: u64 = 1 << 30;

pub(super) struct Archives {
    dir: PathBuf,
    write: Mutex<()>,
}

impl Archives {
    pub(super) fn new(data: &Path) -> Self {
        Self {
            dir: data.join("text-archives"),
            write: Mutex::new(()),
        }
    }

    fn path(&self, slot: &[u8; 32]) -> PathBuf {
        self.dir.join(blake3::hash(slot).to_hex().as_str())
    }

    fn save(&self, slot: &[u8; 32], data: &[u8]) -> Result<()> {
        let _guard = self.write.lock().unwrap();
        fs::create_dir_all(&self.dir)?;
        let target = self.path(slot);
        let mut used = 0;
        for file in fs::read_dir(&self.dir)? {
            let file = file?;
            if file.path() != target && file.file_type()?.is_file() {
                used += file.metadata()?.len();
            }
        }
        ensure!(
            used + data.len() as u64 <= MAX_STORAGE,
            "server archive storage is full"
        );
        let tmp = target.with_extension("tmp");
        fs::write(&tmp, data)?;
        if let Err(e) = fs::rename(&tmp, target) {
            let _ = fs::remove_file(tmp);
            return Err(e.into());
        }
        Ok(())
    }

    pub(super) async fn serve(
        &self,
        conn: Connection,
        stream: SendStream,
        db: &Mutex<Db>,
        rate: &Rate,
        req: DirReq,
    ) -> Result<()> {
        match req {
            DirReq::GetHistory(slot) => {
                if !rate.hit("history downloads", 60) {
                    return respond(stream, DirResp::Err(DIR_BUSY.into())).await;
                }
                let response = match fs::read(self.path(&slot)) {
                    Ok(bytes) => DirResp::History(bytes),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        DirResp::Err("no text archive for this phrase".into())
                    }
                    Err(e) => return Err(e.into()),
                };
                respond(stream, response).await
            }
            DirReq::PutHistory {
                owner,
                cert,
                slot,
                size,
            } => {
                let who = *conn.remote_id().as_bytes();
                let eligible = db.lock().unwrap().by_acct.contains_key(&owner)
                    && (who == owner || verify_bytes(&owner, &device_cert_msg(&who), &cert));
                if !eligible {
                    return respond(
                        stream,
                        DirResp::Err("a registered account is required to save history".into()),
                    )
                    .await;
                }
                if !rate.hit(&format!("history {}", crate::hex(&owner)), 4) {
                    return respond(stream, DirResp::Err(DIR_BUSY.into())).await;
                }
                let size = size as usize;
                if size == 0 || size > MAX_ARCHIVE {
                    return respond(stream, DirResp::Err("text archive exceeds 16 MiB".into()))
                        .await;
                }
                respond(stream, DirResp::Ok).await?;
                let (s, mut r) = conn.accept_bi().await?;
                let bytes = r.read_to_end(size).await?;
                let response = if bytes.len() != size {
                    DirResp::Err("incomplete text archive".into())
                } else {
                    match self.save(&slot, &bytes) {
                        Ok(()) => DirResp::Ok,
                        Err(e) => DirResp::Err(e.to_string()),
                    }
                };
                respond(s, response).await
            }
            _ => unreachable!(),
        }
    }
}

fn slot(phrase: &str) -> Result<[u8; 32]> {
    Ok(blake3::derive_key(
        "Mycel text archive access v1",
        backup::phrase(phrase)?.as_bytes(),
    ))
}

async fn exchange(conn: &Connection, request: &[u8]) -> Result<DirResp> {
    let (mut s, mut r) = conn.open_bi().await?;
    s.write_all(request).await?;
    s.finish()?;
    match postcard::from_bytes(&r.read_to_end(MAX_ARCHIVE + 1024).await?)? {
        DirResp::Err(e) => bail!(e),
        response => Ok(response),
    }
}

impl Node {
    /// Save a previously sealed text backup from this registered account.
    pub async fn upload_text_archive(
        &self,
        server: &str,
        phrase: &str,
        bytes: Vec<u8>,
    ) -> Result<()> {
        self.put_archive(server, slot(phrase)?, bytes).await
    }

    pub(super) async fn put_archive(
        &self,
        server: &str,
        slot: [u8; 32],
        bytes: Vec<u8>,
    ) -> Result<()> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_ARCHIVE,
            "text archive exceeds 16 MiB"
        );
        let owner = self.account();
        let cert = self
            .st
            .lock()
            .unwrap()
            .store
            .meta("devcert")?
            .unwrap_or_default();
        let req = DirReq::PutHistory {
            owner,
            cert,
            slot,
            size: bytes.len() as u32,
        };
        let (relay, id) = resolve(server.split_whitespace().next().unwrap_or_default()).await?;
        tokio::time::timeout(DIR_TIMEOUT * 4, async {
            let conn = self
                .net
                .connect(EndpointAddr::new(id).with_relay_url(relay), DIR_ALPN)
                .await?;
            ensure!(
                matches!(
                    exchange(&conn, &postcard::to_allocvec(&req)?).await?,
                    DirResp::Ok
                ),
                "invalid archive response"
            );
            ensure!(
                matches!(exchange(&conn, &bytes).await?, DirResp::Ok),
                "invalid archive response"
            );
            Ok(())
        })
        .await?
    }
}

/// Retrieve an encrypted archive without opening or creating an account on this device.
pub async fn download(server: &str, phrase: &str) -> Result<Vec<u8>> {
    get_archive(server, slot(phrase)?).await
}

pub(super) async fn get_archive(server: &str, slot: [u8; 32]) -> Result<Vec<u8>> {
    let req = DirReq::GetHistory(slot);
    let (relay, id) = resolve(server.split_whitespace().next().unwrap_or_default()).await?;
    let (net, _, _, _incoming) =
        Net::bind(SecretKey::generate(), 0, &[relay.to_string()], false).await?;
    let result = tokio::time::timeout(DIR_TIMEOUT * 4, async {
        let conn = net
            .connect(EndpointAddr::new(id).with_relay_url(relay), DIR_ALPN)
            .await?;
        match exchange(&conn, &postcard::to_allocvec(&req)?).await? {
            DirResp::History(bytes) => Ok(bytes),
            _ => bail!("invalid archive response"),
        }
    })
    .await;
    net.close().await;
    result?
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::Opts;

    #[tokio::test(flavor = "multi_thread")]
    async fn text_archive_survives_username_release_and_needs_the_phrase() -> Result<()> {
        let data = tempfile::tempdir()?;
        let original = tempfile::tempdir()?;
        let linked_data = tempfile::tempdir()?;
        let restored = tempfile::tempdir()?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let anchor = crate::spawn_anchor(&url, data.path()).await?;
        let server = format!("{url}#{}", anchor.dir_id().unwrap());
        let opts = Opts {
            extra_relays: vec![url],
            n0: false,
            ..Opts::default()
        };
        let (a, _rx) = Node::open(original.path(), "local", &opts).await?;
        a.create_space()?;
        a.dir_register(&server, "old_name").await?;
        let phrase = backup::new_phrase()?;
        let text = "Текст из старого аккаунта";
        a.send_text(&None, text, None)?;
        let deleted = a.send_text(&None, "Удалённое сообщение", None)?;
        a.delete(deleted.id, true)?;
        let (linked, _rx) = Node::open(linked_data.path(), "linked", &opts).await?;
        linked.join(&a.device_invite().await?).await?;
        a.close().await;
        drop(a);
        let path = restored.path().join("archive.mycelbak");
        backup::write_text(&path, &phrase, ("Аккаунт", linked_data.path(), "linked"))?;
        let encrypted = fs::read(&path)?;
        assert!(
            !encrypted
                .windows(text.len())
                .any(|chunk| chunk == text.as_bytes())
        );
        linked
            .upload_text_archive(&server, &phrase, encrypted.clone())
            .await?;
        assert!(anchor.release_username("@OLD_NAME")?);
        assert!(!anchor.release_username("old_name")?);
        assert!(linked.dir_lookup(&server, "old_name").await?.is_none());
        let failed = linked.dir_register(&server, "old_name").await.unwrap_err();
        assert_eq!(failed.to_string(), super::super::DIR_RELEASED);
        linked.close().await;

        let (b, _rx) = Node::open(&restored.path().join("new"), "new local", &opts).await?;
        b.create_space()?;
        b.dir_register(&server, "old_name").await?;
        assert!(download(&server, &backup::new_phrase()?).await.is_err());
        assert_eq!(download(&server, &phrase).await?, encrypted);
        let read = restored.path().join("imported");
        backup::restore(&path, &phrase, "archive", |_, _| Ok(read.clone()))?;
        let (archive, _rx) = Node::open(&read, "archive", &opts).await?;
        let events = archive.history(&None)?;
        assert!(
            events.iter().any(
                |e| matches!(&e.body, mycel_proto::EventBody::Text { text: v, .. } if v == text)
            )
        );
        assert!(!events.iter().any(|e| e.id == deleted.id));
        archive.close().await;
        b.close().await;
        Ok(())
    }
}
