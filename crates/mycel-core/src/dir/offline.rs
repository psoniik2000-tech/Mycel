//! Offline first contact: a signed directory link carries an MLS KeyPackage. The caller
//! creates the pair and deposits its encrypted Welcome in the recipient's mailbox.

use super::{CONTACT_LINK, DirRecord};
use crate::{
    Envelope, Event, Mailbox, Node, SignedAddr, State, SyncMsg, envelope_id, hex, now_ms,
    verify_event,
};
use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE32_NOPAD;
use mycel_crypto::{mls::Mls, verify_addr};
use mycel_net::EndpointTicket;
use n0_future::StreamExt;
use serde::{Deserialize, Serialize};

pub(crate) const WELCOME_VERSION: u8 = 2;
pub(crate) const SNAPSHOT_VERSION: u8 = 3;
const SNAPSHOT_BYTES: usize = 512 << 10;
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

#[derive(Deserialize, Serialize)]
struct Snapshot {
    group: [u8; 32],
    contact_welcome: Envelope,
    name: Vec<u8>,
    record: Option<DirRecord>,
    events: Vec<Event>,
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
    let (invite, follow_up) = postcard::take_from_bytes::<Welcome>(&env.ciphertext)?;
    let ticket: EndpointTicket = invite.addr.ticket.parse()?;
    let peer = *ticket.endpoint_addr().id.as_bytes();
    ensure!(
        invite.recipient == me && peer != me && from.is_none_or(|who| who == peer),
        "wrong contact recipient"
    );
    ensure!(verify_addr(&invite.addr, &peer), "invalid contact address");
    st.mls.join_pair(&env.group_id, &me, &peer, &invite.mls)?;
    st.add_contact(env.group_id, st.account_of(&peer)?)?;
    st.add_stranger(peer)?;
    st.store
        .upsert_peer(&peer, &postcard::to_allocvec(&invite.addr)?)?;
    st.save_mls()?;
    if let Ok(commit) = postcard::from_bytes::<Envelope>(follow_up)
        && commit.group_id == env.group_id
        && commit.version == 1
        && commit.epoch == st.mls.epoch(&env.group_id)
        && let Err(error) = st.receive(&commit, me)
    {
        eprintln!("mycel: contact device update failed: {error}");
    }
    Ok(true)
}

pub(crate) fn receive_snapshot(st: &mut State, env: &Envelope, me: [u8; 32]) -> Result<()> {
    let space = st.group()?;
    ensure!(
        env.space_id == space[..16] && env.epoch == 0,
        "foreign device snapshot"
    );
    if st.store.has_envelope(&envelope_id(env))? {
        return Ok(());
    }
    let (from, welcome, data): ([u8; 32], &[u8], &[u8]) = postcard::from_bytes(&env.ciphertext)?;
    if from == me || !st.mine(me)?.contains(&from) || !st.mls.members(&space).contains(&from) {
        return Ok(());
    }
    let data = st.mls.open_snapshot(&from, welcome, data)?;
    ensure!(
        data.len() <= SNAPSHOT_BYTES + (64 << 10),
        "snapshot too large"
    );
    let snapshot: Snapshot = postcard::from_bytes(&data)?;
    let gid = env.group_id;
    let welcome = snapshot.contact_welcome;
    ensure!(
        snapshot.group == gid
            && welcome.group_id == gid
            && welcome.version == 1
            && welcome.epoch == 0,
        "snapshot for another chat"
    );
    if st.chat_of(&gid)?.is_none() {
        st.receive(&welcome, me)?;
    }
    let peer = st
        .chat_of(&gid)?
        .flatten()
        .context("missing snapshot contact")?;
    let members = st.mls.members(&gid);
    ensure!(
        st.contacts()?.contains(&gid) && members.contains(&from),
        "sender outside snapshot chat"
    );
    if let Some(record) = snapshot.record {
        record.check()?;
        ensure!(
            members.contains(&record.key) && !st.mine(me)?.contains(&record.key),
            "directory name for another contact"
        );
        ensure!(
            snapshot.name == display(&record).as_bytes(),
            "directory display name mismatch"
        );
    }
    if !snapshot.name.is_empty() && snapshot.name.len() <= 256 {
        // A copy can present the name, while only the original device migrates the chat.
        st.store
            .set_meta(&format!("dir_copy:{}", hex(&peer)), &snapshot.name)?;
    }
    let now = now_ms()?;
    for ev in snapshot.events {
        if ev.expires_ms().is_none_or(|expiry| expiry > now)
            && members.contains(&ev.author_device)
            && verify_event(&ev)
            && st
                .store
                .meta(&format!("removed-event:{}", hex(&ev.id)))?
                .is_none()
        {
            st.store_event(&ev, &Some(peer))?;
        }
    }
    st.store_env(env)?;
    st.history_changed = true;
    Ok(())
}

