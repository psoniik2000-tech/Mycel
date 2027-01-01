//! Thin node API: space create/invite/join, 1:1 chats, send_text, incoming event stream, history, sync.

use anyhow::{Context, Result, bail, ensure};
use data_encoding::BASE32_NOPAD;
use iroh_blobs::Hash;
use iroh_blobs::api::remote::GetProgressItem;
use iroh_blobs::provider::events::EventSender;
use iroh_blobs::store::GcConfig;
use iroh_blobs::store::fs::{FsStore, options::Options};
use mycel_crypto::mls::{Incoming, Mls};
use mycel_crypto::{SecretKey, envelope_id, sign_addr, sign_event, verify_addr, verify_event};
use mycel_net::{
    BLOBS_ALPN, CALL_ALPN, CALL_STATUS_ALPN, ConnInbox, DIR_ALPN, EndpointAddr, EndpointId,
    EndpointTicket, JoinInbox, Net,
};
use mycel_proto::{
    BlobRef, DeviceId, Envelope, Event, EventBody, EventId, Forwarded, JoinReq, JoinResp,
    MediaKind, ReceiptKind, SignedAddr, SyncMsg, sticker_tag,
};
use mycel_store::Store;
use n0_future::StreamExt;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

pub mod backup;
mod call;
pub mod cluster;
pub mod dir;
#[cfg(not(target_os = "android"))]
mod fcm;
pub mod preview;
mod privacy;
mod serverbox;
pub use call::{AUDIO, CallPeerState, Frame, KEY_REQUEST, LinkStats, VIDEO_DELTA, VIDEO_KEY};
pub use mycel_crypto::safety_code;
pub use mycel_net::RelayUrl;
pub use mycel_proto;
pub use privacy::{Presence, Privacy, Who};
pub use serverbox::{AllowList, ROLES, allow, allowlist, backup, deny, restore};

const LINK: &str = "mycel://join/";
const CONTACT_LINK: &str = "mycel://contact/";
const DEVICE_LINK: &str = "mycel://device/";
/// Join error prefixes (the UI shows a matching text).
pub const JOIN_BAD_LINK: &str = "not a mycel invite link";
pub const JOIN_UNREACHABLE: &str = "inviter unreachable";
pub const JOIN_USED: &str = "invite already used or unknown";
const JOIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);
/// How long a used invite answers its own device again (a joiner that lost the answer), ms.
const INVITE_RETRY: u64 = 24 * 3_600_000;
/// Periodic address exchange and catch-up with every known peer.
const RESYNC: std::time::Duration = std::time::Duration::from_secs(60);
const BACKGROUND_RESYNC: std::time::Duration = std::time::Duration::from_secs(300);
/// The mailbox is pulled this often while an own message awaits its first receipt (receipts
/// come without a push), for at most `FAST_FOR` after the send.
const FAST_POLL: std::time::Duration = std::time::Duration::from_secs(5);
const FAST_FOR: std::time::Duration = std::time::Duration::from_secs(120);

/// Network options of a node.
#[derive(Debug, Default, Clone)]
pub struct Opts {
    /// iroh UDP port, 0 = any free one.
    pub port: u16,
    /// URL of the iroh-relay this node serves (anchor), advertised to the members.
    pub own_relay: Option<String>,
    /// Also use the public n0 relays and address lookup (off by default, last resort).
    pub n0: bool,
    /// More relays to use and advertise in invites (backup public ones the user added).
    pub extra_relays: Vec<String>,
    /// Download every media blob as soon as its event arrives (anchors, §8.4).
    pub keep_blobs: bool,
    /// Largest media file to send or download, bytes; 0 = 4 GiB (§8.1).
    pub max_blob: u64,
    /// HTTP mailbox (`mailbox/worker.js`) that keeps envelopes for members who are offline;
    /// several separated by spaces (the user's one first, then the main server's, §4.6):
    /// every envelope goes to each, each is pulled.
    pub mailbox: Option<String>,
}

/// A chat: `None` is the space chat, `Some(device)` the 1:1 chat with that member (§17).
pub type Chat = Option<[u8; 32]>;

/// A member profile: (name, avatar letter, color index, last-resort KeyPackage).
pub type Profile = (String, String, u8, Vec<u8>);

/// A single ordered read for the inbox, including profile events sent in DMs.
#[derive(Default)]
pub struct InboxHistory {
    pub chats: HashMap<Chat, Vec<Event>>,
    pub profiles: HashMap<[u8; 32], Profile>,
    pub skipped: usize,
}

/// Latest Account event of each author: (timestamp, account, devices) (§4.4).
type Accounts = HashMap<[u8; 32], (u64, [u8; 32], Vec<[u8; 32]>)>;
type EnvelopeIndex = ([u8; 32], [u8; 32], u8);
type MediaLocks = HashMap<[u8; 32], Arc<tokio::sync::Mutex<()>>>;

/// What a linked device gets from the account root in its join answer: the space Welcome,
/// (group, partner, is a contact group, Welcome) of every 1:1 group, the history and the root's
/// device cert for the username (§4.6; absent from older roots).
type LinkPack = (
    Vec<u8>,
    Vec<([u8; 32], [u8; 32], bool, Vec<u8>)>,
    Vec<(Vec<u8>, Event)>,
    Vec<u8>,
);
/// History plus profile snapshot sent to a linked device (the join answer is at most 16 MiB).
const LINK_HISTORY: usize = 8 << 20;
/// Latest signed profiles beyond the history window keep old chat names after a device link.
const LINK_PROFILE_HISTORY: usize = 1 << 20;

fn chat_key(c: &Chat) -> &[u8] {
    c.as_ref().map_or(&[], |p| &p[..])
}

fn chat_from(k: &[u8]) -> Chat {
    k.try_into().ok()
}

// shortcut: a node is in exactly one space = one MLS group, plus one 2-member group per 1:1 chat
// (a space member's, or a contact's: a pair group with its own space id, §4.2).
struct State {
    history_changed: bool,
    /// Set by `close`: a message still queued then must not write MLS rows over a reopened node's.
    closed: bool,
    store: Store,
    mls: Mls,
}

impl State {
    fn save_mls(&self) -> Result<()> {
        if self.closed {
            bail!("node closed");
        }
        self.mls.persist(|put, del| self.store.mls_write(put, del))
    }

    fn in_space(&self) -> Result<bool> {
        Ok(self.store.meta("group")?.is_some())
    }

    /// (group id, partner) of every 1:1 group; both sides may have created one, so a partner
    /// can have two, and the smaller id is the one we send to.
    fn dms(&self) -> Result<Vec<([u8; 32], [u8; 32])>> {
        let r = self.store.meta("dms")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    fn add_dm(&self, gid: [u8; 32], peer: [u8; 32]) -> Result<()> {
        let mut d = self.dms()?;
        d.push((gid, peer));
        self.store.set_meta("dms", &postcard::to_allocvec(&d)?)
    }

    /// Pair groups made by a contact link (§4.2): their envelopes carry their own space id and
    /// go to the partner only. The partner is in `dms`.
    fn contacts(&self) -> Result<Vec<[u8; 32]>> {
        let r = self.store.meta("contacts")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    fn add_contact(&self, gid: [u8; 32], peer: [u8; 32]) -> Result<()> {
        let mut c = self.contacts()?;
        c.push(gid);
        self.store
            .set_meta("contacts", &postcard::to_allocvec(&c)?)?;
        self.add_dm(gid, peer)
    }

    /// Who may get a group's envelopes: the partner of a contact group, the space members for
    /// the space and its 1:1 groups. A closure, so a sync looks the rest up once.
    fn audience(&self) -> Result<impl Fn(&[u8; 32], &[u8; 32]) -> bool + use<>> {
        let members: HashSet<_> = self.mls.members(&self.group()?).into_iter().collect();
        let contacts: HashSet<_> = self.contacts()?.into_iter().collect();
        // Members of each 1:1 group: the partner's devices and ours (§4.4).
        let groups: HashMap<_, _> = self
            .dms()?
            .into_iter()
            .map(|(g, _)| (g, self.mls.members(&g)))
            .collect();
        Ok(move |gid: &[u8; 32], dev: &[u8; 32]| {
            let inside = groups.get(gid).is_some_and(|m| m.contains(dev));
            inside || (!contacts.contains(gid) && members.contains(dev))
        })
    }

    /// A space member or a member of one of our 1:1 groups: may sync with us and fetch blobs.
    fn knows(&self, dev: &[u8; 32]) -> Result<bool> {
        Ok(self.mls.members(&self.group()?).contains(dev)
            || self
                .dms()?
                .iter()
                .any(|(g, _)| self.mls.members(g).contains(dev)))
    }

    fn accounts(&self) -> Result<Accounts> {
        let r = self.store.meta("accounts")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    /// The account of someone else's device: its root when the root lists it and it names the
    /// root, else the device itself (an older app = an account of one device).
    fn account_of(&self, d: &[u8; 32]) -> Result<[u8; 32]> {
        Ok(Self::account_in(&self.accounts()?, d))
    }

    fn account_in(a: &Accounts, d: &[u8; 32]) -> [u8; 32] {
        match a.get(d) {
            Some((_, acc, _)) if acc != d && a.get(acc).is_some_and(|(_, _, l)| l.contains(d)) => {
                *acc
            }
            _ => *d,
        }
    }

    fn my_account(&self, me: [u8; 32]) -> Result<[u8; 32]> {
        let a = self.store.meta("account")?;
        Ok(a.and_then(|a| a.try_into().ok()).unwrap_or(me))
    }

    /// Our account's devices as its root lists them (confirmed or not), us and the root.
    fn mine(&self, me: [u8; 32]) -> Result<HashSet<[u8; 32]>> {
        let acc = self.my_account(me)?;
        let mut s: HashSet<_> = self
            .accounts()?
            .remove(&acc)
            .map(|(_, _, l)| l)
            .unwrap_or_default()
            .into_iter()
            .collect();
        s.extend([me, acc]);
        Ok(s)
    }

    /// Re-keys 1:1 chats whose partner device turned out to be one device of an account.
    fn merge_chats(&self) -> Result<()> {
        let mut d = self.dms()?;
        let mut changed = false;
        for (_, p) in d.iter_mut() {
            let a = self.account_of(p)?;
            if a != *p {
                self.store.move_chat(p, &a)?;
                for prefix in ["dir_display", "dir_copy"] {
                    let incoming = format!("{prefix}:{}", hex(p));
                    let canonical = format!("{prefix}:{}", hex(&a));
                    if self.store.meta(&canonical)?.is_none()
                        && let Some(name) = self.store.meta(&incoming)?
                    {
                        self.store.set_meta(&canonical, &name)?;
                    }
                }
                *p = a;
                changed = true;
            }
        }
        if changed {
            self.store.set_meta("dms", &postcard::to_allocvec(&d)?)?;
        }
        Ok(())
    }

    /// Stored peers that may get group `gid`'s envelopes.
    fn peers_of(&self, gid: &[u8; 32]) -> Result<Vec<Vec<u8>>> {
        let sees = self.audience()?;
        Ok(self
            .store
            .peers()?
            .into_iter()
            .filter(|p| peer_addr(p).is_some_and(|a| sees(gid, a.id.as_bytes())))
            .collect())
    }

    /// (id, group, version) of every stored envelope.
    /// Ids of dropped envelopes `peer` may see: a `Have` lists them (not the digest) so peers
    /// that still keep them don't send them back.
    fn dropped(
        &self,
        sees: &impl Fn(&[u8; 32], &[u8; 32]) -> bool,
        peer: &[u8; 32],
    ) -> Result<Vec<[u8; 32]>> {
        Ok(self
            .store
            .dropped()?
            .into_iter()
            .filter_map(|(id, g)| Some((id.try_into().ok()?, g.try_into().ok()?)))
            .filter(|(_, g)| sees(g, peer))
            .map(|(id, _)| id)
            .collect())
    }

    fn env_groups(&self) -> Result<Vec<EnvelopeIndex>> {
        let mut out = vec![];
        for (id, data) in self.store.envelopes()? {
            let e: Envelope = postcard::from_bytes(&data)?;
            out.extend(id.try_into().ok().map(|id| (id, e.group_id, e.version)));
        }
        Ok(out)
    }

    /// The MLS group a chat sends to.
    fn gid(&self, chat: &Chat) -> Result<[u8; 32]> {
        match chat {
            None => self.group(),
            Some(p) => self
                .dms()?
                .into_iter()
                .filter(|(_, q)| q == p)
                .map(|(g, _)| g)
                .min()
                .context("no chat with this member"),
        }
    }

    /// The chat of a known group.
    fn chat_of(&self, gid: &[u8; 32]) -> Result<Option<Chat>> {
        if *gid == self.group()? {
            return Ok(Some(None));
        }
        Ok(self
            .dms()?
            .into_iter()
            .find(|(g, _)| g == gid)
            .map(|(_, p)| Some(p)))
    }

    fn group(&self) -> Result<[u8; 32]> {
        let g = self.store.meta("group")?.context("not in a space")?;
        g.try_into().ok().context("bad group id")
    }

    fn admin(&self) -> Result<[u8; 32]> {
        let a = self.store.meta("admin")?.context("not in a space")?;
        a.try_into().ok().context("bad admin id")
    }

    /// The owner (`admin`, the only one who commits, so no epoch conflicts) and the co-admins
    /// of its latest `Admins` event.
    fn admins(&self) -> Result<Vec<[u8; 32]>> {
        let owner = self.admin()?;
        let mut out = vec![owner];
        for b in self.store.events(chat_key(&None))?.iter().rev() {
            if let Ok(e) = postcard::from_bytes::<Event>(b)
                && e.author_device == owner
                && let EventBody::Admins { admins } = e.body
            {
                out.extend(admins);
                break;
            }
        }
        Ok(out)
    }

    fn is_admin(&self, dev: &[u8; 32]) -> Result<bool> {
        let a = self.admins()?;
        Ok(a.contains(dev) || a.contains(&self.account_of(dev)?))
    }

    /// A co-admin's `Invite` for this secret (one-time: the owner records its use as for its own).
    fn co_invite(&self, secret: &[u8; 16]) -> Result<bool> {
        let hash = *blake3::hash(secret).as_bytes();
        for b in self.store.events(chat_key(&None))? {
            if let Ok(e) = postcard::from_bytes::<Event>(&b)
                && matches!(e.body, EventBody::Invite { secret_hash } if secret_hash == hash)
                && self.is_admin(&e.author_device)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Relay URLs learned from invites and peer exchange.
    fn relays(&self) -> Result<Vec<String>> {
        let r = self.store.meta("relays")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    fn envelope(&self, group_id: [u8; 32], ciphertext: Vec<u8>, epoch: u64) -> Result<Envelope> {
        Ok(Envelope {
            version: 1,
            space_id: if self.contacts()?.contains(&group_id) {
                group_id[..16].try_into()?
            } else {
                self.group()?[..16].try_into()?
            },
            group_id,
            epoch,
            ciphertext,
        })
    }

    fn store_env(&self, env: &Envelope) -> Result<()> {
        self.store
            .insert_envelope(&envelope_id(env), &postcard::to_allocvec(env)?)
    }

    /// Keeps one receipt per author and kind in a chat, the one up to the newest event; the
    /// others go with their envelope, whose id stays in `dropped` so 0.2.x peers don't resend it.
    /// One to an event not here (before our join, deleted) goes once the author sent a later one.
    fn compact_receipts(&self, chat: &[u8]) -> Result<()> {
        let evs = self.store.events(chat)?;
        let evs: Vec<Event> = evs
            .iter()
            .map(|b| postcard::from_bytes(b))
            .collect::<Result<_, _>>()?;
        let lamport: HashMap<_, _> = evs.iter().map(|e| (e.id, e.lamport)).collect();
        let receipts: Vec<_> = evs
            .iter()
            .filter_map(|e| match &e.body {
                EventBody::Receipt { up_to, kind } => {
                    Some((e, (e.author_device, *kind), lamport.get(up_to).copied()))
                }
                _ => None,
            })
            .collect();
        let (mut best, mut last) = (HashMap::new(), HashMap::<_, u64>::new());
        for (e, who, to) in &receipts {
            let l = last.entry(*who).or_default();
            *l = (*l).max(e.lamport);
            if let Some(to) = to {
                let b = best.entry(*who).or_insert((*to, e.lamport, e.id));
                if (*to, e.lamport) > (b.0, b.1) {
                    *b = (*to, e.lamport, e.id);
                }
            }
        }
        for (e, who, to) in receipts {
            let drop = match to {
                Some(_) => best[&who].2 != e.id,
                None => e.lamport < last[&who],
            };
            if drop {
                if let Some((env_id, data)) = self.store.event_env(&e.id)? {
                    let env: Envelope = postcard::from_bytes(&data)?;
                    self.store.drop_envelope(&env_id, &env.group_id)?;
                }
                self.store.take_event(&e.id)?;
            }
        }
        Ok(())
    }

    fn store_event(&self, ev: &Event, chat: &Chat) -> Result<bool> {
        if let EventBody::ProfilePhoto { changed_ms, image } = &ev.body {
            ensure!(
                *changed_ms > 0 && *changed_ms <= ev.timestamp_ms.saturating_add(60_000),
                "invalid avatar clock"
            );
            let digest = image
                .as_deref()
                .map_or([255; 32], |b| *blake3::hash(b).as_bytes());
            let key = format!("profile-photo:{}", hex(&ev.author_device));
            let old = self
                .store
                .meta(&key)?
                .and_then(|b| postcard::from_bytes::<(u64, [u8; 32], Option<Vec<u8>>)>(&b).ok());
            if old.is_none_or(|p| (p.0, p.1) < (*changed_ms, digest)) {
                if let Some(b) = image {
                    mycel_media::validate_avatar_thumb(b)?;
                }
                self.store
                    .set_meta(&key, &postcard::to_allocvec(&(*changed_ms, digest, image))?)?;
            }
        }
        let new = self.store.insert_event(
            &ev.id,
            chat_key(chat),
            ev.lamport,
            ev.timestamp_ms,
            &postcard::to_allocvec(ev)?,
        )?;
        if new && let EventBody::Account { account, devices } = &ev.body {
            let mut a = self.accounts()?;
            if a.get(&ev.author_device)
                .is_none_or(|o| o.0 <= ev.timestamp_ms)
            {
                a.insert(
                    ev.author_device,
                    (ev.timestamp_ms, *account, devices.clone()),
                );
                self.store
                    .set_meta("accounts", &postcard::to_allocvec(&a)?)?;
                self.merge_chats()?;
            }
        }
        Ok(new)
    }

    /// Decrypts and stores one envelope; returns the new events (several when it is the
    /// Welcome of a 1:1 chat whose messages came first).
    fn receive(&mut self, env: &Envelope, me: [u8; 32]) -> Result<Vec<(Chat, Event)>> {
        if env.version == dir::offline::SNAPSHOT_VERSION {
            dir::offline::receive_snapshot(self, env, me)?;
            return Ok(vec![]);
        }
        ensure!(env.version == 1, "unexpected envelope version");
        // A contact group has its own space id; an unknown one may be a Welcome from our device.
        let own = self.contacts()?.contains(&env.group_id)
            || (self.chat_of(&env.group_id)?.is_none() && env.space_id == env.group_id[..16]);
        let space = if own { env.group_id } else { self.group()? };
        ensure!(env.space_id == space[..16], "foreign space");
        if self.store.has_envelope(&envelope_id(env))? {
            return Ok(vec![]);
        }
        let out = match self.chat_of(&env.group_id)? {
            Some(chat) => self.open(env, chat)?.into_iter().collect(),
            // Someone else's 1:1 chat (kept to forward it), or the Welcome to a new one with us.
            None => self.join_dm(env, me).unwrap_or_default(),
        };
        self.save_mls()?;
        self.store_env(env)?;
        for (c, _) in out.iter().filter(|(_, e)| is_receipt(&e.body)) {
            self.compact_receipts(chat_key(c))?;
        }
        Ok(out)
    }

    fn open(&mut self, env: &Envelope, chat: Chat) -> Result<Option<(Chat, Event)>> {
        // shortcut: any member of a 1:1 group may commit (it adds its own devices, §4.4); two
        // commits at once fork the group, order them if that happens.
        let admin = if chat.is_none() {
            Some(self.admin()?)
        } else {
            None
        };
        Ok(
            match self
                .mls
                .process(&env.group_id, &env.ciphertext, admin.as_ref())
            {
                Ok(Incoming::App { sender, data }) => {
                    let ev: Event = postcard::from_bytes(&data)?;
                    ensure!(verify_event(&ev), "bad signature");
                    ensure!(ev.author_device == sender, "author is not the MLS sender");
                    let new = self.store_event(&ev, &chat)?;
                    // Receipts: compaction drops it; any event: a delete for all drops it (anchors).
                    if new {
                        self.store.set_event_env(&ev.id, &envelope_id(env))?;
                    }
                    new.then_some((chat, ev))
                }
                Ok(Incoming::Commit) => None,
                // Before our join (or past retention): unreadable for us, kept so we can forward it.
                Err(_) if env.epoch < self.mls.epoch(&env.group_id) => None,
                Err(e) => return Err(e),
            },
        )
    }

    /// Joins a 1:1 group from its Welcome (fails for anyone but the invited members), then
    /// reads the messages of that group that are already here. Its members are the partner's
    /// devices and ours (§4.4); a contact's group comes only through one of our own devices.
    // shortcut: a space member could pass a group off as a 1:1 with someone else; require one
    // partner account once Account events are sure to arrive before the Welcome.
    fn join_dm(&mut self, env: &Envelope, me: [u8; 32]) -> Result<Vec<(Chat, Event)>> {
        let contact = env.space_id == env.group_id[..16];
        let gid = self.mls.join(&env.ciphertext)?;
        ensure!(gid == env.group_id, "welcome for another group");
        let m = self.mls.members(&gid);
        let mine = self.mine(me)?;
        ensure!(m.contains(&me), "not a member");
        let others: Vec<_> = m.iter().filter(|d| !mine.contains(*d)).collect();
        if contact {
            ensure!(
                m.iter().any(|d| *d != me && mine.contains(d)),
                "a contact group not from our own device"
            );
        } else {
            let space = self.mls.members(&self.group()?);
            ensure!(
                others.iter().all(|d| space.contains(*d)),
                "partner is not a space member"
            );
        }
        // A device of the partner; `merge_chats` re-keys the chat once its account is known.
        let mut peer = [0; 32];
        for d in &others {
            peer = peer.max(self.account_of(d)?);
        }
        ensure!(peer != [0; 32], "no partner");
        if contact {
            self.add_contact(env.group_id, peer)?;
            self.history_changed = true;
        } else {
            self.add_dm(env.group_id, peer)?;
        }
        // The meta now lists the group: its MLS state must be on disk too, or reopening fails.
        self.save_mls()?;
        let mut out = vec![];
        for (_, data) in self.store.envelopes()? {
            let e: Envelope = postcard::from_bytes(&data)?;
            if e.group_id == env.group_id
                && let Ok(Some(x)) = self.open(&e, Some(peer))
            {
                out.push(x);
            }
        }
        Ok(out)
    }
}

pub struct Node {
    st: Mutex<State>,
    net: Net,
    own_relay: Option<String>,
    n0: bool,
    extra_relays: Vec<String>,
    /// Encrypted media blobs (ciphertext, by BLAKE3 hash); a tag per hash keeps it from GC.
    blobs: FsStore,
    media_locks: Mutex<MediaLocks>,
    data_saver: std::sync::atomic::AtomicBool,
    dir: PathBuf,
    keep_blobs: bool,
    max_blob: u64,
    call: Mutex<Option<call::Call>>,
    call_bytes: [AtomicU64; 4],
    frames: Mutex<Option<mpsc::Sender<call::Frame>>>,
    mailbox: Vec<Mailbox>,
    /// Feeds envelopes pulled from the mailbox to the inbox loop.
    box_tx: mpsc::Sender<Vec<Envelope>>,
    /// This phone's FCM token: the mailbox wakes it when something new is posted.
    push_token: Mutex<Option<String>>,
    /// Mailboxes (urls) that have the token since it last changed.
    push_registered: Mutex<HashSet<(String, String)>>,
    /// The phone drops silent pushes to a closed app (Xiaomi, Huawei, Oppo, Vivo…): ask the
    /// mailbox for a visible "new message" push instead.
    push_notify: std::sync::atomic::AtomicBool,
    history_updates: tokio::sync::watch::Sender<()>,
    /// Per chat: (lamport, send time) of the newest own message nobody has confirmed yet.
    unacked: Mutex<HashMap<Chat, (u64, Instant)>>,
    /// Own messages a mailbox accepted: ✓ even while the partner's phone is off. Moved to the
    /// store (`stored:<id>`) by `statuses`, so a restart does not bring ⏱ back.
    stored: Arc<Stored>,
    /// Where incoming typing signals go (`typing_events`).
    typing_tx: Mutex<Option<mpsc::Sender<Typing>>>,
    /// Per chat: when we last sent a typing signal and whether it was voice.
    typing_sent: Mutex<HashMap<Chat, (Instant, bool)>>,
    /// The app is on screen (`set_active`).
    active: std::sync::atomic::AtomicBool,
    sync_wake: Arc<tokio::sync::Notify>,
    /// Peers that sent us a `Digest`: they get only that, a full `Have` once digests differ.
    digest_peers: Mutex<HashMap<DeviceId, DigestPeer>>,
    recover_wake: Arc<tokio::sync::Notify>,
}

/// Own messages a mailbox accepted, and the chat of the latest one (`stored_events`).
#[derive(Default)]
struct Stored(Mutex<HashSet<[u8; 32]>>, tokio::sync::watch::Sender<Chat>);

/// A member is typing (or recording a voice message, `voice`) in a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typing {
    pub chat: Chat,
    pub from: [u8; 32],
    pub voice: bool,
}

/// Store-and-forward when no member is online: every new envelope is also posted to an HTTP
/// mailbox (a Cloudflare Worker); members pull what is new at start and every minute
/// (every `FAST_POLL` while waiting for a receipt).
/// It sees only ciphertext; the topic is derived from the space id, which only members know.
// Media blobs come from a member online, else from a mailbox that keeps them (a main server).
struct Mailbox {
    http: reqwest::Client,
    url: String,
    /// Pulls must read and advance each mirror's own cursor in order.
    poll: tokio::sync::Mutex<()>,
    received: AtomicU64,
    sent: Arc<AtomicU64>,
}

/// Envelopes per mailbox page (the worker returns at most this many).
const BOX_PAGE: usize = 200;
const BLOB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);

/// HTTPS client with the bundled web roots (no system store on Android); `timeout` for the whole call.
fn tls_client(timeout: std::time::Duration) -> Result<reqwest::Client> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .timeout(timeout)
        .build()?)
}

impl Mailbox {
    fn new(url: &str) -> Result<Self> {
        Ok(Self {
            http: tls_client(std::time::Duration::from_secs(30))?,
            url: url.trim_end_matches('/').to_string(),
            poll: Default::default(),
            received: Default::default(),
            sent: Default::default(),
        })
    }

    fn topic(space_id: &[u8]) -> String {
        Hash::new([b"mycel-mailbox".as_slice(), space_id].concat())
            .to_hex()
            .to_string()
    }

    /// A device's tag in the push list: opaque to the mailbox, other spaces' tags differ.
    fn device_tag(space_id: &[u8], device: &[u8; 32]) -> String {
        Hash::new([b"mycel-push".as_slice(), space_id, device].concat())
            .to_hex()
            .to_string()
    }
}

impl Node {
    pub fn saved_profile_name(dir: &Path, password: &str) -> Result<Option<String>> {
        let store = Store::open_read_only(dir, password)?;
        let bytes = store.meta("device_key")?.context("missing device key")?;
        let key = SecretKey::from_bytes(&bytes.try_into().ok().context("bad device key")?);
        let me = *key.public().as_bytes();
        let owner = store
            .meta("account")?
            .and_then(|b| b.try_into().ok())
            .unwrap_or(me);
        store.latest_matching(|data| {
            let ev = postcard::from_bytes::<Event>(data).ok()?;
            match ev.body {
                EventBody::Profile { name, .. }
                    if ev.author_device == owner || ev.author_device == me =>
                {
                    Some(name)
                }
                _ => None,
            }
        })
    }

    /// Opens the encrypted store (creating the device key on first run), binds the network and
    /// syncs with known peers. Returns the node and a stream of new verified events from peers.
    pub async fn open(
        dir: &Path,
        password: &str,
        opts: &Opts,
    ) -> Result<(Arc<Self>, mpsc::Receiver<Event>)> {
        let store = Store::open(dir, password)?;
        let key = match store.meta("device_key")? {
            Some(b) => SecretKey::from_bytes(&b.try_into().ok().context("bad device key")?),
            None => {
                let k = SecretKey::generate();
                store.set_meta("device_key", &k.to_bytes())?;
                k
            }
        };
        let st = State {
            history_changed: false,
            closed: false,
            mls: Mls::new(&key, vec![], &[])?,
            store,
        };
        let mut gids: Vec<Vec<u8>> = st.store.meta("group")?.into_iter().collect();
        gids.extend(st.dms()?.iter().map(|(g, _)| g.to_vec()));
        let mls = Mls::new(
            &key,
            st.store.mls_rows(mycel_crypto::mls::legacy_rows)?,
            &gids,
        )?;
        let st = State { mls, ..st };
        // Databases from before compact receipts: drop the superseded ones once.
        if st.store.meta("receipts-compact")?.is_none() {
            for c in st.store.chats()? {
                st.compact_receipts(&c)?;
            }
            st.store.set_meta("receipts-compact", &[1])?;
        }
        secure_media(dir, &st.store);
        let mut relays = st.relays()?;
        relays.extend(opts.own_relay.clone());
        relays.extend(opts.extra_relays.iter().cloned());
        let mut urls = HashSet::new();
        let mailbox = opts
            .mailbox
            .iter()
            .flat_map(|m| m.split_whitespace())
            .filter(|url| urls.insert(url.trim_end_matches('/')))
            .map(Mailbox::new)
            .collect::<Result<Vec<_>>>()?;
        let (net, mut inbox, joins, conns) = Net::bind(key, opts.port, &relays, opts.n0).await?;
        let mut bopts = Options::new(&dir.join("blobs"));
        bopts.gc = Some(GcConfig {
            interval: std::time::Duration::from_secs(3600),
            add_protected: None,
        });
        let blobs = FsStore::load_with_opts(dir.join("blobs").join("blobs.db"), bopts).await?;
        let (box_tx, mut box_rx) = mpsc::channel::<Vec<Envelope>>(16);
        let node = Arc::new(Self {
            st: Mutex::new(st),
            net,
            own_relay: opts.own_relay.clone(),
            n0: opts.n0,
            extra_relays: opts.extra_relays.clone(),
            blobs,
            media_locks: Default::default(),
            dir: std::path::absolute(dir)?,
            keep_blobs: opts.keep_blobs,
            max_blob: if opts.max_blob == 0 {
                4 << 30
            } else {
                opts.max_blob
            },
            call: Mutex::new(None),
            call_bytes: Default::default(),
            data_saver: Default::default(),
            frames: Mutex::new(None),
            mailbox,
            box_tx,
            push_token: Mutex::new(None),
            push_registered: Default::default(),
            push_notify: std::sync::atomic::AtomicBool::new(false),
            history_updates: tokio::sync::watch::channel(()).0,
            unacked: Default::default(),
            stored: Default::default(),
            typing_tx: Default::default(),
            typing_sent: Default::default(),
            active: Default::default(),
            sync_wake: Default::default(),
            digest_peers: Default::default(),
            recover_wake: Default::default(),
        });
        let (tx, rx) = mpsc::channel(256);
        let n = node.clone();
        tokio::spawn(async move {
            loop {
                // Biased: `close` drains what came in before its barrier on the mailbox queue.
                let (from, msg) = tokio::select! {
                    biased;
                    Some((from, msg)) = inbox.recv() => (Some(from), msg),
                    Some(envs) = box_rx.recv() => (None, SyncMsg::Envs(envs)),
                    else => break,
                };
                // Typing, digests and presence cannot change MLS membership or create receipts.
                let before = matches!(msg, SyncMsg::Envs(_)).then(|| n.group_size());
                let res = match (from, msg) {
                    (Some(id), msg) => n.handle(id, msg),
                    (None, SyncMsg::Envs(envs)) => n.take_envs(envs),
                    _ => unreachable!(),
                };
                let history_changed = std::mem::take(&mut n.st.lock().unwrap().history_changed);
                // Someone joined: they cannot read our older profile, so send it again.
                if before.is_some_and(|size| n.group_size() > size)
                    && let Err(e) = n.refresh_profile(true)
                {
                    eprintln!("mycel: profile resend failed: {e}");
                }
                match res {
                    Ok(evs) if evs.is_empty() && !history_changed => continue,
                    Ok(mut evs) => {
                        if evs.iter().any(|(_, ev)| {
                            matches!(
                                ev.body,
                                EventBody::Profile { .. } | EventBody::Account { .. }
                            )
                        }) && let Err(e) = n.repair_offline_contacts()
                        {
                            eprintln!("mycel: contact device repair failed: {e}");
                        }
                        n.note_receipts(&evs);
                        if history_changed || !evs.is_empty() {
                            match n.apply_deletes() {
                                Ok(gone) => evs.retain(|(_, e)| !gone.contains(&e.id)),
                                Err(e) => eprintln!("mycel: delete failed: {e}"),
                            }
                        }
                        n.send_receipt(&evs);
                        let evs: Vec<Event> = evs.into_iter().map(|(_, e)| e).collect();
                        if n.keep_blobs {
                            n.clone().fetch_all(evs.clone());
                        }
                        for ev in evs {
                            if n.screen_call(&ev) {
                                continue;
                            }
                            n.forward_event(ev, &tx).await;
                        }
                    }
                    Err(e) => eprintln!("mycel: dropped message from {from:?}: {e}"),
                }
                if history_changed {
                    n.history_updates.send_replace(());
                }
            }
        });
        // A peer's link dropped (relay hiccup, phone switched network): dial it again and catch up
        // in a moment instead of after the next periodic sync.
        let (mut lost, weak) = (node.net.on_lost(), Arc::downgrade(&node));
        tokio::spawn(async move {
            while let Some(peer) = lost.recv().await {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let Some(n) = weak.upgrade() else { break };
                if n.net.is_closed() {
                    break;
                }
                let mut peers = HashSet::from([peer]);
                while let Ok(peer) = lost.try_recv() {
                    peers.insert(peer);
                }
                for peer in peers {
                    if n.net.link(peer).0.is_none()
                        && let Err(e) = n.sync_with(Some(peer), false)
                    {
                        eprintln!("mycel: reconnect failed: {e}");
                    }
                }
            }
        });
        tokio::spawn(node.clone().serve_joins(joins));
        tokio::spawn(node.clone().serve_conns(conns));
        if node.keep_blobs {
            node.clone().fetch_missing();
        }
        node.sync()?;
        if let Err(e) = node.refresh_profile(false) {
            eprintln!("mycel: profile refresh failed: {e}");
        }
        // Again once a relay is up (so peers learn our relay address), then every minute:
        // a sync that failed at start (peer offline, relay not up yet) must not wait for a restart.
        let weak = Arc::downgrade(&node);
        let wake = node.sync_wake.clone();
        let wait_relay = opts.n0 || !relays.is_empty();
        tokio::spawn(async move {
            if let Some(n) = weak.upgrade() {
                if wait_relay {
                    n.net.online().await;
                    let _ = n.sync();
                }
                n.poll_box().await;
            }
            let mut synced = Instant::now();
            let mut home = weak.upgrade().and_then(|n| n.relay_now());
            loop {
                let Some(n) = weak.upgrade() else { break };
                let delay = if !cfg!(target_os = "android") || n.fast_receipts() {
                    FAST_POLL
                } else {
                    n.resync_interval()
                        .saturating_sub(synced.elapsed())
                        .max(FAST_POLL)
                };
                drop(n);
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = wake.notified() => {}
                }
                let Some(n) = weak.upgrade() else { break };
                if n.net.is_closed() {
                    break;
                }
                // Back on a relay (or another one: network switch, wake from sleep): catch up now,
                // not on the next minute tick, so the anchor hands over what came meanwhile.
                let now = n.relay_now();
                let back = now.is_some() && now != home;
                home = now;
                let due = back || synced.elapsed() >= n.resync_interval();
                if due {
                    synced = Instant::now();
                    if let Err(e) = n.sync_peers(!back) {
                        eprintln!("mycel: resync failed: {e}");
                    }
                    if let Err(e) = n.expire() {
                        eprintln!("mycel: expire failed: {e}");
                    }
                }
                if due || n.fast_receipts() {
                    n.poll_box().await;
                }
            }
        });
        let weak = Arc::downgrade(&node);
        let wake = node.recover_wake.clone();
        tokio::spawn(async move {
            loop {
                let Some(n) = weak.upgrade() else { break };
                if n.net.is_closed() {
                    break;
                }
                let _ = n.sync_recovered_account().await;
                drop(n);
                tokio::select! {
                    _ = wake.notified() => {}
                    _ = tokio::time::sleep(RESYNC) => {}
                }
            }
        });
        Ok((node, rx))
    }

    /// Ticket with this node's id and current addresses (waits briefly for a relay if we know any).
    pub async fn ticket(&self) -> String {
        self.wait_relay().await;
        EndpointTicket::new(self.net.addr()).to_string()
    }

    /// Without a relay in our address, a peer in another network cannot reach us.
    async fn wait_relay(&self) {
        if self.n0 || !self.relays().is_empty() {
            self.net.online().await;
        }
    }

    /// Whether a relay is connected (waits up to 5 s): without one, peers in other networks cannot reach us.
    pub async fn relay_connected(&self) -> bool {
        self.net.online().await;
        self.net.addr().relay_urls().next().is_some()
    }

    /// Relay URLs this node uses (own, learned and added; not the n0 ones).
    pub fn relays(&self) -> Vec<String> {
        let mut r = self.st.lock().unwrap().relays().unwrap_or_default();
        r.extend(self.own_relay.clone());
        r.extend(self.extra_relays.iter().cloned());
        r
    }

    /// The home relay if it is connected right now (no waiting).
    fn relay_now(&self) -> Option<String> {
        self.net.relay_up().then(|| self.home_relay()).flatten()
    }

    /// The relay peers in other networks reach us through right now, if any.
    pub fn home_relay(&self) -> Option<String> {
        self.net.addr().relay_urls().next().map(|u| u.to_string())
    }

    /// Settings → Связь: what the connection goes through right now.
    pub fn net_info(&self) -> NetInfo {
        let (direct, relayed) = self.net.link_counts();
        let (received_bytes, sent_bytes) = self.net.traffic();
        NetInfo {
            home: self.relay_now(),
            ours: self.relays(),
            fallback: self.net.on_fallback(),
            n0: self.n0,
            direct,
            relayed,
            received_bytes,
            sent_bytes,
            call_bytes: self.call_traffic(),
            mailbox_received_bytes: self
                .mailbox
                .iter()
                .map(|b| b.received.load(Ordering::Relaxed))
                .sum(),
            mailbox_sent_bytes: self
                .mailbox
                .iter()
                .map(|b| b.sent.load(Ordering::Relaxed))
                .sum(),
            public: self
                .net
                .public_addrs()
                .iter()
                .map(|a| a.to_string())
                .collect(),
            error: self.net.last_error(),
        }
    }

    /// Voice rx/tx and video rx/tx payloads. A UI sample must not reset loss statistics.
    pub fn call_traffic(&self) -> [u64; 4] {
        std::array::from_fn(|i| self.call_bytes[i].load(Ordering::Relaxed))
    }

    /// The client keeps this preference per profile. Apply it only to optional
    /// media replication. Messages and receipts still reach every mailbox.
    pub fn set_data_saver(&self, enabled: bool) {
        self.data_saver.store(enabled, Ordering::Relaxed);
    }

    pub fn data_saver(&self) -> bool {
        self.data_saver.load(Ordering::Relaxed)
    }

    /// Bytes of sync messages this node has sent (tests watch sync traffic with it).
    pub fn bytes_sent(&self) -> u64 {
        self.net.bytes_sent()
    }

    pub fn device_id(&self) -> [u8; 32] {
        *self.net.id().as_bytes()
    }

    /// Creates a new space with this device as the only admin.
    pub fn create_space(&self) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        ensure!(!st.in_space()?, "already in a space");
        let mut gid = [0u8; 32];
        getrandom::fill(&mut gid)?;
        st.mls.create_group(&gid)?;
        st.store.set_meta("group", &gid)?;
        st.store.set_meta("admin", &self.device_id())?;
        st.save_mls()
    }

