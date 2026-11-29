//! Offline first contact: a signed directory link carries an MLS KeyPackage. The caller
//! creates the pair and deposits its encrypted Welcome in the recipient's mailbox.

use super::{CONTACT_LINK, DirRecord};
use crate::{Envelope, Mailbox, Node, SignedAddr, State, SyncMsg, envelope_id, hex, now_ms};
use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE32_NOPAD;
use mycel_crypto::verify_addr;
use mycel_net::EndpointTicket;
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};

pub(crate) const WELCOME_VERSION: u8 = 2;
type ContactLink = ([u8; 16], String, Vec<String>);

#[derive(Deserialize, Serialize)]
pub(super) struct Advertisement {
    kp: Vec<u8>,
    mailboxes: Vec<[u8; 32]>,
}

#[derive(Deserialize, Serialize)]
struct Welcome {
    recipient: [u8; 32],
    addr: SignedAddr,
    mls: Vec<u8>,
}

#[derive(Deserialize, Serialize)]
struct Outgoing {
    inbox: [u8; 16],
    mailboxes: Vec<String>,
    env: Envelope,
}

pub(super) fn advertisement(st: &State, node: &Node) -> Result<Advertisement> {
    let at = now_ms()?;
    let saved = st
        .store
        .meta("offline_kp")?
        .map(|v| postcard::from_bytes::<(u64, Vec<u8>)>(&v))
        .transpose()?;
    let kp = match saved {
        Some((created, kp)) if at.saturating_sub(created) < 30 * 86_400_000 => kp,
        _ => {
            let kp = st.mls.key_package(true)?;
            st.save_mls()?;
            st.store
                .set_meta("offline_kp", &postcard::to_allocvec(&(at, &kp))?)?;
            node.push_registered.lock().unwrap().clear();
            kp
        }
    };
    Ok(Advertisement {
        kp,
        mailboxes: node
            .mailbox
            .iter()
            .map(|b| *blake3::hash(b.url.as_bytes()).as_bytes())
            .collect(),
    })
}

pub(crate) fn inbox(secret: &[u8]) -> [u8; 16] {
    blake3::derive_key("Mycel directory welcome inbox v1", secret)[..16]
        .try_into()
        .unwrap()
}

pub(crate) fn receive(
    st: &mut State,
    env: &Envelope,
    me: [u8; 32],
    from: Option<[u8; 32]>,
) -> Result<bool> {
    ensure!(
        env.version == WELCOME_VERSION && env.space_id == env.group_id[..16] && env.epoch == 0,
        "invalid contact envelope"
    );
    if st.chat_of(&env.group_id)?.is_some() {
        return Ok(false);
    }
    ensure!(
        st.store.meta("offline_kp")?.is_some(),
        "offline contacts are unavailable"
    );
    let invite: Welcome = postcard::from_bytes(&env.ciphertext)?;
    let ticket: EndpointTicket = invite.addr.ticket.parse()?;
    let peer = *ticket.endpoint_addr().id.as_bytes();
    ensure!(
        invite.recipient == me && peer != me && from.is_none_or(|who| who == peer),
        "wrong contact recipient"
    );
    ensure!(verify_addr(&invite.addr, &peer), "invalid contact address");
    st.mls.join_pair(&env.group_id, &me, &peer, &invite.mls)?;
    st.save_mls()?;
    st.add_contact(env.group_id, st.account_of(&peer)?)?;
    st.add_stranger(peer)?;
    st.store
        .upsert_peer(&peer, &postcard::to_allocvec(&invite.addr)?)?;
    Ok(true)
}

impl Node {
    /// The signed directory name shown before the contact's first profile event arrives.
    pub fn directory_contact_name(&self, peer: &[u8; 32]) -> Option<String> {
        let bytes = self
            .st
            .lock()
            .unwrap()
            .store
            .meta(&format!("dir_display:{}", hex(peer)))
            .ok()??;
        String::from_utf8(bytes).ok()
    }