fn display(record: &DirRecord) -> &str {
    let name = record.name.trim_end_matches(super::UNLISTED).trim();
    if name.is_empty() {
        &record.username
    } else {
        name
    }
}

fn add_siblings(
    st: &mut State,
    gid: [u8; 32],
    siblings: &[([u8; 32], Vec<u8>)],
) -> Result<(Envelope, Envelope)> {
    let epoch = st.mls.epoch(&gid);
    let kps: Vec<_> = siblings.iter().map(|(_, kp)| kp.clone()).collect();
    let (ids, commit, welcome) = st.mls.add_members(&gid, &kps)?;
    ensure!(
        ids.iter().eq(siblings.iter().map(|(id, _)| id)),
        "wrong device KeyPackage"
    );
    let commit = st.envelope(gid, commit, epoch)?;
    let welcome = st.envelope(gid, welcome, 0)?;
    st.store_env(&commit)?;
    st.store_env(&welcome)?;
    Ok((commit, welcome))
}

impl Node {
    /// The signed directory name shown before the contact's first profile event arrives.
    pub fn directory_contact_name(&self, peer: &[u8; 32]) -> Option<String> {
        let st = self.st.lock().unwrap();
        let bytes = st
            .store
            .meta(&format!("dir_display:{}", hex(peer)))
            .ok()?
            .or_else(|| {
                st.store
                    .meta(&format!("dir_copy:{}", hex(peer)))
                    .ok()
                    .flatten()
            })?;
        String::from_utf8(bytes).ok()
    }

    fn make_snapshots(
        &self,
        st: &State,
        siblings: &[([u8; 32], Vec<u8>)],
        snapshot: Snapshot,
    ) -> Result<Vec<Envelope>> {
        let mut envs = Vec::new();
        let mut snapshot = snapshot;
        let events = std::mem::take(&mut snapshot.events);
        let mut size = 0;
        let make = |snapshot: &Snapshot| -> Result<Envelope> {
            let mut id = [0; 32];
            getrandom::fill(&mut id)?;
            let (welcome, ciphertext) = Mls::seal_snapshot(
                self.net.secret_key(),
                &id,
                siblings,
                &postcard::to_allocvec(snapshot)?,
            )?;
            Ok(Envelope {
                version: SNAPSHOT_VERSION,
                group_id: snapshot.group,
                space_id: st.group()?[..16].try_into()?,
                epoch: 0,
                ciphertext: postcard::to_allocvec(&(self.device_id(), welcome, ciphertext))?,
            })
        };
        for e in events {
            let len = postcard::to_allocvec(&e)?.len();
            if len > SNAPSHOT_BYTES {
                continue;
            }
            if size + len > SNAPSHOT_BYTES {
                envs.push(make(&snapshot)?);
                snapshot.events.clear();
                size = 0;
            }
            size += len;
            snapshot.events.push(e);
        }
        envs.push(make(&snapshot)?);
        Ok(envs)
    }

    pub(crate) fn repair_offline_contacts(&self) -> Result<()> {
        if self.devices().len() == 1 {
            return Ok(());
        }
        let siblings = self.sibling_kps()?;
        if siblings.is_empty() {
            return Ok(());
        }
        let contacts = self.st.lock().unwrap().contacts()?;
        for gid in contacts {
            if let Err(error) = self.repair_offline_contact(gid, &siblings) {
                eprintln!(
                    "mycel: could not repair contact {}: {error}",
                    hex(&gid[..4])
                );
            }
        }
        Ok(())
    }