    /// One-time invite link: base32(space id, one-time secret, admin ticket, relay URLs).
    /// The ticket's id is the admin key.
    /// A co-admin's link names the owner, who admits the joiner once its `Invite` event is there.
    pub async fn invite(&self) -> Result<String> {
        let mut ticket = self.ticket().await;
        let relays = self.relays();
        let mut secret = [0u8; 16];
        getrandom::fill(&mut secret)?;
        let me = self.device_id();
        let (gid, owner) = {
            let st = self.st.lock().unwrap();
            let owner = st.admin()? == me;
            if owner {
                st.store
                    .set_meta(&format!("invite:{}", hex(&secret)), &[])?;
            } else {
                ensure!(st.is_admin(&me)?, "only an admin can invite");
                let addr = peer_addr(&st.store.peer(&st.admin()?)?).context("owner unknown")?;
                ticket = EndpointTicket::new(addr).to_string();
            }
            (st.group()?, owner)
        };
        if !owner {
            let secret_hash = *blake3::hash(&secret).as_bytes();
            self.send_event(&None, EventBody::Invite { secret_hash })?;
        }
        let bytes = postcard::to_allocvec(&(gid, secret, ticket, relays))?;
        Ok(format!("{LINK}{}", BASE32_NOPAD.encode(&bytes)))
    }

    /// The owner and its co-admins (§5).
    pub fn admins(&self) -> Result<Vec<[u8; 32]>> {
        self.st.lock().unwrap().admins()
    }

    /// Owner only: makes the account `who` a co-admin or takes that back.
    pub fn set_admin(&self, who: [u8; 32], on: bool) -> Result<()> {
        let who = self.account_of(&who);
        let mut admins = {
            let st = self.st.lock().unwrap();
            ensure!(
                st.admin()? == self.device_id(),
                "only the owner names admins"
            );
            st.admins()?.split_off(1)
        };
        admins.retain(|a| *a != who);
        if on {
            admins.push(who);
        }
        self.send_event(&None, EventBody::Admins { admins })?;
        Ok(())
    }

    /// One-time contact link (§4.2): base32(one-time secret, our ticket, relay URLs). Anyone may
    /// make one; whoever accepts it gets a pair group with us and nobody else.
    pub async fn contact_invite(&self) -> Result<String> {
        let ticket = self.ticket().await;
        let relays = self.relays();
        let mut secret = [0u8; 16];
        getrandom::fill(&mut secret)?;
        let st = self.st.lock().unwrap();
        st.store
            .set_meta(&format!("contact:{}", hex(&secret)), &[])?;
        let bytes = postcard::to_allocvec(&(secret, ticket, relays))?;
        Ok(format!("{CONTACT_LINK}{}", BASE32_NOPAD.encode(&bytes)))
    }

    /// Partners added by contact links.
    pub fn contacts(&self) -> Result<Vec<[u8; 32]>> {
        let st = self.st.lock().unwrap();
        let dms: HashMap<_, _> = st.dms()?.into_iter().collect();
        let mut c: Vec<_> = st
            .contacts()?
            .iter()
            .filter_map(|g| dms.get(g).copied())
            .collect();
        c.sort();
        c.dedup();
        Ok(c)
    }

    /// Our account id: the first device's id (§4.4).
    pub fn account(&self) -> [u8; 32] {
        let me = self.device_id();
        self.st.lock().unwrap().my_account(me).unwrap_or(me)
    }

    /// The account a device belongs to (itself for an account of one device).
    pub fn account_of(&self, d: &[u8; 32]) -> [u8; 32] {
        let me = self.device_id();
        let st = self.st.lock().unwrap();
        if st.mine(me).is_ok_and(|m| m.contains(d)) {
            return st.my_account(me).unwrap_or(me);
        }
        st.account_of(d).unwrap_or(*d)
    }

    /// Devices of our account, the first (root) one first.
    pub fn devices(&self) -> Vec<[u8; 32]> {
        let me = self.device_id();
        let st = self.st.lock().unwrap();
        let acc = st.my_account(me).unwrap_or(me);
        let mut v = vec![acc];
        let listed = st.accounts().unwrap_or_default().remove(&acc);
        v.extend(
            listed
                .map_or(vec![], |l| l.2)
                .into_iter()
                .filter(|d| *d != acc),
        );
        if !v.contains(&me) {
            v.push(me);
        }
        v
    }

    /// Our devices' last-resort KeyPackages from their profiles, except ours (to add them to a
    /// new 1:1 group).
    fn sibling_kps(&self) -> Result<Vec<([u8; 32], Vec<u8>)>> {
        let me = self.device_id();
        let mut prof = self.profiles()?;
        Ok(self
            .devices()
            .into_iter()
            .filter(|d| *d != me)
            .filter_map(|d| Some((d, prof.remove(&d)?.3)))
            .collect())
    }

    /// Our Account event (§4.4): the root lists the devices, a linked device names the root;
    /// `None` for an account of one device (older apps cannot read it).
    fn account_body(&self) -> Option<EventBody> {
        let (me, account, devices) = (self.device_id(), self.account(), self.devices());
        if account != me {
            Some(EventBody::Account {
                account,
                devices: vec![],
            })
        } else {
            (devices.len() > 1).then_some(EventBody::Account { account, devices })
        }
    }

    /// Sends an event where profiles go: the space chat and every contact.
    fn send_everywhere(&self, body: EventBody) -> Result<Event> {
        for p in self.contacts()? {
            self.send_event(&Some(p), body.clone())?;
        }
        self.send_event(&None, body)
    }

    /// One-time link that adds a new device to our account (§4.4): base32(secret, our ticket,
    /// relay URLs). Only the account's first device makes one, and only as its space's admin.
    // shortcut: no linking in a space someone else runs; the admin would have to add the device.
    pub async fn device_invite(&self) -> Result<String> {
        let ticket = self.ticket().await;
        let relays = self.relays();
        let mut secret = [0u8; 16];
        getrandom::fill(&mut secret)?;
        let me = self.device_id();
        let st = self.st.lock().unwrap();
        ensure!(
            st.my_account(me)? == me,
            "only the first device of the account can link others"
        );
        ensure!(
            st.admin()? == me,
            "only the admin of the space can link a device"
        );
        st.store.set_meta(&format!("link:{}", hex(&secret)), &[])?;
        let bytes = postcard::to_allocvec(&(secret, ticket, relays))?;
        Ok(format!("{DEVICE_LINK}{}", BASE32_NOPAD.encode(&bytes)))
    }