    pub(super) fn can_create_offline_contact(&self) -> bool {
        let me = self.device_id();
        let st = self.st.lock().unwrap();
        match (st.group(), st.mine(me)) {
            (Ok(group), Ok(mine)) => !st
                .mls
                .members(&group)
                .iter()
                .any(|d| *d != me && mine.contains(d)),
            _ => false,
        }
    }

    pub(super) async fn add_offline_contact(
        &self,
        record: &DirRecord,
        prefer_direct: bool,
    ) -> Result<Option<[u8; 32]>> {
        let b32 = record
            .link
            .strip_prefix(CONTACT_LINK)
            .context("not a contact link")?;
        let bytes = BASE32_NOPAD.decode(b32.as_bytes())?;
        let ((secret, ticket, _), rest) = postcard::take_from_bytes::<ContactLink>(&bytes)?;
        if rest.is_empty() {
            return Ok(None);
        }
        let Ok((ad, flags)) = postcard::take_from_bytes::<Advertisement>(rest) else {
            return Ok(None);
        };
        let mailboxes: Vec<_> = self
            .mailbox
            .iter()
            .filter(|b| {
                ad.mailboxes
                    .contains(blake3::hash(b.url.as_bytes()).as_bytes())
            })
            .map(|b| b.url.clone())
            .collect();
        if mailboxes.is_empty() {
            return Ok(None);
        }
        // If both ends can connect, the original handshake also attaches sibling devices.
        if prefer_direct
            && (!self.can_create_offline_contact() || flags.first() == Some(&1))
            && let Ok(Ok(conn)) = tokio::time::timeout(
                std::time::Duration::from_millis(1500),
                self.net.connect(
                    ticket.parse::<EndpointTicket>()?.into(),
                    mycel_net::JOIN_ALPN,
                ),
            )
            .await
        {
            conn.close(0u32.into(), b"");
            return Ok(None);
        }
        let me = self.device_id();
        let peer = self.account_of(&record.key);
        ensure!(peer != self.account() && record.key != me, "this is you");
        let from = self.my_addr()?;
        let key = format!("offline_out:{}", hex(&peer));
        {
            let mut st = self.st.lock().unwrap();
            if st.gid(&Some(peer)).is_err() {
                let mut gid = [0; 32];
                getrandom::fill(&mut gid)?;
                st.mls.create_group(&gid)?;
                let (ids, _, mls) = st.mls.add_members(&gid, &[ad.kp])?;
                ensure!(ids == [record.key], "KeyPackage is not the contact's");
                let env = Envelope {
                    version: WELCOME_VERSION,
                    space_id: gid[..16].try_into()?,
                    group_id: gid,
                    epoch: 0,
                    ciphertext: postcard::to_allocvec(&Welcome {
                        recipient: record.key,
                        addr: from,
                        mls,
                    })?,
                };
                let out = Outgoing {
                    inbox: inbox(&secret),
                    mailboxes,
                    env,
                };
                st.save_mls()?;
                st.add_contact(gid, peer)?;
                st.store.upsert_peer(&record.key, ticket.as_bytes())?;
                let name = record.name.trim_end_matches(super::UNLISTED).trim();
                let name = if name.is_empty() {
                    record.username.as_str()
                } else {
                    name
                };
                st.store
                    .set_meta(&format!("dir_display:{}", hex(&peer)), name.as_bytes())?;
                st.store.set_meta(&key, &postcard::to_allocvec(&out)?)?;
            }
        }
        self.retry_offline_contact(peer).await?;
        Ok(Some(peer))
    }