    fn repair_offline_contact(
        &self,
        gid: [u8; 32],
        siblings: &[([u8; 32], Vec<u8>)],
    ) -> Result<()> {
        let (commit, envelopes, peers, our_peers, space) = {
            let mut st = self.st.lock().unwrap();
            let Some(Some(peer)) = st.chat_of(&gid)? else {
                return Ok(());
            };
            let members = st.mls.members(&gid);
            let Some(name) = ([peer]
                .iter()
                .chain(members.iter().filter(|d| **d != self.device_id())))
            .find_map(|id| {
                st.store
                    .meta(&format!("dir_display:{}", hex(id)))
                    .ok()
                    .flatten()
            }) else {
                return Ok(());
            };
            let space = st.group()?;
            let space_members = st.mls.members(&space);
            let missing: Vec<_> = siblings
                .iter()
                .filter(|(id, _)| space_members.contains(id) && !members.contains(id))
                .cloned()
                .collect();
            if missing.is_empty() {
                return Ok(());
            }
            let now = now_ms()?;
            let mut size = 0;
            let mut events = Vec::new();
            for row in st.store.events(&peer)?.into_iter().rev() {
                let ev: Event = postcard::from_bytes(&row)?;
                if ev.expires_ms().is_some_and(|expiry| expiry <= now)
                    || !members.contains(&ev.author_device)
                {
                    continue;
                }
                size += row.len();
                if size > crate::LINK_HISTORY {
                    break;
                }
                events.push(ev);
            }
            events.reverse();
            let (commit, welcome) = add_siblings(&mut st, gid, &missing)?;
            let mut envelopes = self.make_snapshots(
                &st,
                &missing,
                Snapshot {
                    group: gid,
                    contact_welcome: welcome.clone(),
                    name,
                    record: None,
                    events,
                },
            )?;
            for env in &envelopes {
                st.store_env(env)?;
            }
            st.save_mls()?;
            envelopes.insert(0, welcome);
            let our_peers: Vec<_> = missing
                .iter()
                .filter_map(|(id, _)| st.store.peer(id).ok())
                .collect();
            (commit, envelopes, st.peers_of(&gid)?, our_peers, space)
        };
        self.post_box(&commit, false, None);
        self.broadcast(peers, SyncMsg::Envs(vec![commit]));
        for env in envelopes {
            self.post_box_at(&env, &space[..16], false, None);
            self.broadcast(our_peers.clone(), SyncMsg::Envs(vec![env]));
        }
        Ok(())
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
        let siblings = self.sibling_kps()?;
        let sibling_welcome = {
            let mut st = self.st.lock().unwrap();
            if st.gid(&Some(peer)).is_err() {
                let mut gid = [0; 32];
                getrandom::fill(&mut gid)?;
                st.mls.create_group(&gid)?;
                let (ids, _, mls) = st.mls.add_members(&gid, &[ad.kp])?;
                ensure!(ids == [record.key], "KeyPackage is not the contact's");
                let mut env = Envelope {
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
                st.add_contact(gid, peer)?;
                let welcome = if siblings.is_empty() {
                    None
                } else {
                    let (commit, welcome) = add_siblings(&mut st, gid, &siblings)?;
                    env.ciphertext.extend(postcard::to_allocvec(&commit)?);
                    let mut envelopes = self.make_snapshots(
                        &st,
                        &siblings,
                        Snapshot {
                            group: gid,
                            contact_welcome: welcome.clone(),
                            name: display(record).as_bytes().to_vec(),
                            record: Some(record.clone()),
                            events: vec![],
                        },
                    )?;
                    for snapshot in &envelopes {
                        st.store_env(snapshot)?;
                    }
                    envelopes.insert(0, welcome);
                    let peers: Vec<_> = siblings
                        .iter()
                        .filter_map(|(id, _)| st.store.peer(id).ok())
                        .collect();
                    Some((envelopes, st.group()?, peers))
                };
                let out = Outgoing {
                    inbox: inbox(&secret),
                    mailboxes,
                    env,
                };
                st.save_mls()?;
                st.store.upsert_peer(&record.key, ticket.as_bytes())?;
                st.store.set_meta(
                    &format!("dir_display:{}", hex(&peer)),
                    display(record).as_bytes(),
                )?;
                st.store.set_meta(&key, &postcard::to_allocvec(&out)?)?;
                welcome
            } else {
                None
            }
        };
        if let Some((envelopes, space, peers)) = sibling_welcome {
            for env in envelopes {
                self.post_box_at(&env, &space[..16], false, None);
                self.broadcast(peers.clone(), SyncMsg::Envs(vec![env]));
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
                // Older clients apply this separately after accepting the original pair Welcome.
                if let Ok((_, tail)) = postcard::take_from_bytes::<Welcome>(&out.env.ciphertext)
                    && let Ok(commit) = postcard::from_bytes(tail)
                {
                    self.post_box(&commit, false, None);
                    self.broadcast(peers.clone(), SyncMsg::Envs(vec![commit]));
                }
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
        first_message(false, false, false).await?;
        first_message(true, false, false).await?;
        first_message(false, true, false).await?;
        first_message(false, true, true).await
    }

    async fn first_message(linked_target: bool, linked_sender: bool, legacy: bool) -> Result<()> {
        let port = std::net::TcpListener::bind("127.0.0.1:0")?
            .local_addr()?
            .port();
        let server = format!("http://127.0.0.1:{port}");
        let data = tempfile::tempdir()?;
        let a_data = tempfile::tempdir()?;
        let linked_data = tempfile::tempdir()?;
        let b_data = tempfile::tempdir()?;
        let phone_data = tempfile::tempdir()?;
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

        let (root, _rx) = Node::open(b_data.path(), "sender", &opts).await?;
        root.create_space()?;
        if !legacy {
            root.set_profile("Отправитель", "", 1)?;
        }
        let b = if linked_sender {
            let (phone, _rx) = Node::open(phone_data.path(), "sender", &opts).await?;
            phone.join(&root.device_invite().await?).await?;
            phone.set_profile("Отправитель", "", 1)?;
            root.close().await;
            phone
        } else {
            root
        };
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
        if legacy {
            assert!(b.sibling_kps()?.is_empty());
            let (pc, _rx) = Node::open(b_data.path(), "sender", &opts).await?;
            assert!(pc.contacts()?.is_empty());
            pc.set_profile("Отправитель", "", 1)?;
            let gid = b.st.lock().unwrap().gid(&Some(peer))?;
            tokio::time::timeout(Duration::from_secs(8), async {
                loop {
                    if b.st
                        .lock()
                        .unwrap()
                        .mls
                        .members(&gid)
                        .contains(&pc.device_id())
                    {
                        break;
                    }
                    b.sync_now().await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await?;
            pc.close().await;
        }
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
        {
            let st = a.st.lock().unwrap();
            let chat = Some(st.account_of(&sender)?);
            let gid = st.gid(&chat)?;
            assert_eq!(st.contacts()?, [gid]);
            let received: Vec<Event> = st
                .store
                .events(crate::chat_key(&chat))?
                .iter()
                .map(|e| postcard::from_bytes(e))
                .collect::<Result<_, _>>()?;
            assert!(received.iter().any(|e| e.id == sent.id));
            assert!(received.iter().any(|e| matches!(e.body, crate::EventBody::Receipt { up_to, kind: crate::ReceiptKind::Delivered } if up_to == sent.id)));
        }
        a.close().await;
        if linked_sender {
            let (pc, _rx) = Node::open(b_data.path(), "sender", &opts).await?;
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    pc.sync_now().await;
                    if pc.directory_contact_name(&peer).as_deref() == Some("Человек")
                        && pc
                            .history(&Some(peer))
                            .unwrap()
                            .iter()
                            .any(|e| e.id == sent.id)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            })
            .await?;
            assert_eq!(pc.contacts()?, [peer]);
            pc.close().await;
        }
        Ok(())
    }
}