    /// URLs of the mailboxes / main servers we use.
    pub(crate) fn mailbox_urls(&self) -> Vec<String> {
        self.mailbox.iter().map(|m| m.url.clone()).collect()
    }

    /// Removes a linked device from our account and from every group (root only).
    pub fn unlink_device(&self, dev: [u8; 32]) -> Result<()> {
        let me = self.device_id();
        ensure!(dev != me, "this is this device");
        let devices: Vec<_> = self.devices().into_iter().filter(|d| *d != dev).collect();
        let sends = {
            let mut st = self.st.lock().unwrap();
            ensure!(
                st.my_account(me)? == me,
                "only the first device of the account can unlink others"
            );
            st.store.set_meta(&format!("revoked:{}", hex(&dev)), &[])?;
            st.store
                .take_meta(&format!("account-welcome:{}", hex(&dev)))?;
            let mut out = vec![];
            let groups: Vec<_> = st.dms()?.into_iter().map(|(g, _)| g).collect();
            for gid in [st.group()?].into_iter().chain(groups) {
                let epoch = st.mls.epoch(&gid);
                if let Some(c) = st.mls.remove_member(&gid, &dev)? {
                    let env = st.envelope(gid, c, epoch)?;
                    st.store_env(&env)?;
                    out.push((env, st.peers_of(&gid)?));
                }
            }
            st.save_mls()?;
            out
        };
        for (env, peers) in sends {
            self.post_box(&env, false, None);
            self.broadcast(peers, SyncMsg::Envs(vec![env]));
        }
        self.send_everywhere(EventBody::Account {
            account: me,
            devices,
        })?;
        Ok(())
    }

    /// Root side of a device link: adds the new device to the space and every 1:1 group, tells
    /// everyone it is ours, and answers with the Welcomes and the history (§4.4).
    fn accept_link(&self, from: EndpointId, req: &JoinReq, certified: bool) -> Result<Vec<u8>> {
        let dev = *from.as_bytes();
        let (space_w, groups, commits) = {
            let mut st = self.st.lock().unwrap();
            if certified {
                ensure!(
                    st.store.meta(&format!("revoked:{}", hex(&dev)))?.is_none(),
                    "revoked device"
                );
            }
            let space = st.group()?;
            let contacts = st.contacts()?;
            let mut welcomes = vec![];
            let mut commits = vec![];
            for (gid, partner) in [(space, [0; 32])].into_iter().chain(st.dms()?) {
                let epoch = st.mls.epoch(&gid);
                let (ids, commit, welcome) = st
                    .mls
                    .add_members(&gid, std::slice::from_ref(&req.key_package))?;
                ensure!(ids == [dev], "KeyPackage is not the sender's");
                let env = st.envelope(gid, commit, epoch)?;
                st.store_env(&env)?;
                commits.push((env, st.peers_of(&gid)?));
                welcomes.push((gid, partner, contacts.contains(&gid), welcome));
            }
            st.save_mls()?;
            st.store
                .upsert_peer(&dev, &postcard::to_allocvec(&req.addr)?)?;
            if let Some(r) = &req.addr.relay {
                self.learn_relays(&st, std::slice::from_ref(r))?;
            }
            let space_w = welcomes.remove(0).3;
            (space_w, welcomes, commits)
        };
        for (env, peers) in commits {
            self.post_box(&env, false, None);
            self.broadcast(peers, SyncMsg::Envs(vec![env]));
        }
        let mut devices = self.devices();
        if !devices.contains(&dev) {
            devices.push(dev);
        }
        self.send_everywhere(EventBody::Account {
            account: self.device_id(),
            devices,
        })?;
        // Newest history first up to the size limit, then back in order.
        let events = self.all_events()?;
        let mut history = vec![];
        let mut size = 0;
        for (c, e) in events.iter().rev() {
            // Older devices decode the entire link pack as a single postcard value.
            if matches!(e.body, EventBody::ProfilePhoto { .. }) {
                continue;
            }
            size += postcard::to_allocvec(e)?.len();
            if size > LINK_HISTORY {
                break;
            }
            history.push((chat_key(c).to_vec(), e.clone()));
        }
        history.reverse();
        let included: HashSet<_> = history.iter().map(|(_, e)| e.id).collect();
        let mut profiles: HashMap<[u8; 32], (Chat, Event)> = HashMap::new();
        for (chat, ev) in events {
            if matches!(&ev.body, EventBody::Profile { .. })
                && profiles
                    .get(&ev.author_device)
                    .is_none_or(|(_, old)| old.timestamp_ms <= ev.timestamp_ms)
            {
                profiles.insert(ev.author_device, (chat, ev));
            }
        }
        let mut profiles: Vec<_> = profiles.into_values().collect();
        profiles.sort_by_key(|(_, ev)| ev.author_device);
        let mut profile_size = 0;
        for (chat, ev) in profiles {
            if included.contains(&ev.id) {
                continue;
            }
            let len = postcard::to_allocvec(&(chat_key(&chat), &ev))?.len();
            if len > LINK_PROFILE_HISTORY.saturating_sub(profile_size) {
                continue;
            }
            profile_size += len;
            history.push((chat_key(&chat).to_vec(), ev));
        }
        let peers = {
            let st = self.st.lock().unwrap();
            let mut l: Vec<SignedAddr> = st
                .store
                .peers()?
                .iter()
                .filter_map(|b| postcard::from_bytes(b).ok())
                .collect();
            l.push(self.my_addr()?);
            l
        };
        let cert = mycel_crypto::sign_bytes(self.net.secret_key(), &dir::device_cert_msg(&dev));
        let pack: LinkPack = (space_w, groups, history, cert);
        Ok(postcard::to_allocvec(&JoinResp {
            welcome: postcard::to_allocvec(&pack)?,
            peers,
        })?)
    }

    /// New-device side of a link: joins the root's space and 1:1 groups, takes its history,
    /// copies its profile and names it as our account.
    async fn link_to(&self, link: &str) -> Result<()> {
        let parsed = || -> Result<_> {
            let b32 = link.strip_prefix(DEVICE_LINK).context("no prefix")?;
            let (secret, ticket, relays): ([u8; 16], String, Vec<String>) =
                postcard::from_bytes(&BASE32_NOPAD.decode(b32.as_bytes())?)?;
            let to: EndpointAddr = ticket.parse::<EndpointTicket>()?.into();
            Ok((secret, ticket, relays, to))
        };
        let (secret, ticket, relays, to) = parsed().context(JOIN_BAD_LINK)?;
        let root = *to.id.as_bytes();
        ensure!(root != self.device_id(), "this is your own link");
        {
            let st = self.st.lock().unwrap();
            ensure!(!st.in_space()?, "this device is already set up");
            self.learn_relays(&st, &relays)?;
        }
        // Last resort: one KeyPackage joins every group.
        let resp = self.ask_join(to, secret, true).await?;
        self.finish_device_link(root, &ticket, resp)
    }

    fn finish_device_link(&self, root: [u8; 32], ticket: &str, resp: JoinResp) -> Result<()> {
        let (space_w, groups, history, cert): LinkPack = postcard::from_bytes(&resp.welcome)
            .or_else(|_| {
                postcard::from_bytes(&resp.welcome).map(|(w, g, h): (_, _, _)| (w, g, h, vec![]))
            })?;
        {
            let mut st = self.st.lock().unwrap();
            let gid = st.mls.join(&space_w)?;
            if !cert.is_empty() {
                st.store.set_meta("devcert", &cert)?;
            }
            for (g, partner, contact, w) in groups {
                ensure!(st.mls.join(&w)? == g, "welcome for another group");
                if contact {
                    st.add_contact(g, partner)?;
                } else {
                    st.add_dm(g, partner)?;
                }
            }
            st.save_mls()?;
            if st.group().is_ok_and(|previous| gid != previous) {
                st.store.set_meta("account-joined", &[])?;
            }
            st.store.set_meta("group", &gid)?;
            st.store.set_meta("admin", &root)?;
            st.store.set_meta("account", &root)?;
            for (c, e) in history {
                if verify_event(&e) {
                    st.store_event(&e, &chat_from(&c))?;
                }
            }
            st.store.upsert_peer(&root, ticket.as_bytes())?;
            self.add_peers(&st, &resp.peers)?;
            st.store.take_meta("recover-link")?;
            st.store.take_meta("recover-link-kp")?;
        }
        self.push_registered.lock().unwrap().clear();
        match self.profiles()?.remove(&root) {
            Some((name, avatar, color, _)) => {
                self.set_profile(&name, &avatar, color).map(|_| ())?
            }
            None => {
                if let Some(b) = self.account_body() {
                    self.send_everywhere(b)?;
                }
            }
        }
        self.sync()
    }

    /// Password/phrase recovery can sign an enrollment for the new device. It remains queued
    /// while the original device is offline; joining later preserves the placeholder's history.
    async fn sync_recovered_account(self: &Arc<Self>) -> Result<()> {
        let (relay, proof, root) = {
            let st = self.st.lock().unwrap();
            let Some(bytes) = st.store.meta("recover-link")? else {
                return Ok(());
            };
            let (relay, proof): (String, Vec<u8>) = postcard::from_bytes(&bytes)?;
            (relay, proof, st.my_account(self.device_id())?)
        };
        let to = EndpointAddr::new(EndpointId::from_bytes(&root)?).with_relay_url(relay.parse()?);
        let ticket = EndpointTicket::new(to.clone()).to_string();
        let req = {
            let st = self.st.lock().unwrap();
            let key_package = if let Some(bytes) = st.store.meta("recover-link-kp")? {
                bytes
            } else {
                let bytes = st.mls.key_package(true)?;
                st.save_mls()?;
                st.store.set_meta("recover-link-kp", &bytes)?;
                bytes
            };
            JoinReq {
                secret: [0; 16],
                key_package,
                addr: self.my_addr()?,
            }
        };
        let mut bytes = postcard::to_allocvec(&req)?;
        bytes.extend(proof);
        let response =
            tokio::time::timeout(std::time::Duration::from_secs(8), self.net.join(to, &bytes))
                .await??;
        ensure!(!response.is_empty(), "account device enrollment refused");
        self.finish_device_link(root, &ticket, postcard::from_bytes(&response)?)?;
        self.poll_box().await;
        Ok(())
    }