    pub(super) async fn retry_offline_contact(&self, peer: [u8; 32]) -> Result<()> {
        let key = format!("offline_out:{}", hex(&peer));
        let entry = self.st.lock().unwrap().store.meta(&key)?;
        let Some(entry) = entry else { return Ok(()) };
        let out: Outgoing = postcard::from_bytes(&entry)?;
        let body = postcard::to_allocvec(&out.env)?;
        let path = format!(
            "/box/{}/{}",
            Mailbox::topic(&out.inbox),
            hex(&envelope_id(&out.env))
        );
        let headers = crate::serverbox::sign(self.net.secret_key(), "POST", &path, &body);
        let mut requests: n0_future::FuturesUnordered<_> = self
            .mailbox
            .iter()
            .filter(|b| out.mailboxes.contains(&b.url))
            .map(|b| async {
                let mut req = b
                    .http
                    .post(format!("{}{path}", b.url))
                    .header("x-push", "1")
                    .body(body.clone());
                for (k, v) in &headers {
                    req = req.header(*k, v);
                }
                req.send().await?.error_for_status()
            })
            .collect();
        while let Some(result) = requests.next().await {
            if result.is_ok() {
                let peers = {
                    let st = self.st.lock().unwrap();
                    st.store.take_meta(&key)?;
                    st.peers_of(&out.env.group_id)?
                };
                self.broadcast(peers, SyncMsg::Envs(vec![out.env]));
                self.push_registered.lock().unwrap().clear();
                if let Err(e) = self.refresh_profile(true) {
                    eprintln!("mycel: could not announce contact profile: {e}");
                }
                return Ok(());
            }
        }
        bail!("contact mailbox unavailable")
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::Opts;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_search_delivers_first_message_after_both_clients_restart() -> Result<()> {
        first_message(false).await?;
        first_message(true).await
    }

    async fn first_message(linked_target: bool) -> Result<()> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let server = format!("http://127.0.0.1:{port}");
        let data = tempfile::tempdir()?;
        let a_data = tempfile::tempdir()?;
        let linked_data = tempfile::tempdir()?;
        let b_data = tempfile::tempdir()?;
        let anchor = crate::spawn_anchor(&server, data.path()).await?;
        let opts = Opts {
            extra_relays: vec![server.clone()],
            mailbox: Some(server.clone()),
            n0: false,
            ..Opts::default()
        };
        let server = format!("{server}#{}", anchor.dir_id().unwrap());
        let (a, _rx) = Node::open(a_data.path(), "receiver", &opts).await?;
        a.create_space()?;
        a.set_profile("Человек", "", 2)?;
        let (selected, peer) = if linked_target {
            let (linked, _rx) = Node::open(linked_data.path(), "receiver", &opts).await?;
            linked.join(&a.device_invite().await?).await?;
            linked.dir_register(&server, "offline_name").await?;
            let id = linked.device_id();
            linked.close().await;
            (linked_data.path(), id)
        } else {
            a.dir_register(&server, "offline_name").await?;
            (a_data.path(), a.device_id())
        };
        a.close().await;
        drop(a);

        let (b, _rx) = Node::open(b_data.path(), "sender", &opts).await?;
        b.create_space()?;
        b.set_profile("Отправитель", "", 1)?;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(8), b.dir_add(&server, "offline_name"))
                .await??,
            peer
        );
        assert_eq!(b.dir_add(&server, "offline_name").await?, peer);
        let sender = b.device_id();
        let sent = b.send_text(&Some(peer), "первое сообщение", None)?;
        tokio::time::timeout(Duration::from_secs(8), async {
            while !b.stored.0.lock().unwrap().contains(&sent.id) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await?;
        b.close().await;
        drop(b);

        let (a, mut rx) = Node::open(selected, "receiver", &opts).await?;
        a.sync_now().await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(event) = rx.recv().await {
                if event.id == sent.id {
                    break;
                }
            }
        })
        .await?;
        assert_eq!(a.contacts()?, [sender]);
        assert!(a.history(&Some(sender))?.iter().any(|e| e.id == sent.id));
        a.close().await;
        Ok(())
    }
}