    /// Proves an invite secret to `to` with a KeyPackage and our address; returns its answer.
    async fn ask_join(
        &self,
        to: EndpointAddr,
        secret: [u8; 16],
        last_resort: bool,
    ) -> Result<JoinResp> {
        self.wait_relay().await;
        // Saved at once: a retry after a dropped answer (or restart) gets the inviter's cached
        // Welcome for this very KeyPackage, which needs its private part.
        let key_package = {
            let st = self.st.lock().unwrap();
            let kp = st.mls.key_package(last_resort)?;
            st.save_mls()?;
            kp
        };
        let req = JoinReq {
            secret,
            key_package,
            addr: self.my_addr()?,
        };
        let resp = tokio::time::timeout(
            JOIN_TIMEOUT,
            self.net.join(to, &postcard::to_allocvec(&req)?),
        )
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r)
        .context(JOIN_UNREACHABLE)?;
        // The inviter answers an empty message when it refuses (unknown or used secret).
        ensure!(!resp.is_empty(), JOIN_USED);
        postcard::from_bytes(&resp).context("bad join response")
    }

    /// Accepts a contact link: a pair group with its author. A node without a space gets its own
    /// first (the app treats "in a space" as "set up").
    async fn add_contact(&self, link: &str) -> Result<()> {
        let parsed = || -> Result<_> {
            let b32 = link.strip_prefix(CONTACT_LINK).context("no prefix")?;
            let (secret, ticket, relays): ([u8; 16], String, Vec<String>) =
                postcard::from_bytes(&BASE32_NOPAD.decode(b32.as_bytes())?)?;
            let to: EndpointAddr = ticket.parse::<EndpointTicket>()?.into();
            Ok((secret, ticket, relays, to))
        };
        let (secret, ticket, relays, to) = parsed().context(JOIN_BAD_LINK)?;
        let (me, peer) = (self.device_id(), *to.id.as_bytes());
        ensure!(peer != me, "this is your own link");
        if !self.st.lock().unwrap().in_space()? {
            self.create_space()?;
        }
        self.learn_relays(&self.st.lock().unwrap(), &relays)?;
        let resp = self.ask_join(to, secret, false).await?;
        let sib = self.sibling_kps()?;
        let sends = {
            let mut st = self.st.lock().unwrap();
            let gid: [u8; 32] = st
                .mls
                .join(&resp.welcome)?
                .try_into()
                .ok()
                .context("bad group id")?;
            let m = st.mls.members(&gid);
            // The author's own devices may be in it too (§4.4).
            ensure!(
                m.contains(&me) && m.contains(&peer),
                "not a pair group with the link's author"
            );
            let account = st.account_of(&peer)?;
            st.add_contact(gid, account)?;
            st.store.upsert_peer(&peer, ticket.as_bytes())?;
            self.add_peers(&st, &resp.peers)?;
            // Our other devices join too; the Welcome also goes to our space's mailbox topic,
            // which they pull.
            let mut sends = vec![];
            if !sib.is_empty() {
                let epoch = st.mls.epoch(&gid);
                let kps: Vec<_> = sib.iter().map(|s| s.1.clone()).collect();
                let (_, commit, welcome) = st.mls.add_members(&gid, &kps)?;
                let c = st.envelope(gid, commit, epoch)?;
                // Epoch 0: members already in skip it, the new ones read it first.
                let w = st.envelope(gid, welcome, 0)?;
                st.store_env(&c)?;
                st.store_env(&w)?;
                sends = vec![(c, st.peers_of(&gid)?), (w, st.peers_of(&gid)?)];
            }
            st.save_mls()?;
            (sends, st.group()?)
        };
        let (sends, space) = sends;
        for (env, peers) in sends {
            self.post_box(&env, false, None);
            self.post_box_at(&env, &space[..16], false, None);
            self.broadcast(peers, SyncMsg::Envs(vec![env]));
        }
        self.push_registered.lock().unwrap().clear();
        self.refresh_profile(true)?;
        self.sync()
    }

    /// Joins a space by invite link: proves the secret, sends a KeyPackage, applies the Welcome;
    /// a contact link adds a contact instead.
    /// Errors start with [`JOIN_BAD_LINK`], [`JOIN_UNREACHABLE`] or [`JOIN_USED`] when they are those.
    pub async fn join(&self, link: &str) -> Result<()> {
        // Messengers and notes wrap long links: drop every whitespace, not only the ends.
        let link: String = link.split_whitespace().collect();
        if link.starts_with(CONTACT_LINK) {
            return self.add_contact(&link).await;
        }
        if link.starts_with(DEVICE_LINK) {
            return self.link_to(&link).await;
        }
        let parsed = || -> Result<_> {
            let b32 = link.strip_prefix(LINK).context("no mycel://join/ prefix")?;
            let (gid, secret, ticket, relays): ([u8; 32], [u8; 16], String, Vec<String>) =
                postcard::from_bytes(&BASE32_NOPAD.decode(b32.as_bytes())?)?;
            let admin: EndpointAddr = ticket.parse::<EndpointTicket>()?.into();
            Ok((gid, secret, ticket, relays, admin))
        };
        let (gid, secret, ticket, relays, admin) = parsed().context(JOIN_BAD_LINK)?;
        {
            let st = self.st.lock().unwrap();
            ensure!(!st.in_space()?, "already in a space");
            self.learn_relays(&st, &relays)?;
        }
        let admin_id = admin.id;
        let resp = self.ask_join(admin, secret, false).await?;
        let mut st = self.st.lock().unwrap();
        ensure!(
            st.mls.join(&resp.welcome)? == gid,
            "welcome for another group"
        );
        st.store.set_meta("group", &gid)?;
        st.store.set_meta("admin", admin_id.as_bytes())?;
        st.save_mls()?;
        st.store
            .upsert_peer(admin_id.as_bytes(), ticket.as_bytes())?;
        self.add_peers(&st, &resp.peers)?;
        drop(st);
        // Fetch what was sent since our join (members re-send their profiles for us).
        self.sync()
    }

    /// Device ids of the space members.
    pub fn members(&self) -> Vec<[u8; 32]> {
        let st = self.st.lock().unwrap();
        st.group().map_or(vec![], |g| st.mls.members(&g))
    }

    /// Members of the space and of every 1:1 group, counted with repeats (grows when someone
    /// joins one of them).
    fn group_size(&self) -> usize {
        let st = self.st.lock().unwrap();
        let groups = st
            .group()
            .into_iter()
            .chain(st.dms().unwrap_or_default().into_iter().map(|(g, _)| g));
        groups.map(|g| st.mls.members(&g).len()).sum()
    }

    /// Devices in a chat's MLS group.
    pub fn chat_members(&self, chat: &Chat) -> Result<Vec<[u8; 32]>> {
        let st = self.st.lock().unwrap();
        Ok(st.mls.members(&st.gid(chat)?))
    }

    pub fn admin(&self) -> Result<[u8; 32]> {
        self.st.lock().unwrap().admin()
    }

    /// Events of a chat ordered by (lamport, ts, id).
    /// Expired disappearing messages are left out (`expire` erases them).
    pub fn history(&self, chat: &Chat) -> Result<Vec<Event>> {
        let rows = self.st.lock().unwrap().store.events(chat_key(chat))?;
        let now = now_ms()?;
        let mut out = vec![];
        for b in rows {
            let e: Event = postcard::from_bytes(&b)?;
            if e.expires_ms().is_none_or(|t| t > now) {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// A future event tag must not hide the rest of the conversation. This read
    /// path never rewrites storage. Backup, pruning and timer logic remain strict.
    pub fn visible_history(&self, chat: &Chat) -> Result<Vec<Event>> {
        let rows = self.st.lock().unwrap().store.events(chat_key(chat))?;
        let now = now_ms()?;
        Ok(rows
            .iter()
            .filter_map(|b| postcard::from_bytes::<Event>(b).ok())
            .filter(|e| e.expires_ms().is_none_or(|t| t > now))
            .collect())
    }

    fn readable_events(&self) -> Result<(Vec<(Chat, Event)>, usize)> {
        let rows = self.st.lock().unwrap().store.all_events()?;
        let events: Vec<_> = rows
            .iter()
            .filter_map(|(c, b)| Some((chat_from(c), postcard::from_bytes(b).ok()?)))
            .collect();
        let skipped = rows.len() - events.len();
        Ok((events, skipped))
    }

    /// The chat's disappearing-message timer in seconds (0 = off): its latest setting.
    // shortcut: the setting is an event, so `prune` past retention turns the timer off; keep it in chat state if that bites.
    pub fn timer(&self, chat: &Chat) -> Result<u32> {
        Ok(self
            .history(chat)?
            .iter()
            .rev()
            .find_map(|e| match e.body {
                EventBody::ChatMeta {
                    disappearing: Some(d),
                    ..
                } => Some(d.as_secs() as u32),
                _ => None,
            })
            .unwrap_or(0))
    }

    /// Change the shared title from an administrator device.
    pub fn set_group_name(&self, name: &str) -> Result<Event> {
        let name = name.trim();
        ensure!(
            self.admins()?.contains(&self.account()),
            "only an administrator can rename the group"
        );
        ensure!(
            !name.is_empty() && name.chars().count() <= 96,
            "invalid group name"
        );
        self.send_event(
            &None,
            EventBody::ChatMeta {
                name: Some(name.into()),
                avatar: None,
                disappearing: None,
            },
        )
    }

    /// Sets the chat's timer for everyone in it (0 = off); later messages carry it.
    pub fn set_timer(&self, chat: &Chat, secs: u32) -> Result<Event> {
        self.send_event(
            chat,
            EventBody::ChatMeta {
                name: None,
                avatar: None,
                disappearing: Some(std::time::Duration::from_secs(secs.into())),
            },
        )
    }

    /// Erases expired disappearing messages from this device; returns how many.
    pub fn expire(&self) -> Result<usize> {
        let now = now_ms()?;
        let ids: Vec<_> = self
            .all_events()?
            .iter()
            .filter(|(_, e)| e.expires_ms().is_some_and(|t| t <= now))
            .map(|(_, e)| e.id)
            .collect();
        self.wipe(&ids)?;
        Ok(ids.len())
    }

    /// Sends a message with the chat's timer, marked as forwarded from `fwd`.
    fn send_msg(&self, chat: &Chat, body: EventBody, fwd: Option<Forwarded>) -> Result<Event> {
        let ttl_secs = self.timer(chat)?;
        let body = if ttl_secs == 0 && fwd.is_none() {
            body
        } else {
            EventBody::Extra {
                body: Box::new(body),
                ttl_secs,
                forwarded: fwd,
            }
        };
        self.send_event(chat, body)
    }

    /// Events of every chat, with their chat, ordered by (lamport, ts, id).
    pub fn all_events(&self) -> Result<Vec<(Chat, Event)>> {
        let rows = self.st.lock().unwrap().store.all_events()?;
        rows.iter()
            .map(|(c, b)| Ok((chat_from(c), postcard::from_bytes(b)?)))
            .collect()
    }

    /// Partners of our 1:1 chats; also chats only in the history (restored from a backup,
    /// read-only until the pair group is made again).
    pub fn dms(&self) -> Result<Vec<[u8; 32]>> {
        let st = self.st.lock().unwrap();
        let mut p: Vec<_> = st.dms()?.into_iter().map(|(_, p)| p).collect();
        p.extend(st.store.chats()?.iter().filter_map(|c| chat_from(c)));
        p.sort();
        p.dedup();
        Ok(p)
    }

    /// Newest Profile event of each author, from every chat (contacts send theirs in the pair chat).
    fn profile_events(
        &self,
        mut inbox: Option<&mut InboxHistory>,
    ) -> Result<(HashMap<[u8; 32], Event>, usize)> {
        let mut out: HashMap<[u8; 32], Event> = HashMap::new();
        let (events, skipped) = self.readable_events()?;
        let now = now_ms()?;
        for (chat, e) in events {
            if matches!(e.body, EventBody::Profile { .. })
                && out
                    .get(&e.author_device)
                    .is_none_or(|o| o.timestamp_ms <= e.timestamp_ms)
            {
                out.insert(e.author_device, e);
            } else if let Some(view) = &mut inbox
                && !matches!(e.body, EventBody::Profile { .. })
                && e.expires_ms().is_none_or(|t| t > now)
            {
                view.chats.entry(chat).or_default().push(e);
            }
        }
        Ok((out, skipped))
    }

    /// Latest profile of each member and contact: (name, avatar, color, key package). A device
    /// of an account shows the account's name and avatar (§4.4), with its own KeyPackage.
    pub fn profiles(&self) -> Result<HashMap<[u8; 32], Profile>> {
        Ok(self.profiles_with_skipped()?.0)
    }

    /// The count is for the UI, which must distinguish partial history from an empty inbox.
    pub fn profiles_with_skipped(&self) -> Result<(HashMap<[u8; 32], Profile>, usize)> {
        self.profiles_and_history(None)
    }

    fn my_photo(&self) -> Option<(u64, Option<Vec<u8>>)> {
        self.cached_profile_photos(&self.devices())
            .remove(&self.account())
    }

    pub fn set_profile_photo(&self, image: Option<Vec<u8>>) -> Result<()> {
        if let Some(raw) = &image {
            mycel_media::validate_avatar_thumb(raw)?;
        }
        let last = self.my_photo();
        if last.as_ref().map(|(_, b)| b.as_ref()) == Some(image.as_ref()) {
            return Ok(());
        }
        let now = now_ms()?;
        let changed_ms = last.map_or(now, |(ts, _)| now.max(ts.saturating_add(1)));
        self.send_everywhere(EventBody::ProfilePhoto { image, changed_ms })?;
        Ok(())
    }

    /// Read compact photos kept separately by 0.5.7, including removal tombstones.
    pub fn cached_profile_photos(
        &self,
        devices: &[DeviceId],
    ) -> HashMap<DeviceId, (u64, Option<Vec<u8>>)> {
        type Photo = (u64, [u8; 32], Option<Vec<u8>>);
        let st = self.st.lock().unwrap();
        let accounts = st.accounts().unwrap_or_default();
        let mut latest = HashMap::<DeviceId, Photo>::new();
        for device in devices {
            let Ok(Some(bytes)) = st.store.meta(&format!("profile-photo:{}", hex(device))) else {
                continue;
            };
            let Ok(photo) = postcard::from_bytes::<Photo>(&bytes) else {
                continue;
            };
            let account = State::account_in(&accounts, device);
            if photo.2.as_ref().is_none_or(|b| b.len() <= 256 * 1024)
                && latest
                    .get(&account)
                    .is_none_or(|old| (old.0, old.1) < (photo.0, photo.1))
            {
                latest.insert(account, photo);
            }
        }
        latest
            .into_iter()
            .map(|(id, (ts, _, image))| (id, (ts, image)))
            .collect()
    }

    pub fn inbox_history(&self) -> Result<InboxHistory> {
        let mut inbox = InboxHistory::default();
        let (profiles, skipped) = self.profiles_and_history(Some(&mut inbox))?;
        inbox.profiles = profiles;
        inbox.skipped = skipped;
        Ok(inbox)
    }

    fn profiles_and_history(
        &self,
        inbox: Option<&mut InboxHistory>,
    ) -> Result<(HashMap<[u8; 32], Profile>, usize)> {
        let (events, skipped) = self.profile_events(inbox)?;
        let raw: HashMap<_, _> = events
            .into_iter()
            .filter_map(|(a, e)| match e.body {
                EventBody::Profile {
                    name,
                    avatar,
                    color,
                    key_package,
                } => Some((a, (name, avatar, color, key_package))),
                _ => None,
            })
            .collect();
        Ok((
            raw.iter()
                .map(|(d, p)| {
                    let (n, a, c, _) = raw.get(&self.account_of(d)).unwrap_or(p);
                    (*d, (n.clone(), a.clone(), *c, p.3.clone()))
                })
                .collect(),
            skipped,
        ))
    }

    /// Sends our name and avatar to the space chat and every contact, with a fresh last-resort
    /// KeyPackage; then our Account event, if we have more than one device.
    pub fn set_profile(&self, name: &str, avatar: &str, color: u8) -> Result<Event> {
        let name = name.trim();
        ensure!(!name.is_empty(), "empty name");
        let key_package = self.st.lock().unwrap().mls.key_package(true)?;
        let body = EventBody::Profile {
            name: name.chars().take(64).collect(),
            avatar: avatar.trim().chars().take(2).collect(),
            color,
            key_package,
        };
        let ev = self.send_everywhere(body)?;
        if let Some(b) = self.account_body() {
            self.send_everywhere(b)?;
        }
        Ok(ev)
    }

    /// Re-sends our profile when its KeyPackage is a month old (they expire after ~3 months),
    /// or always with `force` (a newcomer cannot read what was sent before its join).
    fn refresh_profile(&self, force: bool) -> Result<()> {
        let me = self.device_id();
        let last = self.profile_events(None)?.0.remove(&me);
        if let Some(Event {
            timestamp_ms,
            body:
                EventBody::Profile {
                    name,
                    avatar,
                    color,
                    ..
                },
            ..
        }) = last
            && (force || now_ms()?.saturating_sub(timestamp_ms) > 30 * 86_400_000)
        {
            self.set_profile(&name, &avatar, color)?;
        }
        if force && let Some((changed_ms, image)) = self.my_photo() {
            self.send_everywhere(EventBody::ProfilePhoto { changed_ms, image })?;
        }
        Ok(())
    }

    /// Opens a 1:1 chat with a member (no-op if there is one): a new 2-member MLS group from
    /// the KeyPackage in their profile; the Welcome goes out as an envelope of that group.
    /// `peer` is an account: all its devices and our other ones go in (§4.4).
    pub fn open_dm(&self, peer: [u8; 32]) -> Result<()> {
        let me = self.device_id();
        if self.st.lock().unwrap().gid(&Some(peer)).is_ok() {
            return Ok(());
        }
        ensure!(
            self.account_of(&peer) != self.account(),
            "a chat with yourself"
        );
        ensure!(self.members().contains(&peer), "not a member");
        let mut prof = self.profiles()?;
        let kp = prof
            .remove(&peer)
            .context("this member has no profile yet (an older app version)")?
            .3;
        let mut add = vec![(peer, kp)];
        for d in self.members() {
            if d != peer && d != me && self.account_of(&d) == peer {
                add.extend(prof.remove(&d).map(|p| (d, p.3)));
            }
        }
        add.extend(self.sibling_kps()?);
        let (env, peers) = {
            let mut st = self.st.lock().unwrap();
            if st.gid(&Some(peer)).is_ok() {
                return Ok(());
            }
            let mut gid = [0u8; 32];
            getrandom::fill(&mut gid)?;
            st.mls.create_group(&gid)?;
            let kps: Vec<_> = add.iter().map(|a| a.1.clone()).collect();
            let (ids, _commit, welcome) = st.mls.add_members(&gid, &kps)?;
            ensure!(
                ids.iter().eq(add.iter().map(|a| &a.0)),
                "KeyPackage is not the member's"
            );
            st.add_dm(gid, peer)?;
            st.save_mls()?;
            let env = st.envelope(gid, welcome, 0)?;
            st.store_env(&env)?;
            (env, st.peers_of(&gid)?)
        };
        self.post_box(&env, false, None);
        self.broadcast(peers, SyncMsg::Envs(vec![env]));
        Ok(())
    }

    /// Signs, encrypts (MLS), stores and sends a text event to every known peer.
    pub fn send_text(&self, chat: &Chat, text: &str, reply_to: Option<EventId>) -> Result<Event> {
        self.send_mention(chat, text, reply_to, vec![])
    }

    /// `send_text` naming the members `mentions` (accounts or devices): they are notified even
    /// with the chat muted.
    pub fn send_mention(
        &self,
        chat: &Chat,
        text: &str,
        reply_to: Option<EventId>,
        mentions: Vec<[u8; 32]>,
    ) -> Result<Event> {
        self.send_msg(
            chat,
            EventBody::Text {
                text: text.into(),
                reply_to,
                mentions,
            },
            None,
        )
    }

    /// Sends sticker `id` (a picture shipped with the app); `emoji` stands in where it is missing.
    pub fn send_sticker(
        &self,
        chat: &Chat,
        id: &str,
        emoji: &str,
        reply_to: Option<EventId>,
    ) -> Result<Event> {
        let body = EventBody::Text {
            text: emoji.into(),
            reply_to,
            mentions: vec![sticker_tag(id).context("bad sticker id")?],
        };
        ensure!(body.sticker().is_some(), "bad sticker emoji");
        self.send_msg(chat, body, None)
    }

    /// Someone else's message that mentions our account.
    pub fn mentions_me(&self, ev: &Event) -> bool {
        let me = self.account();
        self.account_of(&ev.author_device) != me
            && matches!(ev.body.msg(), EventBody::Text { mentions, .. }
                if mentions.iter().any(|m| self.account_of(m) == me))
    }

    /// An event of any chat, with its chat.
    pub fn event(&self, id: &EventId) -> Result<(Chat, Event)> {
        let (c, b) = self
            .st
            .lock()
            .unwrap()
            .store
            .event(id)?
            .context("no such message")?;
        Ok((chat_from(&c), postcard::from_bytes(&b)?))
    }

    /// Whether this device has wiped the event and recorded its removal.
    pub fn event_removed(&self, id: &EventId) -> Result<bool> {
        Ok(self
            .st
            .lock()
            .unwrap()
            .store
            .meta(&format!("removed-event:{}", hex(id)))?
            .is_some())
    }

    /// Replaces the text of an own message (or the caption of own media).
    pub fn edit(&self, target: EventId, text: &str) -> Result<Event> {
        let (chat, t) = self.event(&target)?;
        ensure!(
            t.author_device == self.device_id()
                && matches!(
                    t.body.msg(),
                    EventBody::Text { .. } | EventBody::Media { .. }
                )
                && t.body.sticker().is_none(),
            "only own messages can be edited"
        );
        self.send_event(
            &chat,
            EventBody::Edit {
                target,
                new_text: text.into(),
            },
        )
    }

    /// Deletes a message here; `for_all` also sends a Delete (own messages, or any one by the admin).
    pub fn delete(&self, target: EventId, for_all: bool) -> Result<()> {
        if for_all {
            let (chat, t) = self.event(&target)?;
            let me = self.device_id();
            ensure!(
                t.author_device == me || self.st.lock().unwrap().is_admin(&me)?,
                "only the author or an admin can delete for everyone"
            );
            self.send_event(&chat, EventBody::Delete { target })?;
        }
        self.wipe(&[target])
    }

    /// Erases a whole chat from this device; its group stays, so a new message shows it again.
    pub fn delete_chat(&self, chat: &Chat) -> Result<()> {
        let rows = self.st.lock().unwrap().store.events(chat_key(chat))?;
        let ids = rows
            .iter()
            .map(|b| Ok(postcard::from_bytes::<Event>(b)?.id))
            .collect::<Result<Vec<_>>>()?;
        self.wipe(&ids)
    }

    pub fn pin(&self, target: EventId, pinned: bool) -> Result<Event> {
        let chat = self.event(&target)?.0;
        self.send_event(&chat, EventBody::Pin { target, pinned })
    }

    /// Attaches a fetched link preview to own message `target`.
    pub fn link_preview(&self, target: EventId, p: LinkPreview) -> Result<Event> {
        let chat = self.event(&target)?.0;
        self.send_event(
            &chat,
            EventBody::Link {
                target,
                url: p.url,
                title: p.title,
                desc: p.desc,
                image: p.image,
            },
        )
    }

    /// Toggles own reaction `emoji` on a message: the same one again takes it back.
    pub fn react(&self, target: EventId, emoji: &str) -> Result<Event> {
        let chat = self.event(&target)?.0;
        let me = self.device_id();
        let remove = reactions(&self.history(&chat)?)
            .get(&target)
            .is_some_and(|r| r.iter().any(|(e, who)| e == emoji && who.contains(&me)));
        let emoji = emoji.into();
        self.send_event(
            &chat,
            EventBody::Reaction {
                target,
                emoji,
                remove,
            },
        )
    }

    /// Starts a poll in `chat`.
    pub fn send_poll(
        &self,
        chat: &Chat,
        question: &str,
        options: Vec<String>,
        multi: bool,
        anonymous: bool,
    ) -> Result<Event> {
        ensure!(
            (2..=10).contains(&options.len()),
            "a poll has 2 to 10 options"
        );
        let question = question.into();
        self.send_event(
            chat,
            EventBody::Poll {
                question,
                options,
                multi,
                anonymous,
            },
        )
    }

    /// Own choices in `poll` (option indexes), replacing the earlier ones; empty takes them back.
    pub fn vote(&self, poll: EventId, choices: Vec<u8>) -> Result<Event> {
        let chat = self.event(&poll)?.0;
        self.send_event(&chat, EventBody::Vote { poll, choices })
    }

    /// Stops the voting in own `poll`.
    pub fn close_poll(&self, poll: EventId) -> Result<Event> {
        let (chat, p) = self.event(&poll)?;
        ensure!(
            p.author_device == self.device_id(),
            "only the author closes a poll"
        );
        self.send_event(&chat, EventBody::PollClose { poll })
    }

    /// Sends copies of text or media messages as new own messages to chat `to`. Albums among them
    /// get new ids, so a copy never joins the original. Each names its original author.
    pub fn forward(&self, targets: &[EventId], to: &Chat) -> Result<()> {
        self.copy_msgs(targets, self, to)
    }

    /// `forward` into chat `to` of another open space: media blobs are copied there first (they
    /// must be downloaded here).
    pub async fn forward_into(&self, targets: &[EventId], dst: &Node, to: &Chat) -> Result<()> {
        for target in targets {
            let ev = self.event(target)?.1;
            let Some((_, b)) = media(&ev) else { continue };
            ensure!(self.has_blob(b).await, "media is not downloaded yet");
            let tmp = dst.temp()?;
            let hash = Hash::from_bytes(b.hash);
            let enc = self.media_enc(b);
            if enc.is_file() {
                tokio::fs::copy(enc, &tmp).await?;
            } else {
                self.blobs.export(hash, &tmp).finish().await?;
            }
            let added = dst.blobs.add_path(&tmp).temp_tag().await;
            let _ = std::fs::remove_file(&tmp);
            let added = added?;
            ensure!(added.hash() == hash, "damaged media file");
            dst.blobs.tags().set(hex(&b.hash), hash).await?;
        }
        self.copy_msgs(targets, dst, to)
    }

    fn copy_msgs(&self, targets: &[EventId], dst: &Node, to: &Chat) -> Result<()> {
        let mut albums = HashMap::new();
        let names = self.profiles()?;
        for target in targets {
            let ev = self.event(target)?.1;
            let fwd = ev.body.forwarded().cloned().unwrap_or_else(|| Forwarded {
                name: names
                    .get(&ev.author_device)
                    .map(|p| p.0.clone())
                    .unwrap_or_default(),
                device: ev.author_device,
            });
            let sticker = ev.body.sticker().is_some();
            let body = match ev.body.msg().clone() {
                // A sticker keeps its tag in `mentions`; real mentions are not forwarded.
                EventBody::Text { text, mentions, .. } => EventBody::Text {
                    text,
                    reply_to: None,
                    mentions: if sticker { mentions } else { vec![] },
                },
                EventBody::Media {
                    kind,
                    mut blob,
                    caption,
                    ..
                } => {
                    if let Some(old) = blob.album().map(str::to_owned) {
                        let id = match albums.entry(old) {
                            Entry::Occupied(e) => e.into_mut(),
                            Entry::Vacant(e) => e.insert(new_album()?),
                        };
                        blob.set_album(id);
                    }
                    EventBody::Media {
                        kind,
                        blob,
                        caption,
                        reply_to: None,
                    }
                }
                // A poll is not forwarded (votes stay with the original); others in the batch are.
                EventBody::Poll { .. } => continue,
                _ => bail!("not a message"),
            };
            dst.send_msg(to, body, Some(fwd))?;
        }
        Ok(())
    }

    /// Erases events with their decrypted media and blobs from this device.
    fn wipe(&self, ids: &[EventId]) -> Result<()> {
        let mut gone = vec![];
        {
            let st = self.st.lock().unwrap();
            for id in ids {
                // Its envelope goes too, so nobody (an anchor, a mailbox) passes it on; the id stays
                // in `dropped`, so peers don't send it back.
                if let Some((env_id, data)) = st.store.event_env(id)? {
                    let env: Envelope = postcard::from_bytes(&data)?;
                    st.store.drop_envelope(&env_id, &env.group_id)?;
                }
                if let Some(b) = st.store.take_event(id)? {
                    st.store
                        .set_meta(&format!("removed-event:{}", hex(id)), &[])?;
                    // The voice transcript goes with its message. Deleted, not emptied: an empty
                    // one means «no speech» and must not be recognised again.
                    st.store.take_meta(&format!("stt:{}", hex(id)))?;
                    gone.push(postcard::from_bytes::<Event>(&b)?);
                }
            }
        }
        if !gone.iter().any(|e| media(e).is_some()) {
            return Ok(());
        }
        // Playback marks, like the transcript, belong to this particular copy of a note.
        let remaining = self.all_events()?;
        let voices: HashSet<_> = gone
            .iter()
            .filter(|e| matches!(media(e), Some((MediaKind::Voice, _))))
            .map(|e| e.id)
            .collect();
        if !voices.is_empty() {
            let marks: Vec<_> = remaining
                .iter()
                .filter_map(|(_, e)| match e.body {
                    EventBody::VoicePlayed { target } if voices.contains(&target) => Some(e.id),
                    _ => None,
                })
                .collect();
            if !marks.is_empty() {
                self.wipe(&marks)?;
            }
        }
        // A forwarded copy shares the blob: keep it while another message still shows it.
        let kept: HashSet<_> = remaining
            .iter()
            .filter_map(|(_, e)| media(e).map(|(_, b)| b.hash))
            .collect();
        for ev in &gone {
            if let Some((_, b)) = media(ev)
                && !kept.contains(&b.hash)
            {
                let _ = std::fs::remove_file(self.media_file(b));
                let _ = std::fs::remove_file(self.media_enc(b));
                let (blobs, tag) = (self.blobs.clone(), hex(&b.hash));
                tokio::spawn(async move { blobs.tags().delete(tag).await });
            }
        }
        Ok(())
    }

    /// Wipes the targets of valid Delete events still here (a Delete may arrive before its
    /// target) and expired disappearing messages; returns their ids.
    fn apply_deletes(&self) -> Result<HashSet<EventId>> {
        let hist: Vec<_> = self.all_events()?.into_iter().map(|(_, e)| e).collect();
        let now = now_ms()?;
        let admins = self.admins()?;
        let admin = |d: &[u8; 32]| admins.contains(d) || admins.contains(&self.account_of(d));
        let author: HashMap<_, _> = hist.iter().map(|e| (e.id, e.author_device)).collect();
        let ids: HashSet<_> = hist
            .iter()
            .filter_map(|e| match e.body {
                EventBody::Delete { target }
                    if author
                        .get(&target)
                        .is_some_and(|a| *a == e.author_device || admin(&e.author_device)) =>
                {
                    Some(target)
                }
                _ if e.expires_ms().is_some_and(|t| t <= now) => Some(e.id),
                _ => None,
            })
            .collect();
        self.wipe(&ids.iter().copied().collect::<Vec<_>>())?;
        Ok(ids)
    }

    /// Status of own messages (§7.4): 0 ⏱ nobody confirmed yet (only messages sent from this device;
    /// one from my other device already left it, so it is at least ✓), 1 ✓ some other member device has it
    /// (Delivered receipt), 2 ✓✓ some other member device has read it (Read receipt). In a group chat ✓✓
    /// means "read by at least one", like 1:1.
    // shortcut: "has it" = a receipt up to an event with lamport >= ours; use per-author clocks if concurrent sends mislead it.
    pub fn statuses(&self, chat: &Chat) -> Result<Vec<(EventId, u8)>> {
        Ok(self.statuses_in(chat, &self.visible_history(chat)?))
    }

    pub fn statuses_in(&self, chat: &Chat, hist: &[Event]) -> Vec<(EventId, u8)> {
        let (me, mine) = (self.device_id(), self.mine());
        let lamport: HashMap<_, _> = hist.iter().map(|e| (e.id, e.lamport)).collect();
        let hidden = self.hides_reads(chat);
        // Highest lamport delivered / read by anyone else.
        let (mut delivered, mut read) = (None, None);
        for e in hist {
            if let EventBody::Receipt { up_to, kind } = &e.body
                && !mine.contains(&e.author_device)
                && let Some(&l) = lamport.get(up_to)
            {
                let s = if *kind == ReceiptKind::Read && !hidden {
                    &mut read
                } else {
                    &mut delivered
                };
                *s = (*s).max(Some(l));
            }
        }
        hist.iter()
            .filter(|e| mine.contains(&e.author_device) && is_msg(&e.body))
            .map(|e| {
                let has = |s: Option<u64>| s.is_some_and(|l| l >= e.lamport);
                let s = if has(read) {
                    2
                } else if has(delivered) || e.author_device != me || self.was_stored(&e.id) {
                    1
                } else {
                    0
                };
                (e.id, s)
            })
            .collect()
    }

    /// Own voice notes played by at least one other account in this chat's history.
    /// None means the user opted out. Never infer playback from ordinary read receipts.
    pub fn played_voices(&self, chat: &Chat, hist: &[Event]) -> Option<HashSet<EventId>> {
        if self.hides_reads(chat) {
            return None;
        }
        let mine = self.mine();
        let played: HashSet<_> = hist
            .iter()
            .filter_map(|e| match e.body {
                EventBody::VoicePlayed { target } if !mine.contains(&e.author_device) => {
                    Some(target)
                }
                _ => None,
            })
            .collect();
        Some(
            hist.iter()
                .filter(|e| {
                    played.contains(&e.id)
                        && mine.contains(&e.author_device)
                        && matches!(media(e), Some((MediaKind::Voice, _)))
                })
                .map(|e| e.id)
                .collect(),
        )
    }

    /// Called by the player only after audio has actually run. A replay on this or
    /// a linked device does not send another mark or move the chat's read cursor.
    pub fn mark_voice_played(&self, target: EventId) -> Result<()> {
        let (chat, note) = self.event(&target)?;
        if !matches!(media(&note), Some((MediaKind::Voice, _)))
            || self.hides_reads(&chat)
            || self.st.lock().unwrap().gid(&chat).is_err()
        {
            return Ok(());
        }
        let mine = self.mine();
        if mine.contains(&note.author_device) {
            return Ok(());
        }
        let hist = self.history(&chat)?; // excludes expired notes
        if hist.iter().any(|e| e.id == target)
            && !hist.iter().any(|e| {
                mine.contains(&e.author_device)
                    && matches!(e.body, EventBody::VoicePlayed { target: t } if t == target)
            })
        {
            self.send_event(&chat, EventBody::VoicePlayed { target })?;
        }
        Ok(())
    }

    /// A mailbox accepted our event: just now (memory, persisted here) or before a restart (store).
    fn was_stored(&self, id: &[u8; 32]) -> bool {
        let key = format!("stored:{}", hex(id));
        let st = self.st.lock().unwrap();
        if self.stored.0.lock().unwrap().remove(id) {
            let _ = st.store.set_meta(&key, &[1]);
            return true;
        }
        st.store.meta(&key).ok().flatten().is_some()
    }

    /// Others' messages and calls in the chat newer than my latest Read receipt.
    // shortcut: "newer" by lamport, as in `statuses`: in a group, one written offline that arrives after
    // I read later ones counts as read; keep per-author marks if that misleads.
    pub fn unread(&self, chat: &Chat) -> Result<Vec<EventId>> {
        self.unread_in(chat, &self.visible_history(chat)?)
    }

    pub fn unread_in(&self, chat: &Chat, hist: &[Event]) -> Result<Vec<EventId>> {
        let mine = self.mine();
        let lamport: HashMap<_, _> = hist.iter().map(|e| (e.id, e.lamport)).collect();
        let read = hist
            .iter()
            .filter_map(|e| match &e.body {
                // A receipt whose target was deleted covers everything before itself.
                EventBody::Receipt {
                    up_to,
                    kind: ReceiptKind::Read,
                } if mine.contains(&e.author_device) => {
                    Some(lamport.get(up_to).copied().unwrap_or(e.lamport))
                }
                _ => None,
            })
            .max()
            .max(self.read_mark(chat)?);
        Ok(hist
            .iter()
            .filter(|e| !mine.contains(&e.author_device) && is_incoming(&e.body))
            .filter(|e| read.is_none_or(|l| e.lamport > l))
            .map(|e| e.id)
            .collect())
    }

    /// Sends one Read receipt up to the chat's newest message or call from someone else, unless one already
    /// covers it (§7.4). The UI calls it while the chat is open and the window visible.
    pub fn mark_read(&self, chat: &Chat) -> Result<()> {
        // Imported history may have no MLS group; reading it must not try to send a receipt.
        if self.st.lock().unwrap().gid(chat).is_err() {
            return Ok(());
        }
        let mine = self.mine();
        let hist = self.history(chat)?;
        let Some(last) = hist
            .iter()
            .filter(|e| !mine.contains(&e.author_device) && is_incoming(&e.body))
            .max_by_key(|e| e.lamport)
        else {
            return Ok(());
        };
        if self.hides_reads(chat) {
            return self.set_read_mark(chat, last.lamport);
        }
        let lamport: HashMap<_, _> = hist.iter().map(|e| (e.id, e.lamport)).collect();
        // A Read receipt from any of our devices counts (§4.4).
        let done = hist.iter().any(|e| {
            mine.contains(&e.author_device)
                && matches!(&e.body, EventBody::Receipt { up_to, kind: ReceiptKind::Read }
                    if lamport.get(up_to).is_some_and(|&l| l >= last.lamport))
        });
        if !done {
            self.send_event(
                chat,
                EventBody::Receipt {
                    up_to: last.id,
                    kind: ReceiptKind::Read,
                },
            )?;
        }
        Ok(())
    }

    /// Store-and-forward retention (§7.3): drops envelopes and events older than `days`,
    /// and untags blobs no remaining event refers to (the store GC deletes them within an hour).
    // shortcut: time-based only; also drop once every member has receipted, if anchors run out of disk.
    pub async fn prune(&self, days: u64) -> Result<usize> {
        let cutoff = now_ms()?.saturating_sub(days * 86_400_000);
        let n = self.st.lock().unwrap().store.prune(cutoff as i64)?;
        let keep: HashSet<String> = self
            .all_events()?
            .iter()
            .filter_map(|(_, e)| media(e).map(|(_, b)| hex(&b.hash)))
            .collect();
        let tags: Vec<_> = self.blobs.tags().list().await?.collect::<Vec<_>>().await;
        for t in tags {
            let name = t?.name;
            if !keep.contains(String::from_utf8_lossy(name.as_ref()).as_ref()) {
                self.blobs.tags().delete(name).await?;
            }
        }
        Ok(n)
    }

    /// Size of a file that can be sent.
    pub fn check_size(&self, src: &Path) -> Result<u64> {
        let size = std::fs::metadata(src)?.len();
        ensure!(
            size <= self.max_blob,
            "file is over {} bytes",
            self.max_blob
        );
        Ok(size)
    }

    /// Encrypts `src`, stores the ciphertext as a blob and sends a Media event (§8.1).
    /// `meta` carries mime, name, preview, duration and dims; hash, size and key are filled here.
    pub async fn send_media(
        &self,
        chat: &Chat,
        kind: MediaKind,
        src: &Path,
        meta: BlobRef,
        caption: Option<String>,
    ) -> Result<Event> {
        self.send_media_reply(chat, kind, src, meta, caption, None)
            .await
    }

    /// The quoted event is carried in the existing Media field, as with text messages.
    pub async fn send_media_reply(
        &self,
        chat: &Chat,
        kind: MediaKind,
        src: &Path,
        mut meta: BlobRef,
        caption: Option<String>,
        reply_to: Option<EventId>,
    ) -> Result<Event> {
        let size = self.check_size(src)?;
        let tmp = self.temp()?;
        let (s, t) = (src.to_owned(), tmp.clone());
        let encrypted = async {
            let key = tokio::task::spawn_blocking(move || mycel_media::encrypt(&s, &t)).await??;
            let bytes = std::fs::metadata(&tmp)?.len();
            let added = self.blobs.add_path(&tmp).temp_tag().await?;
            let hash = added.hash();
            self.blobs.tags().set(hex(hash.as_bytes()), hash).await?;
            let media = self.dir.join("media");
            std::fs::create_dir_all(&media)?;
            std::fs::rename(&tmp, media.join(hex(hash.as_bytes())))?;
            Ok::<_, anyhow::Error>((key, hash, bytes))
        }
        .await;
        let _ = std::fs::remove_file(&tmp);
        let (key, hash, bytes) = encrypted?;
        if !self.mailbox.is_empty() && bytes <= serverbox::MAX_BLOB as u64 {
            self.upload_blob(hash, bytes);
        }
        meta.hash = *hash.as_bytes();
        meta.size = size;
        meta.key = key;
        // The sender sees its own media without decrypting it back.
        let out = self.media_file(&meta);
        std::fs::create_dir_all(out.parent().context("media dir")?)?;
        std::fs::copy(src, &out)?;
        self.send_msg(
            chat,
            EventBody::Media {
                kind,
                blob: meta,
                caption,
                reply_to,
            },
            None,
        )
    }

    /// True once the whole blob is here.
    pub async fn has_blob(&self, blob: &BlobRef) -> bool {
        self.media_enc(blob).is_file()
            || self
                .blobs
                .has(Hash::from_bytes(blob.hash))
                .await
                .unwrap_or(false)
    }

    /// An album, a forwarded copy and the anchor can request the same file concurrently.
    async fn lock_media(&self, hash: [u8; 32]) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.media_locks.lock().unwrap();
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks.entry(hash).or_default().clone()
        };
        lock.lock_owned().await
    }

    /// Downloads a blob from its author, else from any other member that has it (e.g. an anchor),
    /// resuming what is already here. `progress` gets bytes present so far. Returns bytes read now.
    pub async fn fetch(
        &self,
        blob: &BlobRef,
        author: [u8; 32],
        mut progress: impl FnMut(u64),
    ) -> Result<u64> {
        ensure!(
            blob.size <= self.max_blob,
            "blob is over {} bytes",
            self.max_blob
        );
        let _guard = self.lock_media(blob.hash).await;
        // Restored from a backup: the ciphertext is here, outside the blob store.
        if self.media_enc(blob).exists() {
            return Ok(0);
        }
        let hash = Hash::from_bytes(blob.hash);
        // The tag also keeps a partial download from GC, so it resumes later.
        self.blobs.tags().set(hex(&blob.hash), hash).await?;
        if self.blobs.has(hash).await? {
            return Ok(0);
        }
        let peers: Vec<_> = self.st.lock().unwrap().store.peers()?;
        // Try the author and anchors first. Limit concurrent connections for large groups.
        let mut addrs: Vec<(bool, EndpointAddr)> = peers
            .iter()
            .filter_map(|p| {
                let a = peer_addr(p)?;
                let anchor = postcard::from_bytes::<SignedAddr>(p).is_ok_and(|s| s.relay.is_some());
                (a.id != self.net.id()).then(|| (!(anchor || *a.id.as_bytes() == author), a))
            })
            .collect();
        addrs.sort_by_key(|(later, _)| *later);
        let mut remaining = addrs.into_iter();
        let mut dials = n0_future::FuturesUnordered::new();
        let mut last = anyhow::anyhow!("no member is reachable");
        loop {
            while dials.len() < 3 {
                let Some((_, a)) = remaining.next() else {
                    break;
                };
                let net = self.net.clone();
                dials.push(async move {
                    tokio::time::timeout(
                        std::time::Duration::from_secs(8),
                        net.connect(a, BLOBS_ALPN),
                    )
                    .await
                    .context("peer did not answer")?
                });
            }
            let Some(conn) = dials.next().await else {
                break;
            };
            match conn {
                Ok(conn) => match self.fetch_from(conn, hash, &mut progress).await {
                    Ok(n) => return Ok(n),
                    Err(e) => last = e,
                },
                Err(e) => last = e,
            }
        }
        for b in &self.mailbox {
            match self.fetch_box(b, hash).await {
                Ok(n) => {
                    progress(n);
                    return Ok(n);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Streams the encrypted blob directly from the store.
    fn upload_blob(&self, hash: Hash, size: u64) {
        let single_copy = cfg!(target_os = "android") || self.data_saver();
        let boxes: Vec<_> = self
            .mailbox
            .iter()
            .map(|b| (b.http.clone(), b.url.clone(), b.sent.clone()))
            .collect();
        let key = self.net.secret_key().clone();
        let blobs = self.blobs.clone();
        tokio::spawn(async move {
            let path = format!("/blob/{}", hash.to_hex());
            for (http, base, sent) in boxes {
                let input = blobs.reader(hash);
                let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(input));
                let mut req = http
                    .post(format!("{base}{path}"))
                    .timeout(BLOB_TIMEOUT)
                    .header(reqwest::header::CONTENT_LENGTH, size)
                    .body(body);
                for (k, v) in serverbox::sign_hash(&key, "POST", &path, hash) {
                    req = req.header(k, v);
                }
                match req.send().await.and_then(|r| r.error_for_status()) {
                    Ok(_) => {
                        sent.fetch_add(size, Ordering::Relaxed);
                        if single_copy {
                            break;
                        }
                    }
                    Err(e) => eprintln!("mycel: mailbox blob upload failed: {e}"),
                }
            }
        });
    }

    /// Downloads a blob a mailbox keeps (the author was offline); the hash checks it.
    async fn fetch_box(&self, b: &Mailbox, hash: Hash) -> Result<u64> {
        use tokio::io::AsyncWriteExt;

        let mut r = self
            .box_request(b, &format!("/blob/{}", hash.to_hex()))
            .timeout(BLOB_TIMEOUT)
            .send()
            .await?
            .error_for_status()?;
        ensure!(
            r.content_length().unwrap_or(0) <= serverbox::MAX_BLOB as u64,
            "blob too big"
        );
        let tmp = self.temp()?;
        let result = async {
            let mut file = tokio::fs::File::create(&tmp).await?;
            let mut size = 0;
            let mut hasher = blake3::Hasher::new();
            while let Some(chunk) = r.chunk().await? {
                b.received.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                size += chunk.len() as u64;
                ensure!(size <= serverbox::MAX_BLOB as u64, "blob too big");
                hasher.update(&chunk);
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            drop(file);
            ensure!(
                hasher.finalize().as_bytes() == hash.as_bytes(),
                "mailbox gave a wrong blob"
            );
            let added = self.blobs.add_path(&tmp).temp_tag().await?;
            ensure!(added.hash() == hash, "mailbox gave a wrong blob");
            Ok(size)
        }
        .await;
        let _ = std::fs::remove_file(&tmp);
        result
    }

    async fn fetch_from(
        &self,
        conn: mycel_net::Connection,
        hash: Hash,
        progress: &mut impl FnMut(u64),
    ) -> Result<u64> {
        let base = self.blobs.remote().local(hash).await?.local_bytes();
        let mut s = self.blobs.remote().fetch(conn, hash).stream();
        while let Some(item) = s.next().await {
            match item {
                GetProgressItem::Progress(n) => progress(base + n),
                GetProgressItem::Done(st) => {
                    ensure!(self.blobs.has(hash).await?, "peer has only part of it");
                    return Ok(st.payload_bytes_read);
                }
                GetProgressItem::Error(e) => bail!("{e}"),
            }
        }
        bail!("download stopped")
    }

    /// The decrypted media file, decrypting on first use (the blob or `media_enc` must be here).
    /// The ciphertext stays in `dir/media`; the plaintext only in `dir/view`, wiped each start.
    // shortcut: plaintext in `dir/view` while the app runs (<img>/<video>, "open with"); decrypt on the fly via a custom protocol if that matters.
    pub async fn media_path(&self, blob: &BlobRef) -> Result<PathBuf> {
        let _guard = self.lock_media(blob.hash).await;
        let out = self.media_file(blob);
        if out.exists() {
            return Ok(out);
        }
        std::fs::create_dir_all(out.parent().context("view dir")?)?;
        let enc = self.media_enc(blob);
        if !enc.exists() {
            std::fs::create_dir_all(enc.parent().context("media dir")?)?;
            let tmp = self.temp()?;
            let hash = Hash::from_bytes(blob.hash);
            self.blobs.export(hash, &tmp).finish().await?;
            std::fs::rename(&tmp, &enc)?;
        }
        let part = out.with_extension("part");
        let (e, p, key) = (enc, part.clone(), blob.key);
        tokio::task::spawn_blocking(move || mycel_media::decrypt(&e, &p, &key)).await??;
        std::fs::rename(&part, &out)?;
        Ok(out)
    }

    /// `dir/media/<hash>`: the blob's ciphertext kept for the backup (the key is in the store).
    fn media_enc(&self, b: &BlobRef) -> PathBuf {
        self.dir.join("media").join(hex(&b.hash))
    }

    /// `dir/view/<hash>.<ext>`, the extension from the name or the mime subtype; exists once decrypted.
    pub fn media_file(&self, b: &BlobRef) -> PathBuf {
        let ext = b
            .name
            .as_deref()
            .and_then(|n| Path::new(n).extension()?.to_str())
            .or_else(|| b.mime.split(['/', ';']).nth(1))
            .unwrap_or("bin");
        let ext: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        self.dir
            .join("view")
            .join(format!("{}.{ext}", hex(&b.hash)))
    }

    fn temp(&self) -> Result<PathBuf> {
        let mut r = [0u8; 8];
        getrandom::fill(&mut r)?;
        let d = self.dir.join("tmp");
        std::fs::create_dir_all(&d)?;
        Ok(d.join(hex(&r)))
    }

    /// Downloads every blob of the history that is not here yet (anchors).
    pub fn fetch_missing(self: Arc<Self>) {
        if let Ok(h) = self.history(&None) {
            self.fetch_all(h);
        }
    }

    /// Anchors: download the blob of every Media event among `evs` that is not here yet.
    fn fetch_all(self: Arc<Self>, evs: Vec<Event>) {
        tokio::spawn(async move {
            for ev in &evs {
                if let Some((_, b)) = media(ev)
                    && let Err(e) = self.fetch(b, ev.author_device, |_| {}).await
                {
                    eprintln!("mycel: blob fetch failed: {e}");
                }
            }
        });
    }

    async fn serve_conns(self: Arc<Self>, mut conns: ConnInbox) {
        while let Some(conn) = conns.recv().await {
            // Only a main server's DirServer answers the directory.
            if conn.alpn() == DIR_ALPN {
                continue;
            }
            if conn.alpn() == CALL_STATUS_ALPN {
                let n = self.clone();
                tokio::spawn(async move { n.serve_call_status(conn).await });
                continue;
            }
            if conn.alpn() == CALL_ALPN {
                if let Err(e) = self.add_call_conn(conn, None) {
                    eprintln!("mycel: call connection refused: {e}");
                }
                continue;
            }
            let known = self.st.lock().unwrap().knows(conn.remote_id().as_bytes());
            if !known.unwrap_or(false) {
                continue;
            }
            let store = (*self.blobs).clone();
            tokio::spawn(iroh_blobs::provider::handle_connection(
                conn,
                store,
                EventSender::DEFAULT,
            ));
        }
    }

    /// Re-encrypts the local database under a new password.
    pub fn change_password(&self, password: &str) -> Result<()> {
        self.st.lock().unwrap().store.rekey(&self.dir, password)
    }

    pub async fn close(&self) {
        let _ = std::fs::remove_dir_all(self.dir.join("view"));
        self.net.close().await;
        // Messages already received still get stored: an empty batch queued behind them is the
        // barrier. After it nothing writes MLS rows, which a reopened node would get overwritten.
        if self.box_tx.send(vec![]).await.is_ok() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while self.box_tx.capacity() < self.box_tx.max_capacity() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await;
        }
        self.st.lock().unwrap().closed = true;
        // Releases the blob database lock, so the same folder can be opened again.
        let _ = self.blobs.shutdown().await;
    }

    /// Peers we currently hold a connection to (the UI's connection indicator).
    pub fn peers_online(&self) -> usize {
        self.net.connected()
    }

    /// Link to device `dev`: `Some(true)` relay, `Some(false)` direct, `None` none; and last-seen unix ms.
    pub fn link(&self, dev: &[u8; 32]) -> (Option<bool>, Option<u64>) {
        EndpointId::from_bytes(dev).map_or((None, None), |id| self.net.link(id))
    }

    /// Signs, encrypts (MLS), stores and sends an event to every known peer; 1:1 chats too,
    /// so any member (an anchor) can keep and forward the ciphertext while the partner is away.
    fn send_event(&self, chat: &Chat, body: EventBody) -> Result<Event> {
        // A deletion also wakes other phones so they can remove its notification.
        let push = is_msg(&body)
            || matches!(
                body,
                EventBody::Delete { .. }
                    | EventBody::Call {
                        action: mycel_proto::CallAction::Offer { .. }
                            | mycel_proto::CallAction::Invite { .. },
                        ..
                    }
            );
        let (ev, env, peers) = {
            let mut st = self.st.lock().unwrap();
            let gid = st.gid(chat)?;
            let head = st.store.head(chat_key(chat))?;
            let ev = Event {
                id: [0; 32],
                author_device: [0; 32],
                parents: head
                    .iter()
                    .filter_map(|(id, _)| id.clone().try_into().ok())
                    .collect(),
                lamport: head.map_or(0, |(_, l)| l) + 1,
                timestamp_ms: now_ms()?,
                body,
                signature: vec![],
            };
            let ev = sign_event(self.net.secret_key(), ev);
            let epoch = st.mls.epoch(&gid);
            let ct = st.mls.encrypt(&gid, &postcard::to_allocvec(&ev)?)?;
            st.save_mls()?;
            let env = st.envelope(gid, ct, epoch)?;
            st.store_event(&ev, chat)?;
            st.store_env(&env)?;
            st.store.set_event_env(&ev.id, &envelope_id(&env))?;
            if is_receipt(&ev.body) {
                st.compact_receipts(chat_key(chat))?;
            }
            (ev, env, st.peers_of(&gid)?)
        };
        if is_msg(&ev.body) {
            self.unacked
                .lock()
                .unwrap()
                .insert(*chat, (ev.lamport, Instant::now()));
            if cfg!(target_os = "android") && self.fast_receipts() {
                self.sync_wake.notify_one();
            }
        }
        self.post_box_ev(&env, push, *chat, Some(ev.id));
        self.broadcast(peers, SyncMsg::Envs(vec![env]));
        Ok(ev)
    }

    /// One Delivered receipt per chat in a received batch, up to its newest text from someone else (§7.4).
    fn send_receipt(&self, evs: &[(Chat, Event)]) {
        let mine = self.mine();
        let mut last: HashMap<Chat, &Event> = HashMap::new();
        for (c, e) in evs {
            if !mine.contains(&e.author_device) && is_msg(&e.body) {
                let l = last.entry(*c).or_insert(e);
                if e.lamport > l.lamport {
                    *l = e;
                }
            }
        }
        for (c, e) in last {
            let body = EventBody::Receipt {
                up_to: e.id,
                kind: ReceiptKind::Delivered,
            };
            if let Err(e) = self.send_event(&c, body) {
                eprintln!("mycel: receipt failed: {e}");
            }
        }
    }

    /// Forgets the awaited messages that a received receipt covers.
    fn note_receipts(&self, evs: &[(Chat, Event)]) {
        let mine = self.mine();
        for (c, e) in evs {
            if let EventBody::Receipt { up_to, .. } = e.body
                && !mine.contains(&e.author_device)
                && let Ok((_, seen)) = self.event(&up_to)
            {
                let mut u = self.unacked.lock().unwrap();
                if u.get(c).is_some_and(|&(l, _)| l <= seen.lamport) {
                    u.remove(c);
                }
            }
        }
    }

    /// A message sent within `FAST_FOR` still has no receipt.
    pub fn awaiting_receipt(&self) -> bool {
        self.unacked
            .lock()
            .unwrap()
            .values()
            .any(|(_, at)| at.elapsed() < FAST_FOR)
    }

    fn resync_interval(&self) -> std::time::Duration {
        if cfg!(target_os = "android") && !self.active.load(Ordering::Relaxed) {
            BACKGROUND_RESYNC
        } else {
            RESYNC
        }
    }

    fn fast_receipts(&self) -> bool {
        self.resync_interval() == RESYNC && self.awaiting_receipt()
    }

    /// Our account's devices (us at least).
    fn mine(&self) -> HashSet<[u8; 32]> {
        let me = self.device_id();
        let m = self.st.lock().unwrap().mine(me);
        m.unwrap_or_else(|_| [me].into())
    }

    fn my_addr(&self) -> Result<SignedAddr> {
        let ticket = EndpointTicket::new(self.net.addr()).to_string();
        Ok(sign_addr(
            self.net.secret_key(),
            ticket,
            self.own_relay.clone(),
            now_ms()?,
        ))
    }

    /// Remembers new relay URLs and adds them to the endpoint.
    fn learn_relays(&self, st: &State, urls: &[String]) -> Result<()> {
        let mut known = st.relays()?;
        let mut new = false;
        for u in urls {
            if known.contains(u)
                || Some(u) == self.own_relay.as_ref()
                || u.parse::<RelayUrl>().is_err()
            {
                continue;
            }
            known.push(u.clone());
            new = true;
            let (net, u) = (self.net.clone(), u.clone());
            tokio::spawn(async move { net.add_relay(&u).await });
        }
        if new {
            st.store
                .set_meta("relays", &postcard::to_allocvec(&known)?)?;
        }
        Ok(())
    }

    /// Stores verified, newer addresses of members and learns their relays (§6.2).
    fn add_peers(&self, st: &State, list: &[SignedAddr]) -> Result<()> {
        let mut relays = vec![];
        for a in list {
            let Ok(t) = a.ticket.parse::<EndpointTicket>() else {
                continue;
            };
            let id = t.endpoint_addr().id;
            if id == self.net.id() || !st.knows(id.as_bytes())? || !verify_addr(a, id.as_bytes()) {
                continue;
            }
            let old = st.store.peer(id.as_bytes()).ok();
            if old
                .and_then(|b| postcard::from_bytes::<SignedAddr>(&b).ok())
                .is_some_and(|o| o.ts_ms >= a.ts_ms)
            {
                continue;
            }
            st.store
                .upsert_peer(id.as_bytes(), &postcard::to_allocvec(a)?)?;
            relays.extend(a.relay.clone());
        }
        self.learn_relays(st, &relays)
    }

    /// Our address plus, for a space member, every signed member address we know (a contact
    /// learns no one else).
    fn peer_list(&self, st: &State, to: &[u8; 32]) -> Result<Vec<SignedAddr>> {
        let space = st.group()?;
        let mut list: Vec<SignedAddr> = vec![];
        if st.mine(self.device_id())?.contains(to) {
            // Our own device: everyone we know (§4.4).
            list.extend(
                st.store
                    .peers()?
                    .iter()
                    .filter_map(|b| postcard::from_bytes(b).ok()),
            );
        } else if st.mls.members(&space).contains(to) {
            list.extend(
                st.peers_of(&space)?
                    .iter()
                    .filter_map(|b| postcard::from_bytes(b).ok()),
            );
        }
        list.push(self.my_addr()?);
        Ok(list)
    }

    /// Exchanges addresses with every known peer and asks for what we miss (offering what they miss).
    fn sync(&self) -> Result<()> {
        self.sync_peers(false)
    }

    fn sync_peers(&self, idle: bool) -> Result<()> {
        if let Err(error) = self.repair_offline_contacts() {
            eprintln!("mycel: contact device repair failed: {error}");
        }
        self.sync_with(None, idle)
    }

    pub fn history_updates(&self) -> tokio::sync::watch::Receiver<()> {
        self.history_updates.subscribe()
    }

    /// `sync` with one peer only (`Some`) or with all of them.
    fn sync_with(&self, only: Option<EndpointId>, idle: bool) -> Result<()> {
        let st = self.st.lock().unwrap();
        if !st.in_space()? {
            return Ok(());
        }
        let peers = st.store.peers()?;
        if peers.is_empty() {
            return Ok(());
        }
        let (sees, envs) = (st.audience()?, st.env_groups()?);
        let (me, online) = (self.device_id(), self.active.load(Ordering::Relaxed));
        let mine = st.mine(me)?;
        if online {
            st.touch_active()?;
        }
        for p in peers {
            let Some(peer) = peer_addr(&p) else {
                continue;
            };
            if only.is_some_and(|o| o != peer.id)
                || (idle && (self.net.defer_idle(peer.id) || !st.knows(peer.id.as_bytes())?))
            {
                continue;
            }
            let id = *peer.id.as_bytes();
            let ids = have_ids(&envs, &sees, &id, mine.contains(&id));
            if peer.id == self.net.id() {
                continue;
            }
            let mut messages = vec![SyncMsg::Peers(self.peer_list(&st, &id)?)];
            if let Some(m) = st.presence_msg(&id, me, online)? {
                messages.push(m);
            }
            // Older apps skip the Digest, so they keep getting the full list.
            let digest = SyncMsg::Digest(digest(&ids));
            let known = {
                let mut peers = self.digest_peers.lock().unwrap();
                if let Some(state) = peers.get_mut(&id) {
                    if !idle {
                        state.mismatch = None;
                    }
                    true
                } else {
                    false
                }
            };
            if !known {
                let ids = [ids, st.dropped(&sees, &id)?].concat();
                messages.push(SyncMsg::Have { ids, reply: true });
            }
            messages.push(digest);
            if idle {
                let net = self.net.clone();
                tokio::spawn(async move {
                    net.idle_sync(peer, messages).await;
                });
            } else {
                for msg in messages {
                    self.broadcast(vec![p.clone()], msg);
                }
            }
        }
        Ok(())
    }

    /// Decrypts and stores envelopes (commits and 1:1 Welcomes, epoch 0, first); bad ones are skipped.
    /// The lock is taken per envelope: a long catch-up must not block opening a chat.
    fn take(&self, mut envs: Vec<Envelope>, me: [u8; 32]) -> Vec<(Chat, Event)> {
        envs.sort_by_key(|e| e.epoch);
        let mut out = vec![];
        for env in envs {
            let got = self.st.lock().unwrap().receive(&env, me);
            match got {
                Ok(evs) => out.extend(evs),
                Err(e) => eprintln!("mycel: bad envelope: {e}"),
            }
        }
        // An Account event later in this batch can move earlier messages to its root chat.
        if out
            .iter()
            .any(|(_, ev)| matches!(ev.body, EventBody::Account { .. }))
        {
            let st = self.st.lock().unwrap();
            for (chat, _) in &mut out {
                if let Some(peer) = chat
                    && let Ok(account) = st.account_of(peer)
                {
                    *peer = account;
                }
            }
        }
        out
    }

    /// Envelopes pulled from the mailbox (MLS authenticates them; no peer to check).
    fn take_envs(&self, envs: Vec<Envelope>) -> Result<Vec<(Chat, Event)>> {
        let me = self.device_id();
        Ok(self.take(envs, me))
    }

    /// Sets this phone's FCM token; it is registered with the mailbox on the next pull.
    pub fn set_push_token(&self, token: String) {
        *self.push_token.lock().unwrap() = Some(token);
        self.push_registered.lock().unwrap().clear();
    }

    /// See `push_notify`; takes effect with the next registration.
    pub fn set_push_notify(&self, on: bool) {
        if self.push_notify.swap(on, Ordering::Relaxed) != on {
            self.push_registered.lock().unwrap().clear();
        }
    }

    /// Syncs with peers and pulls the mailbox now (the app came to the foreground or got a push).
    pub async fn sync_now(self: &Arc<Self>) -> bool {
        // After sleep or Android background the network may differ: iroh re-checks paths first.
        self.net.network_change().await;
        let _ = self.sync();
        self.poll_box().await
    }

    /// Puts a new envelope into the mailbox in the background; peers online get it directly anyway.
    /// `push`: the mailbox wakes the other phones of the space, only the partner's for a 1:1 chat.
    /// For a 1:1 chat the push goes to every device of the partner. Callers holding the state
    /// lock pass `chat: None`.
    fn post_box(&self, env: &Envelope, push: bool, chat: Chat) {
        self.post_box_ev(env, push, chat, None)
    }

    /// `post_box`; a mailbox that takes it marks event `ev` stored (✓).
    fn post_box_ev(&self, env: &Envelope, push: bool, chat: Chat, ev: Option<[u8; 32]>) {
        for b in &self.mailbox {
            self.post_box_to(b, env, &env.space_id, push, chat, ev);
        }
    }

    /// `post_box` to the mailbox topic of `space` (our other devices pull our space's topic).
    fn post_box_at(&self, env: &Envelope, space: &[u8], push: bool, chat: Chat) {
        for b in &self.mailbox {
            self.post_box_to(b, env, space, push, chat, None);
        }
    }

    fn post_box_to(
        &self,
        b: &Mailbox,
        env: &Envelope,
        space: &[u8],
        push: bool,
        chat: Chat,
        ev: Option<[u8; 32]>,
    ) {
        let Ok(body) = postcard::to_allocvec(env) else {
            return;
        };
        let path = format!(
            "/box/{}/{}",
            Mailbox::topic(space),
            data_encoding::HEXLOWER.encode(&envelope_id(env))
        );
        let from = self.push_token.lock().unwrap().clone().unwrap_or_default();
        let to = if chat.is_some() {
            let mine = self.mine();
            let devs = self.st.lock().unwrap().mls.members(&env.group_id);
            let tags = devs.iter().filter(|d| !mine.contains(*d));
            let tags: Vec<_> = tags.map(|d| Mailbox::device_tag(space, d)).collect();
            tags.join(",")
        } else {
            String::new()
        };
        let mut h = vec![
            ("x-push", if push { "1" } else { "0" }.to_string()),
            ("x-from", from),
            ("x-to", to),
        ];
        h.extend(serverbox::sign(self.net.secret_key(), "POST", &path, &body));
        let done = ev.map(|e| (self.stored.clone(), e, chat));
        Self::post_bg(b, path, h, body, done);
    }

    /// POSTs to a mailbox in the background, retrying for about a minute.
    fn post_bg(
        b: &Mailbox,
        path: String,
        h: Vec<(&'static str, String)>,
        body: Vec<u8>,
        done: Option<(Arc<Stored>, [u8; 32], Chat)>,
    ) {
        let (http, url) = (b.http.clone(), format!("{}{path}", b.url));
        let sent = b.sent.clone();
        tokio::spawn(async move {
            for wait in [2, 10, 60, 0] {
                let mut req = http.post(&url).body(body.clone());
                for (k, v) in &h {
                    req = req.header(*k, v);
                }
                match req.send().await.and_then(|r| r.error_for_status()) {
                    Ok(_) => {
                        sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                        if let Some((s, id, chat)) = done {
                            s.0.lock().unwrap().insert(id);
                            s.1.send_replace(chat);
                        }
                        break;
                    }
                    // A mailbox without blobs (the Cloudflare worker) or a closed server: no retry.
                    Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404 | 413)) => {
                        eprintln!("mycel: mailbox post refused: {e}");
                        break;
                    }
                    Err(e) if wait == 0 => eprintln!("mycel: mailbox post failed: {e}"),
                    Err(_) => tokio::time::sleep(std::time::Duration::from_secs(wait)).await,
                }
            }
        });
    }

    fn box_request(&self, b: &Mailbox, path: &str) -> reqwest::RequestBuilder {
        let mut req = b.http.get(format!("{}{path}", b.url));
        for (k, v) in serverbox::sign(self.net.secret_key(), "GET", path, &[]) {
            req = req.header(k, v);
        }
        req
    }

    /// A signed GET to a mailbox (`path` with its query).
    async fn box_get(&self, b: &Mailbox, path: &str) -> Result<reqwest::Response> {
        Ok(self.box_request(b, path).send().await?.error_for_status()?)
    }

    /// Pulls the envelopes posted to the mailbox since the last pull into the inbox loop.
    async fn poll_box(self: &Arc<Self>) -> bool {
        let mut pulls = tokio::task::JoinSet::new();
        for i in 0..self.mailbox.len() {
            let node = Arc::clone(self);
            pulls.spawn(async move {
                let b = &node.mailbox[i];
                let _guard = b.poll.lock().await;
                // Each mailbox counts its own seq: the first keeps the old keys.
                let at = match i {
                    0 => String::new(),
                    _ => format!("@{}", &Hash::new(b.url.as_bytes()).to_hex()[..8]),
                };
                node.try_poll_one(b, &at, &node.box_tx).await
            });
        }
        let mut success = true;
        while let Some(result) = pulls.join_next().await {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    eprintln!("mycel: mailbox poll failed: {e}");
                    success = false;
                }
                Err(e) => {
                    eprintln!("mycel: mailbox poll task failed: {e}");
                    success = false;
                }
            }
        }
        success
    }

    async fn try_poll_one(
        &self,
        b: &Mailbox,
        at: &str,
        tx: &mpsc::Sender<Vec<Envelope>>,
    ) -> Result<()> {
        let offline = {
            let st = self.st.lock().unwrap();
            if !st.in_space()? {
                return Ok(());
            }
            if st.store.meta("offline_kp")?.is_some() {
                st.store
                    .meta("pubcontact")?
                    .map(|secret| dir::offline::inbox(&secret))
            } else {
                None
            }
        };
        // Accept the Welcome before listing contact topics so the first message can follow
        // during this same pull, even when the inviting device has already gone offline.
        if let Some(inbox) = &offline
            && let Err(e) = self
                .pull_box_topic(b, inbox, &format!("box_seq:offline{at}"), tx, true)
                .await
        {
            eprintln!("mycel: contact inbox poll failed: {e}");
        }
        // (space id, meta key of its last seen seq).
        let topics: Vec<(Vec<u8>, String)> = {
            let st = self.st.lock().unwrap();
            let group = st.group()?;
            let key = if st.store.meta("account-joined")?.is_some() {
                format!("box_seq:linked:{}{at}", hex(&group[..16]))
            } else {
                format!("box_seq{at}")
            };
            let mut t = vec![(group[..16].to_vec(), key)];
            for g in st.contacts()? {
                t.push((g[..16].to_vec(), format!("box_seq:{}{at}", hex(&g[..16]))));
            }
            t
        };
        let mut pulled = Ok(());
        for (space, key) in &topics {
            if let Err(error) = self.pull_box_topic(b, space, key, tx, false).await {
                pulled = Err(error);
            }
        }
        let token = self.push_token.lock().unwrap().clone();
        let Some(token) = token else {
            return pulled;
        };
        // Register each topic once. A rate limit must not abort message delivery or make
        // every retry start with topics the server already accepted.
        for space in topics
            .iter()
            .map(|(space, _)| space.as_slice())
            .chain(offline.iter().map(|inbox| inbox.as_slice()))
        {
            let topic = Mailbox::topic(space);
            let registration = (b.url.clone(), topic);
            if self.push_registered.lock().unwrap().contains(&registration) {
                continue;
            }
            let path = format!("/push/{}", registration.1);
            let mut req = b
                .http
                .post(format!("{}{path}", b.url))
                .header("x-device", Mailbox::device_tag(space, &self.device_id()))
                .header(
                    "x-notify",
                    if self.push_notify.load(Ordering::Relaxed) {
                        "1"
                    } else {
                        "0"
                    },
                );
            for (k, v) in serverbox::sign(self.net.secret_key(), "POST", &path, token.as_bytes()) {
                req = req.header(k, v);
            }
            if let Err(error) = req
                .body(token.clone())
                .send()
                .await
                .and_then(|r| r.error_for_status())
            {
                eprintln!("mycel: push registration failed: {error}");
                break;
            }
            let current = self.push_token.lock().unwrap();
            if current.as_ref() != Some(&token) {
                break;
            }
            self.push_registered.lock().unwrap().insert(registration);
        }
        pulled
    }

    async fn pull_box_topic(
        &self,
        b: &Mailbox,
        space: &[u8],
        key: &str,
        tx: &mpsc::Sender<Vec<Envelope>>,
        offline: bool,
    ) -> Result<()> {
        let topic = Mailbox::topic(space);
        let mut seq = self
            .st
            .lock()
            .unwrap()
            .store
            .meta(key)?
            .and_then(|v| v.try_into().ok())
            .map_or(0, u64::from_le_bytes);
        loop {
            let after = seq;
            let text = self
                .box_get(b, &format!("/box/{topic}?after={seq}"))
                .await?
                .text()
                .await?;
            b.received.fetch_add(text.len() as u64, Ordering::Relaxed);
            // Closed meanwhile (reopened elsewhere): leave the seq, the next open pulls these again.
            if self.st.lock().unwrap().closed {
                bail!("node closed");
            }
            // One envelope per line: "<seq> <base64 postcard>".
            let mut envs = vec![];
            let mut n = 0;
            for line in text.lines() {
                let Some((s, body)) = line.split_once(' ') else {
                    continue;
                };
                n += 1;
                let next: u64 = s.parse()?;
                if next <= after {
                    continue;
                }
                seq = seq.max(next);
                match data_encoding::BASE64.decode(body.as_bytes()) {
                    Ok(b) => envs.extend(postcard::from_bytes::<Envelope>(&b).ok()),
                    Err(e) => eprintln!("mycel: bad mailbox entry: {e}"),
                }
            }
            if seq == after {
                ensure!(n < BOX_PAGE, "mailbox page did not advance");
                break;
            }
            if offline {
                let mut st = self.st.lock().unwrap();
                let mut changed = false;
                for env in envs {
                    match dir::offline::receive(&mut st, &env, self.device_id(), None) {
                        Ok(true) => changed = true,
                        Ok(false) => {}
                        Err(e) => eprintln!("mycel: invalid contact invitation: {e}"),
                    }
                }
                drop(st);
                if changed {
                    self.push_registered.lock().unwrap().clear();
                    self.history_updates.send_replace(());
                }
            } else if !envs.is_empty() {
                tx.send(envs).await?;
            }
            let st = self.st.lock().unwrap();
            if st.closed {
                bail!("node closed");
            }
            st.store.set_meta(key, &seq.to_le_bytes())?;
            drop(st);
            if n < BOX_PAGE {
                break;
            }
        }
        Ok(())
    }

    /// Tells the chat's online peers we are typing (`voice`: recording); at most once per 3 s.
    /// Ephemeral (§7.4): over the peer connections only, not stored, not mailed, no push.
    pub fn typing(&self, chat: &Chat, voice: bool) -> Result<()> {
        {
            let mut sent = self.typing_sent.lock().unwrap();
            if sent
                .get(chat)
                .is_some_and(|(t, v)| *v == voice && t.elapsed().as_secs() < 3)
            {
                return Ok(());
            }
            sent.insert(*chat, (Instant::now(), voice));
        }
        let (group_id, peers) = {
            let st = self.st.lock().unwrap();
            let g = st.gid(chat)?;
            (g, st.peers_of(&g)?)
        };
        let msg = SyncMsg::Typing { group_id, voice };
        for addr in peers.iter().filter_map(|p| peer_addr(p)) {
            if addr.id == self.net.id() || self.net.defer_idle(addr.id) {
                continue;
            }
            let (net, msg) = (self.net.clone(), msg.clone());
            // One try, no retries: a late "typing" is worse than none.
            tokio::spawn(async move { net.send(addr, &msg).await });
        }
        Ok(())
    }

    /// Incoming typing signals go to the returned receiver (replacing an older one).
    /// Changes with the chat of each own message a mailbox accepts (its tick moves to ✓).
    pub fn stored_events(&self) -> tokio::sync::watch::Receiver<Chat> {
        self.stored.1.subscribe()
    }

    /// The voice message's text recognised on this device; local only, never sent.
    pub fn transcript(&self, id: &str) -> Result<Option<String>> {
        let v = self.st.lock().unwrap().store.meta(&format!("stt:{id}"))?;
        Ok(v.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    pub fn set_transcript(&self, id: &str, text: &str) -> Result<()> {
        let st = self.st.lock().unwrap();
        st.store.set_meta(&format!("stt:{id}"), text.as_bytes())
    }

    pub fn typing_events(&self) -> mpsc::Receiver<Typing> {
        let (tx, rx) = mpsc::channel(64);
        *self.typing_tx.lock().unwrap() = Some(tx);
        rx
    }

    /// Send to each peer in the background, retrying a few times on a flaky link.
    fn broadcast(&self, peers: Vec<Vec<u8>>, msg: SyncMsg) {
        let messages = Arc::new(match msg {
            SyncMsg::Envs(envs) => envelope_batches(envs),
            other => vec![other],
        });
        for p in peers {
            let Some(addr) = peer_addr(&p) else {
                continue;
            };
            if addr.id == self.net.id() {
                continue;
            }
            let (net, messages) = (self.net.clone(), messages.clone());
            tokio::spawn(async move {
                for msg in messages.iter() {
                    // A late online or offline snapshot would overwrite a newer report.
                    let retries: &[u64] = match msg {
                        SyncMsg::Presence { .. }
                        | SyncMsg::Peers(_)
                        | SyncMsg::Digest(_)
                        | SyncMsg::Have { .. } => &[0],
                        _ => &[1, 3, 9, 0],
                    };
                    for &wait in retries {
                        if net.is_closed() {
                            return;
                        }
                        match net.send(addr.clone(), msg).await {
                            Ok(()) => break,
                            Err(e) if wait == 0 => {
                                eprintln!("mycel: send to {} failed: {e}", addr.id.fmt_short());
                                return;
                            }
                            Err(_) => {
                                tokio::time::sleep(std::time::Duration::from_secs(wait)).await
                            }
                        }
                    }
                }
            });
        }
    }

    fn handle(&self, from: EndpointId, msg: SyncMsg) -> Result<Vec<(Chat, Event)>> {
        let mut st = self.st.lock().unwrap();
        let who = *from.as_bytes();
        let me = self.device_id();
        if let SyncMsg::Envs(envs) = &msg
            && let [env] = envs.as_slice()
            && env.version == dir::offline::WELCOME_VERSION
        {
            if dir::offline::receive(&mut st, env, me, Some(who))? {
                st.history_changed = true;
                self.push_registered.lock().unwrap().clear();
            }
            return Ok(vec![]);
        }
        ensure!(st.knows(&who)?, "sender is not a member or contact");
        if !st.store.has_peer(from.as_bytes())? {
            let t = EndpointTicket::new(EndpointAddr::new(from));
            st.store
                .upsert_peer(from.as_bytes(), t.to_string().as_bytes())?;
        }
        let mut out = vec![];
        match msg {
            SyncMsg::Envs(envs) => {
                drop(st);
                out = self.take(envs, me);
            }
            SyncMsg::Have { ids, reply } => {
                let theirs: HashSet<_> = ids.into_iter().collect();
                let sees = st.audience()?;
                let own = st.mine(me)?.contains(&who);
                let to = vec![st.store.peer(from.as_bytes())?];
                let mut missing = vec![];
                for (id, data) in st.store.envelopes()? {
                    if !theirs.contains(id.as_slice()) {
                        let e: Envelope = postcard::from_bytes(&data)?;
                        if sees(&e.group_id, &who) {
                            if e.version != dir::offline::SNAPSHOT_VERSION {
                                missing.push(e);
                            } else if own {
                                self.broadcast(to.clone(), SyncMsg::Envs(vec![e]));
                            }
                        }
                    }
                }
                if !missing.is_empty() {
                    self.broadcast(to.clone(), SyncMsg::Envs(missing));
                }
                if reply {
                    self.broadcast(to.clone(), SyncMsg::Peers(self.peer_list(&st, &who)?));
                    let online = self.active.load(Ordering::Relaxed);
                    if let Some(m) = st.presence_msg(&who, me, online)? {
                        self.broadcast(to.clone(), m);
                    }
                    let ids = have_ids(&st.env_groups()?, &sees, &who, own);
                    let ids = [ids, st.dropped(&sees, &who)?].concat();
                    self.broadcast(to, SyncMsg::Have { ids, reply: false });
                }
            }
            SyncMsg::Digest(theirs) => {
                let own = st.mine(me)?.contains(&who);
                let sees = st.audience()?;
                let ids = have_ids(&st.env_groups()?, &sees, &who, own);
                // As a `Have { reply: true }` would: addresses and presence back, history on a mismatch.
                let to = vec![st.store.peer(from.as_bytes())?];
                self.broadcast(to.clone(), SyncMsg::Peers(self.peer_list(&st, &who)?));
                let online = self.active.load(Ordering::Relaxed);
                if let Some(m) = st.presence_msg(&who, me, online)? {
                    self.broadcast(to.clone(), m);
                }
                let ours = digest(&ids);
                let request = self
                    .digest_peers
                    .lock()
                    .unwrap()
                    .entry(who)
                    .or_default()
                    .request(ours, theirs, Instant::now());
                if request {
                    let ids = [ids, st.dropped(&sees, &who)?].concat();
                    self.broadcast(to, SyncMsg::Have { ids, reply: true });
                }
            }
            SyncMsg::Peers(list) => self.add_peers(&st, &list)?,
            SyncMsg::Presence { online, ago } => st.take_presence(who, online, ago)?,
            SyncMsg::Settings(list) => st.take_settings(who, me, list)?,
            SyncMsg::Typing { group_id, voice } => {
                ensure!(st.audience()?(&group_id, &who), "not in this chat");
                let chat = st.chat_of(&group_id)?.context("unknown chat")?;
                if let Some(tx) = &*self.typing_tx.lock().unwrap() {
                    let _ = tx.try_send(Typing {
                        chat,
                        from: who,
                        voice,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn serve_joins(self: Arc<Self>, mut joins: JoinInbox) {
        while let Some((from, req, reply)) = joins.recv().await {
            match self.accept_join(from, &req) {
                Ok(resp) => {
                    let _ = reply.send(resp);
                    if let Err(e) = self.refresh_profile(true) {
                        eprintln!("mycel: profile resend failed: {e}");
                    }
                }
                Err(e) => {
                    let _ = reply.send(vec![]);
                    eprintln!("mycel: join from {} refused: {e}", from.fmt_short());
                }
            }
        }
    }

    /// Admin side of §4.3: burns the secret, adds the KeyPackage, sends the commit to old members.
    fn accept_join(&self, from: EndpointId, req: &[u8]) -> Result<Vec<u8>> {
        let (req, proof): (JoinReq, _) = postcard::take_from_bytes(req)?;
        let ticket: EndpointTicket = req.addr.ticket.parse()?;
        ensure!(
            ticket.endpoint_addr().id == from && verify_addr(&req.addr, from.as_bytes()),
            "address is not the sender's"
        );
        if !proof.is_empty() {
            let dev = *from.as_bytes();
            let me = self.device_id();
            ensure!(
                mycel_crypto::verify_bytes(&me, &dir::account_link_msg(&dev), proof),
                "invalid account enrollment proof"
            );
            let key = format!("account-welcome:{}", hex(&dev));
            {
                let st = self.st.lock().unwrap();
                ensure!(
                    st.my_account(me)? == me && st.admin()? == me,
                    "not the account root"
                );
                ensure!(
                    st.store.meta(&format!("revoked:{}", hex(&dev)))?.is_none(),
                    "revoked device"
                );
                if let Some(welcome) = st.store.meta(&key)? {
                    return Ok(welcome);
                }
            }
            let welcome = self.accept_link(from, &req, true)?;
            self.st.lock().unwrap().store.set_meta(&key, &welcome)?;
            return Ok(welcome);
        }
        let link = format!("link:{}", hex(&req.secret));
        if self.st.lock().unwrap().store.take_meta(&link)? {
            return self.accept_link(from, &req, false);
        }
        let sib = self.sibling_kps()?;
        // The directory's reusable contact link (§4.6) is not burned.
        let public = self.is_public_secret(&req.secret);
        let mut st = self.st.lock().unwrap();
        if public {
            let account = st.account_of(from.as_bytes())?;
            ensure!(st.gid(&Some(account)).is_err(), "already a contact");
        }
        if public
            || st
                .store
                .take_meta(&format!("contact:{}", hex(&req.secret)))?
        {
            // A contact link: a new pair group with the two of us and our other devices (§4.2);
            // the joiner adds its own other devices.
            let mut gid = [0u8; 32];
            getrandom::fill(&mut gid)?;
            st.mls.create_group(&gid)?;
            let mut kps = vec![req.key_package.clone()];
            let ours = !sib.is_empty();
            // The joiner gets our other devices' addresses too: they are in the group.
            let mut peers = vec![self.my_addr()?];
            for (d, _) in &sib {
                let a = st.store.peer(d).ok();
                peers.extend(a.and_then(|b| postcard::from_bytes(&b).ok()));
            }
            kps.extend(sib.into_iter().map(|s| s.1));
            let (ids, _commit, welcome) = st.mls.add_members(&gid, &kps)?;
            let id = ids[0];
            ensure!(id == *from.as_bytes(), "KeyPackage is not the sender's");
            st.add_contact(gid, id)?;
            if public {
                st.add_stranger(id)?;
            }
            st.save_mls()?;
            st.store
                .upsert_peer(&id, &postcard::to_allocvec(&req.addr)?)?;
            if let Some(r) = &req.addr.relay {
                self.learn_relays(&st, std::slice::from_ref(r))?;
            }
            if ours {
                // Our other devices get the Welcome as an epoch-0 envelope of the group, also
                // through our space's mailbox topic (§4.4).
                let w = st.envelope(gid, welcome.clone(), 0)?;
                st.store_env(&w)?;
                self.post_box_at(&w, &st.group()?[..16], false, None);
                // Not to the joiner: it joins from the answer, a second join would fail.
                let to = st.peers_of(&gid)?.into_iter();
                let to = to.filter(|p| peer_addr(p).is_some_and(|a| a.id != from));
                self.broadcast(to.collect(), SyncMsg::Envs(vec![w]));
            }
            self.push_registered.lock().unwrap().clear();
            return Ok(postcard::to_allocvec(&JoinResp { welcome, peers })?);
        }
        ensure!(st.admin()? == self.device_id(), "not the admin");
        // `invite:` is empty while unused, else holds the joiner's device, its answer and the time:
        // that same device may ask again within INVITE_RETRY (a dropped last step).
        let key = format!("invite:{}", hex(&req.secret));
        if st.store.meta(&key)?.is_none() && st.co_invite(&req.secret)? {
            st.store.set_meta(&key, &[])?;
        }
        match st.store.meta(&key)? {
            None => bail!("unknown or used invite"),
            Some(v) if !v.is_empty() => {
                let (at, dev, resp): (u64, [u8; 32], Vec<u8>) = postcard::from_bytes(&v)?;
                ensure!(
                    dev == *from.as_bytes() && now_ms()? < at + INVITE_RETRY,
                    "unknown or used invite"
                );
                return Ok(resp);
            }
            Some(_) => {}
        }
        let gid = st.group()?;
        let epoch = st.mls.epoch(&gid);
        let (ids, commit, welcome) = st
            .mls
            .add_members(&gid, std::slice::from_ref(&req.key_package))?;
        let id = ids[0];
        ensure!(id == *from.as_bytes(), "KeyPackage is not the sender's");
        st.save_mls()?;
        let env = st.envelope(gid, commit, epoch)?;
        st.store_env(&env)?;
        let peers = st.peers_of(&gid)?;
        let list = self.peer_list(&st, &id)?;
        st.store
            .upsert_peer(from.as_bytes(), &postcard::to_allocvec(&req.addr)?)?;
        if let Some(r) = &req.addr.relay {
            self.learn_relays(&st, std::slice::from_ref(r))?;
        }
        self.post_box(&env, false, None);
        self.broadcast(peers.clone(), SyncMsg::Envs(vec![env]));
        self.broadcast(peers, SyncMsg::Peers(vec![req.addr]));
        let resp = postcard::to_allocvec(&JoinResp {
            welcome,
            peers: list,
        })?;
        st.store.set_meta(
            &key,
            &postcard::to_allocvec(&(now_ms()?, *from.as_bytes(), resp.clone()))?,
        )?;
        Ok(resp)
    }
}

/// A stored peer is a SignedAddr, or a bare ticket string (admin from the invite, data before 2b).
fn peer_addr(p: &[u8]) -> Option<EndpointAddr> {
    let t: EndpointTicket = std::str::from_utf8(p)
        .ok()
        .and_then(|s| s.parse().ok())
        .or_else(|| {
            postcard::from_bytes::<SignedAddr>(p)
                .ok()?
                .ticket
                .parse()
                .ok()
        })?;
    Some(t.into())
}

/// A chat message shown to the user (has delivery ticks and receipts).
/// What edits and pins say over a history: the latest text of each edited message (its
/// author's edits only) and the pinned messages, oldest pin first.
pub fn edits_and_pins(hist: &[Event]) -> (HashMap<EventId, String>, Vec<EventId>) {
    let author: HashMap<_, _> = hist.iter().map(|e| (e.id, e.author_device)).collect();
    let (mut edits, mut pins) = (HashMap::new(), vec![]);
    for e in hist {
        match &e.body {
            EventBody::Edit { target, new_text }
                if author.get(target) == Some(&e.author_device) =>
            {
                edits.insert(*target, new_text.clone());
            }
            EventBody::Pin { target, pinned } if author.contains_key(target) => {
                pins.retain(|p| p != target);
                if *pinned {
                    pins.push(*target);
                }
            }
            _ => {}
        }
    }
    (edits, pins)
}

/// A link preview as shown under a message.
#[derive(Clone)]
pub struct LinkPreview {
    pub url: String,
    pub title: String,
    pub desc: String,
    pub image: Option<Vec<u8>>,
}

/// Link previews over a history, per message: only the message's own author may attach one, and
/// the first wins (sizes are capped: the data comes from a peer).
pub fn links(hist: &[Event]) -> HashMap<EventId, LinkPreview> {
    let author: HashMap<_, _> = hist.iter().map(|e| (e.id, e.author_device)).collect();
    let mut out = HashMap::new();
    for e in hist {
        if let EventBody::Link {
            target,
            url,
            title,
            desc,
            image,
        } = &e.body
            && author.get(target) == Some(&e.author_device)
            && url.len() <= 2048
            && title.len() <= 600
            && desc.len() <= 1200
            && image.as_ref().is_none_or(|i| i.len() <= 40_000)
        {
            out.entry(*target).or_insert_with(|| LinkPreview {
                url: url.clone(),
                title: title.clone(),
                desc: desc.clone(),
                image: image.clone(),
            });
        }
    }
    out
}

/// The reactions on one message: each emoji (in the order first set) with who set it.
pub type Reactions = Vec<(String, Vec<DeviceId>)>;

/// Reactions over a history, per message.
pub fn reactions(hist: &[Event]) -> HashMap<EventId, Reactions> {
    let known: HashSet<_> = hist.iter().map(|e| e.id).collect();
    let mut out: HashMap<EventId, Reactions> = HashMap::new();
    for e in hist {
        let EventBody::Reaction {
            target,
            emoji,
            remove,
        } = &e.body
        else {
            continue;
        };
        // An emoji is a few code points; longer strings from a peer are junk.
        if !known.contains(target) || emoji.len() > 32 {
            continue;
        }
        let slots = out.entry(*target).or_default();
        let i = match slots.iter().position(|(x, _)| x == emoji) {
            Some(i) => i,
            None => {
                slots.push((emoji.clone(), vec![]));
                slots.len() - 1
            }
        };
        let who = &mut slots[i].1;
        who.retain(|d| *d != e.author_device);
        if !remove {
            who.push(e.author_device);
        }
    }
    for slots in out.values_mut() {
        slots.retain(|(_, who)| !who.is_empty());
    }
    out.retain(|_, s| !s.is_empty());
    out
}

/// A poll as its history makes it.
pub struct PollState {
    pub question: String,
    pub options: Vec<String>,
    pub multi: bool,
    pub anonymous: bool,
    /// Who chose each option (devices): each one's latest vote wins.
    pub votes: Vec<Vec<DeviceId>>,
    pub closed: bool,
}

/// Polls over a history. Votes after the author closed a poll, and malformed ones, don't count.
pub fn polls(hist: &[Event]) -> HashMap<EventId, PollState> {
    let mut out: HashMap<EventId, (DeviceId, PollState)> = HashMap::new();
    for e in hist {
        match &e.body {
            // Sizes are capped: the data comes from a peer.
            EventBody::Poll {
                question,
                options,
                multi,
                anonymous,
            } if (2..=10).contains(&options.len())
                && question.len() <= 1000
                && options.iter().all(|o| o.len() <= 300) =>
            {
                let p = PollState {
                    question: question.clone(),
                    options: options.clone(),
                    multi: *multi,
                    anonymous: *anonymous,
                    votes: vec![vec![]; options.len()],
                    closed: false,
                };
                out.insert(e.id, (e.author_device, p));
            }
            EventBody::Vote { poll, choices } => {
                let Some((_, p)) = out.get_mut(poll) else {
                    continue;
                };
                if p.closed
                    || (!p.multi && choices.len() > 1)
                    || choices.iter().any(|&c| c as usize >= p.options.len())
                {
                    continue;
                }
                for (i, who) in p.votes.iter_mut().enumerate() {
                    who.retain(|d| *d != e.author_device);
                    if choices.contains(&(i as u8)) {
                        who.push(e.author_device);
                    }
                }
            }
            EventBody::PollClose { poll } => {
                if let Some((author, p)) = out.get_mut(poll)
                    && *author == e.author_device
                {
                    p.closed = true;
                }
            }
            _ => {}
        }
    }
    out.into_iter().map(|(id, (_, p))| (id, p)).collect()
}

fn is_msg(b: &EventBody) -> bool {
    matches!(
        b.msg(),
        EventBody::Text { .. } | EventBody::Media { .. } | EventBody::Poll { .. }
    )
}

/// What counts as unread from someone else: a message or a call.
fn is_receipt(b: &EventBody) -> bool {
    matches!(b, EventBody::Receipt { .. })
}

fn is_incoming(b: &EventBody) -> bool {
    is_msg(b)
        || matches!(
            b,
            EventBody::Call {
                action: mycel_proto::CallAction::Offer { .. }
                    | mycel_proto::CallAction::Invite { .. },
                ..
            }
        )
}

/// Ids of our envelopes `peer` may get: its chats' ones, snapshots only for our own devices.
fn have_ids(
    envs: &[EnvelopeIndex],
    sees: &impl Fn(&[u8; 32], &[u8; 32]) -> bool,
    peer: &[u8; 32],
    own: bool,
) -> Vec<[u8; 32]> {
    envs.iter()
        .filter(|(_, g, v)| sees(g, peer) && (*v != dir::offline::SNAPSHOT_VERSION || own))
        .map(|(i, _, _)| *i)
        .collect()
}

// Retention differences can leave two peers with permanently different sets.
// A change on either side or an explicit sync bypasses the idle retry delay.
#[derive(Default)]
struct DigestPeer {
    mismatch: Option<([u8; 32], [u8; 32], Instant)>,
}
impl DigestPeer {
    fn request(&mut self, ours: [u8; 32], theirs: [u8; 32], now: Instant) -> bool {
        if ours == theirs {
            self.mismatch = None;
            return false;
        }
        if let Some((a, b, at)) = self.mismatch
            && (a, b) == (ours, theirs)
            && now.duration_since(at).as_secs() < 300
        {
            return false;
        }
        self.mismatch = Some((ours, theirs, now));
        true
    }
}

#[test]
fn unchanged_digest_mismatch_backs_off_until_either_side_changes() {
    let mut peer = DigestPeer::default();
    let now = Instant::now();
    assert!(peer.request([1; 32], [2; 32], now));
    assert!(!peer.request([1; 32], [2; 32], now + RESYNC));
    assert!(peer.request([1; 32], [2; 32], now + RESYNC * 5));
    assert!(peer.request([1; 32], [3; 32], now + RESYNC * 5));
    assert!(peer.request([4; 32], [3; 32], now + RESYNC * 5));
    assert!(!peer.request([3; 32], [3; 32], now + RESYNC * 5));
}

/// Order-independent summary of an id set (`SyncMsg::Digest`).
fn digest(ids: &[[u8; 32]]) -> [u8; 32] {
    let mut sorted = ids.to_vec();
    sorted.sort_unstable();
    let mut h = blake3::Hasher::new();
    for id in &sorted {
        h.update(id);
    }
    *h.finalize().as_bytes()
}

/// Keep backfill streams short enough to acknowledge on a slow mobile link, in MLS epoch order.
fn envelope_batches(mut envs: Vec<Envelope>) -> Vec<SyncMsg> {
    const BATCH: usize = 512 << 10;
    const FRAME_OVERHEAD: usize = 16;
    envs.sort_by_key(|e| e.epoch);
    let mut out = vec![];
    let mut batch = vec![];
    let mut bytes = FRAME_OVERHEAD;
    for env in envs {
        let size =
            postcard::experimental::serialized_size(&env).expect("envelopes always serialize");
        if size > mycel_net::MAX_MSG - FRAME_OVERHEAD {
            eprintln!("mycel: envelope exceeds the sync stream limit");
            continue;
        }
        if bytes + size > BATCH && !batch.is_empty() {
            out.push(SyncMsg::Envs(std::mem::take(&mut batch)));
            bytes = FRAME_OVERHEAD;
        }
        bytes += size;
        batch.push(env);
    }
    if !batch.is_empty() {
        out.push(SyncMsg::Envs(batch));
    }
    out
}

#[test]
fn the_history_backfill_is_sent_in_small_epoch_ordered_streams() {
    let input = [2, 0, 1].map(|epoch| Envelope {
        version: 1,
        space_id: [0; 16],
        group_id: [0; 32],
        epoch,
        ciphertext: vec![0; 300 << 10],
    });
    let batches = envelope_batches(input.into());
    assert_eq!(batches.len(), 3);
    for (epoch, batch) in batches.iter().enumerate() {
        assert!(postcard::experimental::serialized_size(batch).unwrap() <= 512 << 10);
        let SyncMsg::Envs(envs) = batch else {
            unreachable!()
        };
        assert_eq!(envs[0].epoch, epoch as u64);
    }
}

/// A fresh album id for `BlobRef::set_album`.
pub fn new_album() -> Result<String> {
    let mut id = [0; 8];
    getrandom::fill(&mut id)?;
    Ok(hex(&id))
}

/// The media kind and blob of a Media event.
pub fn media(ev: &Event) -> Option<(MediaKind, &BlobRef)> {
    match ev.body.msg() {
        EventBody::Media { kind, blob, .. } => Some((*kind, blob)),
        _ => None,
    }
}

fn now_ms() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
}

/// Wipes the decrypted media of the last run (`dir/view`) and encrypts plaintext media left in
/// `dir/media` by 0.3 or an old backup with its blob key (same bytes as the blob).
fn secure_media(dir: &Path, store: &mycel_store::Store) {
    let _ = std::fs::remove_dir_all(dir.join("view"));
    let mdir = dir.join("media");
    let Ok(rd) = std::fs::read_dir(&mdir) else {
        return;
    };
    let old: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some())
        .collect();
    if old.is_empty() {
        return;
    }
    let keys: HashMap<String, [u8; 32]> = store
        .all_events()
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, b)| postcard::from_bytes::<Event>(b).ok())
        .filter_map(|e| media(&e).map(|(_, b)| (hex(&b.hash), b.key)))
        .collect();
    for p in old {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let enc = mdir.join(stem);
        // `.part`/`.new`: half-written by an interrupted run.
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or_default();
        if !matches!(ext, "part" | "new")
            && !enc.exists()
            && let Some(key) = keys.get(stem)
        {
            let new = enc.with_extension("new");
            if let Err(e) = mycel_media::encrypt_with(&p, &new, key)
                .and_then(|()| Ok(std::fs::rename(&new, &enc)?))
            {
                eprintln!("mycel: media encrypt failed: {e}");
                continue;
            }
        }
        let _ = std::fs::remove_file(&p);
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// In-app update check: the body of a GitHub API URL (GitHub wants a User-Agent).
pub async fn https_text(url: &str) -> Result<String> {
    let r = tls_client(std::time::Duration::from_secs(15))?
        .get(url)
        .header(reqwest::header::USER_AGENT, "Mycel")
        .send()
        .await?
        .error_for_status()?;
    Ok(r.text().await?)
}

/// In-app update: downloads `url` into `to`; `on_bytes(done, total)` after each chunk (`total` 0 if unknown).
pub async fn https_download(
    url: &str,
    to: &Path,
    mut on_bytes: impl FnMut(u64, u64),
) -> Result<()> {
    let mut r = tls_client(std::time::Duration::from_secs(900))?
        .get(url)
        .header(reqwest::header::USER_AGENT, "Mycel")
        .send()
        .await?
        .error_for_status()?;
    let total = r.content_length().unwrap_or(0);
    let mut f = std::fs::File::create(to)?;
    let mut done = 0;
    while let Some(c) = r.chunk().await? {
        std::io::Write::write_all(&mut f, &c)?;
        done += c.len() as u64;
        on_bytes(done, total);
    }
    Ok(())
}

/// Settings → «Проверить»: the server answers over HTTP(S) within 5 s → its round trip in ms.
/// A relay passes on any reply; a mailbox must also say it is one.
pub async fn check_server(url: &str, mailbox: bool) -> Result<u64> {
    let b = Mailbox::new(url)?;
    let t = Instant::now();
    let r = b
        .http
        .get(&b.url)
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await?;
    let ms = t.elapsed().as_millis() as u64;
    if mailbox {
        ensure!(
            r.text().await?.contains("Mycel mailbox"),
            "this is not a Mycel mailbox"
        );
    }
    Ok(ms)
}

/// See [`Node::net_info`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct NetInfo {
    /// Connected home relay.
    pub home: Option<String>,
    /// Our relays (anchor, added, learned; not n0).
    pub ours: Vec<String>,
    /// None of ours answers: the public n0 relays stand in.
    pub fallback: bool,
    pub n0: bool,
    /// Open sync connections, direct and via a relay.
    pub direct: usize,
    pub relayed: usize,
    /// This endpoint's P2P traffic since opening the space, excluding HTTP mailbox and server traffic.
    pub received_bytes: u64,
    pub sent_bytes: u64,
    /// Accepted call payload bytes within P2P traffic: audio rx/tx, video rx/tx.
    pub call_bytes: [u64; 4],
    /// HTTP payloads only: downloaded mailbox pages and blobs, accepted envelope and blob uploads.
    pub mailbox_received_bytes: u64,
    pub mailbox_sent_bytes: u64,
    /// Our addresses as seen from the internet.
    pub public: Vec<String>,
    /// Last failed dial or send: (unix ms, error).
    pub error: Option<(u64, String)>,
}

/// A running relay and, on a main server, its username directory (§4.6). Stops when dropped.
#[cfg(not(target_os = "android"))]
pub struct RelayServer {
    task: tokio::task::JoinHandle<()>,
    /// The same relay over TLS (`serve_tls`).
    tls: Option<tokio::task::JoinHandle<()>>,
    svc: iroh_relay::server::RelayService,
    dir: Option<dir::DirServer>,
}

#[cfg(not(target_os = "android"))]
impl Drop for RelayServer {
    fn drop(&mut self) {
        self.task.abort();
        if let Some(t) = &self.tls {
            t.abort();
        }
        // Relayed clients live outside the accept loop: disconnect them, so they move to
        // whatever serves the port next.
        let svc = self.svc.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move { svc.shutdown().await });
        }
    }
}

#[cfg(not(target_os = "android"))]
impl RelayServer {
    /// Endpoint id of the directory, if this server runs one.
    pub fn dir_id(&self) -> Option<EndpointId> {
        self.dir.as_ref().map(|d| d.id())
    }

    /// Releases an account name locally through the server's administration panel.
    pub fn release_username(&self, name: &str) -> Result<bool> {
        self.dir
            .as_ref()
            .context("directory is unavailable")?
            .release_username(name)
    }

    /// Also serves the relay as HTTPS on `port` (443 looks like any website to a censor):
    /// clients whose plain path is blocked find it as `https://<same host>` (DESIGN §6.1).
    /// The certificate is self-signed; clients accept any for an IP host (see `mycel_net`).
    // shortcut: no mailbox and no ACME here; a domain host needs a real certificate in front.
    pub async fn serve_tls(&mut self, port: u16) -> Result<()> {
        let cert = rcgen::generate_simple_self_signed(vec!["mycel-relay".to_string()])?;
        let key = rustls::pki_types::PrivateKeyDer::try_from(cert.signing_key.serialize_der())
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)?;
        let tls = iroh_relay::server::http_server::TlsConfig::new(Arc::new(cfg));
        let listener =
            tokio::net::TcpListener::bind(std::net::SocketAddr::from(([0, 0, 0, 0], port)))
                .await
                .with_context(|| format!("port {port} is busy"))?;
        let svc = self.svc.clone();
        self.tls = Some(tokio::spawn(async move {
            let mut conns = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    Some(_) = conns.join_next() => {}
                    r = listener.accept() => if let Ok((s, _)) = r {
                        conns.spawn(svc.clone().handle_connection(s, Some(tls.clone()), std::time::Duration::from_secs(30)));
                    }
                }
            }
        }));
        Ok(())
    }

    /// Waits until the accept loop stops.
    pub async fn join(&mut self) -> Result<(), tokio::task::JoinError> {
        (&mut self.task).await
    }
}

/// iroh-relay over plain HTTP on the port of `url` (like `http://1.2.3.4:3340`), all interfaces.
/// Pass the same URL as [`Opts::own_relay`]. Kept running until the returned server is dropped.
// Plain HTTP; `RelayServer::serve_tls` adds the HTTPS twin on 443. Needs the TCP port forwarded and NAT loopback on the router.
#[cfg(not(target_os = "android"))]
pub async fn spawn_relay(url: &str) -> Result<RelayServer> {
    relay_with(url, None, None).await
}

/// An anchor that is also a main server (§4.6): the relay, the username directory (`dir_key`,
/// `directory.json` in `data`; the relay port answers its id at [`dir::ID_PATH`]) and a mailbox
/// (the `mailbox/worker.js` API on the relay port, envelopes in `data/box`, blobs in
/// `data/blob`, pushes with `data/fcm.json`, only for `data/allow.json` if it lists anyone).
#[cfg(not(target_os = "android"))]
pub async fn spawn_anchor(url: &str, data: &Path) -> Result<RelayServer> {
    let id = Arc::new(std::sync::OnceLock::new());
    let boxes = Arc::new(serverbox::ServerBox::open(data)?);
    let mut relay = relay_with(url, Some(id.clone()), Some(boxes.clone())).await?;
    let d = dir::DirServer::spawn(data, url).await?;
    let _ = id.set(d.id().to_string());
    let u: RelayUrl = url.parse()?;
    let _ = boxes.me.set(dir::pinned(&u, &d.id()));
    relay.dir = Some(d);
    Ok(relay)
}

/// The iroh relay service with our own accept loop, so the port can also answer `/mycel-id`
/// and, with `boxes`, the mailbox.
#[cfg(not(target_os = "android"))]
async fn relay_with(
    url: &str,
    dir_id: Option<Arc<std::sync::OnceLock<String>>>,
    boxes: Option<Arc<serverbox::ServerBox>>,
) -> Result<RelayServer> {
    use http::response::Builder;
    use http_body_util::Full;
    use hyper::body::{Bytes, Incoming};
    use iroh_relay::server::http_server::{BytesBody, Handlers, HyperError, RelayService};
    use iroh_relay::server::{AllowAll, Metrics};
    type Req = hyper::Request<Incoming>;
    fn reply(
        b: Builder,
        code: u16,
        text: String,
    ) -> Result<hyper::Response<BytesBody>, HyperError> {
        let body: BytesBody = Box::new(Full::new(Bytes::from(text)));
        b.status(code)
            .header("Access-Control-Allow-Origin", "*")
            .body(body)
            .map_err(|e| Box::new(e) as HyperError)
    }
    let u: RelayUrl = url.parse().context("relay url like http://1.2.3.4:3340")?;
    let port = u
        .port_or_known_default()
        .context("relay url without port")?;
    let mut h = Handlers::default();
    h.insert(
        (http::Method::GET, "/"),
        Box::new(|_: Req, b: Builder| reply(b, 200, "Mycel relay".into())),
    );
    // Clients measure latency here.
    h.insert(
        (http::Method::GET, iroh_relay::http::RELAY_PROBE_PATH),
        Box::new(|_: Req, b: Builder| reply(b, 200, String::new())),
    );
    if let Some(id) = dir_id {
        h.insert(
            (http::Method::GET, dir::ID_PATH),
            Box::new(move |_: Req, b: Builder| match id.get() {
                Some(id) => reply(b, 200, id.clone()),
                None => reply(b, 503, "starting".into()),
            }),
        );
    }
    let svc = RelayService::new(
        h,
        http::HeaderMap::new(),
        None,
        iroh_relay::KeyCache::new(1024),
        Arc::new(AllowAll),
        Arc::new(Metrics::default()),
    );
    let listener = tokio::net::TcpListener::bind(std::net::SocketAddr::from(([0, 0, 0, 0], port)))
        .await
        .with_context(|| format!("port {port} is busy"))?;
    let s2 = svc.clone();
    let task = tokio::spawn(async move {
        let svc = s2;
        // Dropped with the task on abort, which ends every connection.
        let mut conns = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = conns.join_next() => {}
                r = listener.accept() => if let Ok((s, addr)) = r {
                    let svc = svc.clone();
                    match &boxes {
                        None => {
                            conns.spawn(svc.handle_connection(s, None, std::time::Duration::from_secs(30)));
                        }
                        Some(b) => {
                            conns.spawn(serve_with_box(s, addr.ip(), svc, b.clone()));
                        }
                    }
                }
            }
        }
    });
    Ok(RelayServer {
        task,
        tls: None,
        svc,
        dir: None,
    })
}

/// One HTTP connection of a main server: mailbox requests are ours, the rest is the relay's.
// shortcut: no establish timeout here (iroh's handle_connection has one); a slow client holds a task.
#[cfg(not(target_os = "android"))]
async fn serve_with_box(
    s: tokio::net::TcpStream,
    ip: std::net::IpAddr,
    svc: iroh_relay::server::RelayService,
    b: Arc<serverbox::ServerBox>,
) {
    let service = BoxSvc {
        ip,
        relay: iroh_relay::server::http_server::RelayServiceWithNotify::new(
            svc,
            Arc::new(tokio::sync::Notify::new()),
        ),
        b,
    };
    let io = hyper_util::rt::TokioIo::new(iroh_relay::server::streams::MaybeTlsStream::Plain(s));
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(io, service)
        .with_upgrades()
        .await;
}

#[cfg(not(target_os = "android"))]
#[derive(Clone)]
struct BoxSvc {
    relay: iroh_relay::server::http_server::RelayServiceWithNotify,
    b: Arc<serverbox::ServerBox>,
    ip: std::net::IpAddr,
}

#[cfg(not(target_os = "android"))]
impl hyper::service::Service<hyper::Request<hyper::body::Incoming>> for BoxSvc {
    type Response = hyper::Response<iroh_relay::server::http_server::BytesBody>;
    type Error = iroh_relay::server::http_server::HyperError;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn call(&self, req: hyper::Request<hyper::body::Incoming>) -> Self::Future {
        let s = self.clone();
        Box::pin(async move {
            match serverbox::serve(s.b.clone(), s.ip, req).await {
                Ok(resp) => Ok(resp),
                Err(req) => s.relay.call(req).await,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_057_photo_and_removal_without_message_history() {
        let dir = tempfile::tempdir().unwrap();
        let (node, _rx) = Node::open(dir.path(), "test", &Opts::default())
            .await
            .unwrap();
        let id = node.device_id();
        let key = format!("profile-photo:{}", hex(&id));
        for (ts, data) in [(7u64, Some(vec![1u8, 2, 3])), (8, None)] {
            let raw = postcard::to_allocvec(&(ts, [0u8; 32], data.clone())).unwrap();
            node.st.lock().unwrap().store.set_meta(&key, &raw).unwrap();
            assert_eq!(node.cached_profile_photos(&[id])[&id], (ts, data));
        }
        node.close().await;
    }

    #[tokio::test]
    async fn incompatible_record_does_not_hide_history_or_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let (node, _rx) = Node::open(&dir.path().join("n"), "pa", &Opts::default())
            .await
            .unwrap();
        node.create_space().unwrap();
        node.set_profile("Alice", "", 0).unwrap();
        assert_eq!(
            Node::saved_profile_name(&dir.path().join("n"), "pa")
                .unwrap()
                .as_deref(),
            Some("Alice")
        );
        let msg = node.send_text(&None, "before", None).unwrap();
        let mut bytes = postcard::to_allocvec(&msg).unwrap();
        let body = postcard::to_allocvec(&msg.body).unwrap();
        let i = bytes.windows(body.len()).position(|b| b == body).unwrap();
        bytes[i] = 100;
        node.st
            .lock()
            .unwrap()
            .store
            .insert_event(&[7; 32], chat_key(&None), 10, 1, &bytes)
            .unwrap();
        assert!(node.all_events().is_err());
        assert!(node.visible_history(&None).unwrap().contains(&msg));
        let (profiles, skipped) = node.profiles_with_skipped().unwrap();
        assert_eq!(skipped, 1);
        assert_eq!(profiles[&node.device_id()].0, "Alice");
        assert!(node.unread(&None).is_ok());
        assert!(node.all_events().is_err());
    }

    #[test]
    fn poll_counts_latest_votes_until_closed() {
        let ev = |id: u8, dev: u8, body| Event {
            id: [id; 32],
            author_device: [dev; 32],
            parents: vec![],
            lamport: id as u64,
            timestamp_ms: 0,
            body,
            signature: vec![],
        };
        let poll = [1; 32];
        let vote = |id, dev, choices| ev(id, dev, EventBody::Vote { poll, choices });
        let hist = vec![
            ev(
                1,
                7,
                EventBody::Poll {
                    question: "Куда?".into(),
                    options: vec!["Лес".into(), "Море".into()],
                    multi: false,
                    anonymous: false,
                },
            ),
            vote(2, 8, vec![0]),
            vote(3, 9, vec![1]),
            // Two choices in a single-choice poll: ignored.
            vote(4, 9, vec![0, 1]),
            // A changed vote replaces the earlier one.
            vote(5, 8, vec![1]),
            // Only the author closes it.
            ev(6, 8, EventBody::PollClose { poll }),
            ev(7, 7, EventBody::PollClose { poll }),
            vote(8, 9, vec![0]),
        ];
        let p = &polls(&hist)[&poll];
        assert!(p.closed);
        assert_eq!(p.votes, [vec![], vec![[9; 32], [8; 32]]]);
    }

    #[cfg(not(target_os = "android"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn voice_playback_is_per_note_private_and_independent_of_reads() {
        async fn until(check: impl Fn() -> bool) {
            for _ in 0..150 {
                if check() {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            panic!("two local peers did not converge");
        }
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        // Also works on CI hosts without LAN addresses or multicast discovery.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let _relay = spawn_relay(&url).await.unwrap();
        let opts = Opts {
            extra_relays: vec![url],
            ..Default::default()
        };
        let (a, _rx_a) = Node::open(dirs[0].path(), "pa", &opts).await.unwrap();
        let (b, _rx_b) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
        a.create_space().unwrap();
        a.set_profile("А", "", 0).unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        let (to_a, to_b) = (Some(a.device_id()), Some(b.device_id()));
        until(|| b.profiles().unwrap().contains_key(&a.device_id())).await;
        b.open_dm(a.device_id()).unwrap();
        b.send_text(&to_a, "hi", None).unwrap();
        until(|| !a.unread(&to_b).unwrap().is_empty()).await;
        let note = || {
            a.send_msg(
                &to_b,
                EventBody::Media {
                    kind: MediaKind::Voice,
                    blob: BlobRef {
                        hash: [7; 32],
                        key: [0; 32],
                        size: 10,
                        mime: "audio/webm".into(),
                        name: None,
                        preview: None,
                        duration_ms: Some(1000),
                        dims: None,
                    },
                    reply_to: None,
                    caption: None,
                },
                None,
            )
            .unwrap()
            .id
        };
        let first = note();
        let second = note();
        let text = a.send_text(&to_b, "text", None).unwrap().id;
        until(|| [first, second, text].iter().all(|id| b.event(id).is_ok())).await;
        let played = || a.played_voices(&to_b, &a.history(&to_b).unwrap());
        let marks = |n: &Node, c: &Chat| {
            n.history(c)
                .unwrap()
                .iter()
                .filter(|e| matches!(e.body, EventBody::VoicePlayed { .. }))
                .count()
        };
        let receipts = |n: &Node, enabled| {
            let mut p = n.privacy();
            p.read_receipts = enabled;
            n.set_privacy(p).unwrap();
        };
        b.mark_read(&to_a).unwrap();
        until(|| a.statuses(&to_b).unwrap().contains(&(second, 2))).await;
        assert!(played().unwrap().is_empty());
        a.mark_voice_played(first).unwrap(); // own
        b.mark_voice_played(text).unwrap(); // not a voice
        receipts(&b, false);
        b.mark_voice_played(second).unwrap();
        assert_eq!(marks(&a, &to_b) + marks(&b, &to_a), 0);
        receipts(&b, true);
        let later = a.send_text(&to_b, "later", None).unwrap().id;
        until(|| b.unread(&to_a).unwrap().contains(&later)).await;
        b.mark_voice_played(second).unwrap();
        b.mark_voice_played(second).unwrap(); // replay
        until(|| played().unwrap().contains(&second)).await;
        assert_eq!(played().unwrap(), HashSet::from([second]));
        assert_eq!(marks(&b, &to_a), 1);
        assert!(b.unread(&to_a).unwrap().contains(&later));
        receipts(&a, false);
        assert!(played().is_none());
        receipts(&a, true);
        a.delete(second, true).unwrap();
        until(|| b.event_removed(&second).unwrap()).await;
        assert_eq!(marks(&a, &to_b) + marks(&b, &to_a), 0);
        assert!(b.mark_voice_played(second).is_err());
        a.close().await;
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn awaits_receipt_until_it_arrives() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let opts = Opts::default();
        let (a, _rx_a) = Node::open(dirs[0].path(), "pa", &opts).await.unwrap();
        let (b, _rx_b) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
        a.create_space().unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        assert!(!a.awaiting_receipt());
        a.send_text(&None, "hi", None).unwrap();
        assert!(a.awaiting_receipt());
        for _ in 0..100 {
            if !a.awaiting_receipt() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(!a.awaiting_receipt(), "the receipt did not stop the wait");
        a.close().await;
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn backup_restores_history_as_a_new_device() {
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, _rx) = Node::open(src.path(), "pa", &Opts::default())
            .await
            .unwrap();
        a.create_space().unwrap();
        a.set_profile("Ирина", "", 1).unwrap();
        let ev = a.send_text(&None, "hi", None).unwrap();
        let mut dm = ev.clone();
        dm.id = [9; 32];
        a.st.lock()
            .unwrap()
            .store_event(&dm, &Some([7; 32]))
            .unwrap();
        let media = src.path().join("media");
        std::fs::create_dir_all(&media).unwrap();
        // Over one segment: the stream has a next and a last part.
        std::fs::write(media.join("x.jpg"), vec![5u8; 1_500_000]).unwrap();
        let old = a.device_id();
        a.close().await;

        let file = dst.path().join("b.mycelbak");
        backup::write(&file, "bk", &[("Моё", src.path(), "pa")], true).unwrap();
        let to = dst.path().join("s");
        let err = backup::restore(&file, "bad", "pw", |_| Ok(to.clone())).unwrap_err();
        assert_eq!(err.to_string(), backup::BAD_PASSWORD);
        assert!(!to.exists());
        let names = backup::restore(&file, "bk", "pw", |_| Ok(to.clone())).unwrap();
        assert_eq!(names, ["Моё"]);
        assert_eq!(
            std::fs::read(to.join("media").join("x.jpg")).unwrap().len(),
            1_500_000
        );

        let (b, _rx) = Node::open(&to, "pw", &Opts::default()).await.unwrap();
        assert_ne!(b.device_id(), old, "a restored device has a new key");
        assert!(b.admin().is_err(), "history has no live space");
        assert_eq!(b.profiles().unwrap()[&old].0, "Ирина");
        assert!(b.history(&None).unwrap().contains(&ev));
        assert_eq!(b.dms().unwrap(), vec![[7; 32]]);
        b.mark_read(&None).unwrap();
        b.mark_read(&Some([7; 32])).unwrap();
        assert_eq!(b.history(&Some([7; 32])).unwrap(), vec![dm]);
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn delete_for_all_drops_the_envelope() {
        let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, _ra) = Node::open(da.path(), "pa", &Opts::default()).await.unwrap();
        let (b, _rb) = Node::open(db.path(), "pb", &Opts::default()).await.unwrap();
        a.create_space().unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        let m = a.send_text(&None, "oops", None).unwrap();
        let env = |n: &Node| n.st.lock().unwrap().store.event_env(&m.id).unwrap();
        for _ in 0..100 {
            if env(&b).is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let (id, _) = env(&b).expect("b keeps the envelope");
        let stored = |n: &Node| {
            let st = n.st.lock().unwrap();
            st.store.envelopes().unwrap().iter().any(|(e, _)| *e == id)
        };
        assert!(stored(&a) && stored(&b));
        a.set_transcript("silence", "").unwrap();
        assert_eq!(
            a.transcript("silence").unwrap().as_deref(),
            Some(""),
            "no speech is a result, not a missing one"
        );
        a.set_transcript(&hex(&m.id), "hi").unwrap();
        a.delete(m.id, true).unwrap();
        assert!(!stored(&a));
        assert_eq!(
            a.transcript(&hex(&m.id)).unwrap(),
            None,
            "the transcript goes too"
        );
        for _ in 0..100 {
            if !stored(&b) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(!stored(&b), "the receiver (an anchor) drops it too");
        assert!(b.st.lock().unwrap().store.has_envelope(&id).unwrap());
        a.close().await;
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn media_rests_encrypted() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("in.bin");
        let data = vec![42u8; 300_000];
        std::fs::write(&src, &data).unwrap();
        let dir = d.path().join("n");
        let (a, _rx) = Node::open(&dir, "pa", &Opts::default()).await.unwrap();
        a.create_space().unwrap();
        let meta = BlobRef {
            hash: [0; 32],
            size: 0,
            key: [0; 32],
            mime: "application/octet-stream".into(),
            name: Some("in.bin".into()),
            preview: None,
            duration_ms: None,
            dims: None,
        };
        let ev = a
            .send_media(&None, MediaKind::File, &src, meta, None)
            .await
            .unwrap();
        let b = media(&ev).unwrap().1.clone();
        let enc = dir.join("media").join(hex(&b.hash));
        let ct = std::fs::read(&enc).unwrap();
        assert_ne!(ct[..16], data[..16]);
        assert_eq!(
            std::fs::read(a.media_path(&b).await.unwrap()).unwrap(),
            data
        );
        a.close().await;
        drop(a);
        assert!(!dir.join("view").exists(), "close wipes the plaintext");
        // A 0.3 folder: plaintext in media, no ciphertext; the next start encrypts it.
        std::fs::remove_file(&enc).unwrap();
        std::fs::write(
            dir.join("media").join(format!("{}.bin", hex(&b.hash))),
            &data,
        )
        .unwrap();
        let (a, _rx) = Node::open(&dir, "pa", &Opts::default()).await.unwrap();
        assert_eq!(std::fs::read(&enc).unwrap(), ct);
        assert_eq!(std::fs::read_dir(dir.join("media")).unwrap().count(), 1);
        assert_eq!(
            std::fs::read(a.media_path(&b).await.unwrap()).unwrap(),
            data
        );
        a.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn backup_by_recovery_phrase() {
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, _rx) = Node::open(src.path(), "pa", &Opts::default())
            .await
            .unwrap();
        a.create_space().unwrap();
        let ev = a.send_text(&None, "hi", None).unwrap();
        a.close().await;

        let words = backup::new_phrase().unwrap();
        assert_eq!(words.split(' ').count(), 24);
        let file = dst.path().join("b.mycelbak");
        backup::write(&file, &words, &[("Моё", src.path(), "pa")], false).unwrap();
        // Typed back with other case and spacing.
        let typed = format!(
            "  {}
",
            words.to_uppercase().replace(' ', "   ")
        );
        assert_eq!(backup::phrase(&typed).unwrap(), words);
        // A swapped word breaks the checksum (almost always) or the key.
        let mut w: Vec<_> = words.split(' ').collect();
        w.swap(0, 1);
        let other = backup::new_phrase().unwrap();
        assert!(backup::phrase("abandon ability").is_err());
        assert!(backup::phrase(&format!("{} zzzz", &words[..words.rfind(' ').unwrap()])).is_err());
        let to = dst.path().join("s");
        let err = backup::restore(&file, &other, "pw", |_| Ok(to.clone())).unwrap_err();
        assert_eq!(err.to_string(), backup::BAD_PASSWORD);
        if let Ok(p) = backup::phrase(&w.join(" ")) {
            assert!(backup::restore(&file, &p, "pw", |_| Ok(to.clone())).is_err());
        }
        assert!(!to.exists());
        let pw = backup::phrase(&typed).unwrap();
        assert_eq!(
            backup::restore(&file, &pw, "pw", |_| Ok(to.clone())).unwrap(),
            ["Моё"]
        );
        let (b, _rx) = Node::open(&to, "pw", &Opts::default()).await.unwrap();
        assert!(b.history(&None).unwrap().contains(&ev));
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn simultaneous_dms_converge_on_one_sending_group() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let opts = Opts::default();
        let (a, _ra) = Node::open(dirs[0].path(), "pa", &opts).await.unwrap();
        let (b, _rb) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
        a.create_space().unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        let (ida, idb) = (a.device_id(), b.device_id());
        a.set_profile("A", "", 1).unwrap();
        b.set_profile("B", "", 2).unwrap();
        for _ in 0..200 {
            if a.profiles().unwrap().contains_key(&idb) && b.profiles().unwrap().contains_key(&ida)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        // Both sides create their 1:1 group before either Welcome arrives (what open_dm does
        // when the two open a chat at once), then each applies the other's Welcome.
        let kp = |n: &Node| n.st.lock().unwrap().mls.key_package(false).unwrap();
        let (kp_a, kp_b) = (kp(&a), kp(&b));
        let open = |n: &Node, kp: Vec<u8>, peer: [u8; 32]| {
            let mut st = n.st.lock().unwrap();
            let mut gid = [0u8; 32];
            getrandom::fill(&mut gid).unwrap();
            st.mls.create_group(&gid).unwrap();
            let (_, _, welcome) = st.mls.add_members(&gid, &[kp]).unwrap();
            st.add_dm(gid, peer).unwrap();
            st.save_mls().unwrap();
            st.envelope(gid, welcome, 0).unwrap()
        };
        let w_a = open(&a, kp_b, idb);
        let w_b = open(&b, kp_a, ida);
        b.st.lock().unwrap().receive(&w_a, idb).unwrap();
        a.st.lock().unwrap().receive(&w_b, ida).unwrap();
        let gid = |n: &Node, p: [u8; 32]| n.st.lock().unwrap().gid(&Some(p)).unwrap();
        let groups = |n: &Node, p: [u8; 32]| {
            n.st.lock()
                .unwrap()
                .dms()
                .unwrap()
                .into_iter()
                .filter(|(_, q)| *q == p)
                .count()
        };
        assert_eq!((groups(&a, idb), groups(&b, ida)), (2, 2));
        // Both send into the smaller group id; the other group is only read.
        let smaller = [w_a.group_id, w_b.group_id].into_iter().min().unwrap();
        assert_eq!(gid(&a, idb), smaller);
        assert_eq!(gid(&b, ida), smaller);
        let ev = a.send_text(&Some(idb), "hi", None).unwrap();
        let ev2 = b.send_text(&Some(ida), "там", None).unwrap();
        for _ in 0..200 {
            if b.history(&Some(ida)).unwrap().contains(&ev)
                && a.history(&Some(idb)).unwrap().contains(&ev2)
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(b.history(&Some(ida)).unwrap().contains(&ev));
        assert!(a.history(&Some(idb)).unwrap().contains(&ev2));
        a.close().await;
        b.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn invite_answer_is_repeated_for_the_same_device_only() {
        let dirs = [
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        ];
        let opts = Opts::default();
        let (a, _ra) = Node::open(dirs[0].path(), "pa", &opts).await.unwrap();
        let (b, _rb) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
        let (c, _rc) = Node::open(dirs[2].path(), "pc", &opts).await.unwrap();
        a.create_space().unwrap();
        let link = a.invite().await.unwrap();
        let b32 = link.strip_prefix(LINK).unwrap();
        let (_, secret, _, _): ([u8; 32], [u8; 16], String, Vec<String>) =
            postcard::from_bytes(&BASE32_NOPAD.decode(b32.as_bytes()).unwrap()).unwrap();
        let req = |n: &Node| {
            let key_package = n.st.lock().unwrap().mls.key_package(false).unwrap();
            let addr = n.my_addr().unwrap();
            postcard::to_allocvec(&JoinReq {
                secret,
                key_package,
                addr,
            })
            .unwrap()
        };
        let id = |n: &Node| EndpointId::from_bytes(&n.device_id()).unwrap();

        let first = a.accept_join(id(&b), &req(&b)).unwrap();
        assert!(!first.is_empty());
        // The joiner lost the answer and asks again with a new KeyPackage: same Welcome back.
        let again = a.accept_join(id(&b), &req(&b)).unwrap();
        assert_eq!(first, again);
        // Another device with the same link is refused.
        assert!(a.accept_join(id(&c), &req(&c)).is_err());
        a.close().await;
        b.close().await;
        c.close().await;
    }

    #[tokio::test]
    async fn relay_over_tls_with_a_self_signed_certificate() {
        let mut relay = spawn_relay("http://127.0.0.1:34881").await.unwrap();
        relay.serve_tls(34882).await.unwrap();
        let (net, ..) = mycel_net::Net::bind(
            mycel_net::SecretKey::generate(),
            0,
            &["https://127.0.0.1:34882".into()],
            false,
        )
        .await
        .unwrap();
        net.online().await;
        assert!(net.relay_up());
        net.close().await;
    }

    #[tokio::test]
    async fn checks_a_relay_and_tells_it_from_a_mailbox() {
        let url = "http://127.0.0.1:34871";
        let _relay = spawn_relay(url).await.unwrap();
        assert!(check_server(url, false).await.is_ok());
        assert!(check_server(url, true).await.is_err());
        assert!(check_server("http://127.0.0.1:1", false).await.is_err());
    }
}
