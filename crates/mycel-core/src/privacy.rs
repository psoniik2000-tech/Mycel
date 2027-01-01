//! Presence ("online", "last seen") and the privacy settings, as in Telegram.
//! Both live in the local database; peers only learn our presence, sent per peer as the
//! settings allow.

// Settings (privacy, muted chats) reach our other devices as `SyncMsg::Settings`, sent only to
// them with every sync; the later change of a key wins. Not an event: a group's members would see it.

use crate::{Chat, Node, State, chat_key, hex, is_msg, now_ms, peer_addr};
use anyhow::Result;
use mycel_proto::{CallAction, Event, EventBody, SyncMsg};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

/// Who something is open to.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    Everyone,
    Contacts,
    Nobody,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Privacy {
    /// Who sees when we are online; whoever does not, we do not see either.
    pub last_seen: Who,
    /// Calls from others are declined without ringing.
    pub calls: Who,
    /// Off: no Read receipts in 1:1 chats, ours or shown from the partner.
    pub read_receipts: bool,
    /// Off: our @username does not come up in the directory search.
    pub findable: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self {
            last_seen: Who::Everyone,
            calls: Who::Everyone,
            read_receipts: true,
            findable: true,
        }
    }
}

/// What we may show about someone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presence {
    pub online: bool,
    /// Path to the account's active device, or its available sync path (true = relay).
    pub link: Option<bool>,
    /// Unix ms they were last active; `hidden`: only roughly known (we last heard from them).
    pub seen: Option<u64>,
    /// They hide it from us, or we hide ours from them.
    pub hidden: bool,
}

/// The latest presence a device sent us, in our clock.
#[derive(Serialize, Deserialize, Clone, Copy)]
struct Report {
    online: bool,
    /// None: hidden from us.
    at: Option<u64>,
    got: u64,
}

type Reports = Vec<([u8; 32], Report)>;

impl State {
    fn privacy(&self) -> Result<Privacy> {
        let p = match self.setting("privacy")? {
            Some(v) => Some(v),
            None => self.store.meta("privacy")?, // before settings were synced
        };
        Ok(p.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    fn synced(&self) -> Result<Vec<(String, u64, Vec<u8>)>> {
        let r = self.store.meta("synced")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    pub(crate) fn setting(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .synced()?
            .into_iter()
            .find(|(k, ..)| k == key)
            .map(|(.., v)| v))
    }

    /// Keeps `value` if `at` is later than what we have (the larger value on a tie, so every
    /// device settles on the same one).
    fn put_setting(&self, key: &str, at: u64, value: Vec<u8>) -> Result<()> {
        let mut all = self.synced()?;
        match all.iter_mut().find(|(k, ..)| k == key) {
            Some(old) if (old.1, &old.2) >= (at, &value) => return Ok(()),
            Some(old) => *old = (key.into(), at, value),
            None => all.push((key.into(), at, value)),
        }
        self.store.set_meta("synced", &postcard::to_allocvec(&all)?)
    }

    /// Settings from one of our devices.
    pub(crate) fn take_settings(
        &self,
        from: [u8; 32],
        me: [u8; 32],
        list: Vec<(String, u64, Vec<u8>)>,
    ) -> Result<()> {
        anyhow::ensure!(self.mine(me)?.contains(&from), "not our device");
        for (k, at, v) in list.into_iter().take(16) {
            if k.len() <= 32 && v.len() <= 64 << 10 {
                self.put_setting(&k, at, v)?;
            }
        }
        Ok(())
    }

    fn reports(&self) -> Result<Reports> {
        let r = self.store.meta("presence")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    /// Devices that do not count as contacts until we write to them: they came by our public
    /// link, or we removed them.
    // shortcut: known only to the device that saw it; our other devices count them as contacts.
    fn strangers(&self) -> Result<Vec<[u8; 32]>> {
        let r = self.store.meta("strangers")?;
        Ok(r.map(|b| postcard::from_bytes(&b))
            .transpose()?
            .unwrap_or_default())
    }

    pub(crate) fn add_stranger(&self, dev: [u8; 32]) -> Result<()> {
        let mut s = self.strangers()?;
        if !s.contains(&dev) {
            s.push(dev);
            self.store
                .set_meta("strangers", &postcard::to_allocvec(&s)?)?;
        }
        Ok(())
    }

    /// A contact: added by a contact link (not a stranger), or someone we wrote to.
    fn is_contact(&self, account: &[u8; 32], me: [u8; 32]) -> Result<bool> {
        let contacts = self.contacts()?;
        let added = self
            .dms()?
            .iter()
            .any(|(g, p)| p == account && contacts.contains(g));
        if added {
            let mut stranger = false;
            for s in self.strangers()? {
                stranger |= self.account_of(&s)? == *account;
            }
            if !stranger {
                return Ok(true);
            }
        }
        let mine = self.mine(me)?;
        Ok(self
            .store
            .events(chat_key(&Some(*account)))?
            .iter()
            .any(|b| {
                postcard::from_bytes::<Event>(b)
                    .is_ok_and(|e| mine.contains(&e.author_device) && is_msg(&e.body))
            }))
    }

    fn allows(&self, who: Who, account: &[u8; 32], me: [u8; 32]) -> Result<bool> {
        Ok(match who {
            Who::Everyone => true,
            Who::Contacts => self.is_contact(account, me)?,
            Who::Nobody => false,
        })
    }

    /// Our presence for device `to`; None: nothing to tell (never active here, or our device).
    pub(crate) fn presence_msg(
        &self,
        to: &[u8; 32],
        me: [u8; 32],
        online: bool,
    ) -> Result<Option<SyncMsg>> {
        if self.mine(me)?.contains(to) {
            let all = self.synced()?;
            return Ok((!all.is_empty()).then_some(SyncMsg::Settings(all)));
        }
        if !self.allows(self.privacy()?.last_seen, &self.account_of(to)?, me)? {
            return Ok(Some(SyncMsg::Presence {
                online: false,
                ago: None,
            }));
        }
        let at = self.store.meta("active_at")?;
        let Some(at) = at.and_then(|v| v.try_into().ok().map(u64::from_le_bytes)) else {
            return Ok(None);
        };
        let ago = if online {
            0
        } else {
            (now_ms()?.saturating_sub(at) / 1000).min(u32::MAX as u64) as u32
        };
        Ok(Some(SyncMsg::Presence {
            online,
            ago: Some(ago),
        }))
    }

    pub(crate) fn touch_active(&self) -> Result<()> {
        self.store.set_meta("active_at", &now_ms()?.to_le_bytes())
    }

    pub(crate) fn take_presence(
        &self,
        from: [u8; 32],
        online: bool,
        ago: Option<u32>,
    ) -> Result<()> {
        let got = now_ms()?;
        let at = ago.map(|a| got.saturating_sub(a as u64 * 1000));
        let mut r = self.reports()?;
        r.retain(|(d, _)| *d != from);
        r.push((from, Report { online, at, got }));
        self.store.set_meta("presence", &postcard::to_allocvec(&r)?)
    }
}

impl Node {
    pub fn privacy(&self) -> Privacy {
        self.st.lock().unwrap().privacy().unwrap_or_default()
    }

    /// Saves the settings and tells the peers and our other devices at once. A changed `findable`
    /// needs a new `dir_register`.
    pub fn set_privacy(&self, p: Privacy) -> Result<()> {
        self.set_setting("privacy", postcard::to_allocvec(&p)?)
    }

    /// A setting our other devices share (the app's own keys, e.g. "muted"); the later change wins.
    pub fn set_setting(&self, key: &str, value: Vec<u8>) -> Result<()> {
        self.st.lock().unwrap().put_setting(key, now_ms()?, value)?;
        self.send_presence();
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Option<Vec<u8>> {
        self.st.lock().unwrap().setting(key).ok().flatten()
    }

    /// A value kept only in this device's database (not synced): the app's scheduled messages.
    pub fn local_get(&self, k: &str) -> Option<Vec<u8>> {
        self.st
            .lock()
            .unwrap()
            .store
            .meta(&format!("local:{k}"))
            .ok()
            .flatten()
    }

    pub fn local_set(&self, k: &str, v: &[u8]) -> Result<()> {
        self.st
            .lock()
            .unwrap()
            .store
            .set_meta(&format!("local:{k}"), v)
    }

    /// The app is on screen (`true`) or went away: peers learn it now and with every sync.
    pub fn set_active(&self, active: bool) {
        if self.active.swap(active, Ordering::Relaxed) == active {
            return;
        }
        if cfg!(target_os = "android") {
            self.sync_wake.notify_one();
        }
        if let Err(e) = self.st.lock().unwrap().touch_active() {
            eprintln!("mycel: presence failed: {e}");
        }
        self.send_presence();
    }

    /// One try per peer, like typing: the periodic sync repeats it.
    fn send_presence(&self) {
        let (me, online) = (self.device_id(), self.active.load(Ordering::Relaxed));
        let out = (|| {
            let st = self.st.lock().unwrap();
            let mut out = vec![];
            for p in st.store.peers()? {
                if let Some(addr) = peer_addr(&p)
                    && addr.id != self.net.id()
                    && !self.net.defer_idle(addr.id)
                    && st.knows(addr.id.as_bytes())?
                    && let Some(m) = st.presence_msg(addr.id.as_bytes(), me, online)?
                {
                    out.push((addr, m));
                }
            }
            anyhow::Ok(out)
        })();
        match out {
            Ok(out) => {
                for (addr, msg) in out {
                    let net = self.net.clone();
                    tokio::spawn(async move { net.send(addr, &msg).await });
                }
            }
            Err(e) => eprintln!("mycel: presence failed: {e}"),
        }
    }

    /// Online / last seen of a member or contact (an account), as far as both sides' settings
    /// allow. An older app sends no presence: online = connected.
    pub fn presence(&self, account: &[u8; 32]) -> Presence {
        self.presences(std::slice::from_ref(account))[account]
    }

    /// Read and group reports once for the whole member list.
    pub fn presences(&self, accounts: &[[u8; 32]]) -> HashMap<[u8; 32], Presence> {
        let me = self.device_id();
        let mut reports = HashMap::<_, Reports>::new();
        let visible = {
            let st = self.st.lock().unwrap();
            let devices = st.accounts().unwrap_or_default();
            for (device, report) in st.reports().unwrap_or_default() {
                reports
                    .entry(State::account_in(&devices, &device))
                    .or_default()
                    .push((device, report));
            }
            let who = st.privacy().map_or(Who::Nobody, |p| p.last_seen);
            accounts
                .iter()
                .map(|account| st.allows(who, account, me).unwrap_or(false))
                .collect::<Vec<_>>()
        };
        let now = now_ms().unwrap_or_default();
        let modern = self.digest_peers.lock().unwrap();
        accounts
            .iter()
            .zip(visible)
            .map(|(account, visible)| {
                let (mut link, mut heard) = self.link(account);
                let mut seen = None;
                let mut active_link = None;
                let reports = reports.get(account).map_or(&[][..], Vec::as_slice);
                // Only legacy clients lack presence support. A modern phone may be awake for push only.
                let mut online =
                    reports.is_empty() && link.is_some() && !modern.contains_key(account);
                for (device, r) in reports {
                    let (path, last) = self.link(device);
                    heard = heard.max(last).max(Some(r.got));
                    link = link.or(path);
                    seen = seen.max(r.at);
                    if r.online
                        && r.at.is_some()
                        && now
                            .checked_sub(r.got)
                            .is_some_and(|age| age < 2 * crate::RESYNC.as_millis() as u64)
                        && (path.is_some()
                            || mycel_net::EndpointId::from_bytes(device)
                                .is_ok_and(|d| self.net.reconnecting(d)))
                    {
                        online = true;
                        active_link = active_link.or(path);
                    }
                }
                let hidden = !visible || (!reports.is_empty() && seen.is_none());
                (
                    *account,
                    Presence {
                        online: online && !hidden,
                        seen: if hidden || reports.is_empty() {
                            heard
                        } else {
                            seen
                        }
                        .map(|at| at.min(now)),
                        hidden,
                        link: active_link.or(link),
                    },
                )
            })
            .collect()
    }

    /// A contact removed on this device is a stranger to the "contacts" settings again.
    pub fn forget_contact(&self, account: &[u8; 32]) -> Result<()> {
        self.st.lock().unwrap().add_stranger(*account)
    }

    /// Declines an incoming call the settings do not allow; true = do not ring.
    pub(crate) fn screen_call(&self, ev: &Event) -> bool {
        let EventBody::Call {
            call_id,
            action: CallAction::Offer { .. } | CallAction::Invite { .. },
        } = &ev.body
        else {
            return false;
        };
        let (from, me) = (self.account_of(&ev.author_device), self.device_id());
        if from == self.account() {
            return false;
        }
        let ok = {
            let st = self.st.lock().unwrap();
            st.privacy().and_then(|p| st.allows(p.calls, &from, me))
        };
        if ok.unwrap_or(false) {
            return false;
        }
        if let Err(e) = self.call_reject(*call_id) {
            eprintln!("mycel: call reject failed: {e}");
        }
        true
    }

    fn read_mark_key(chat: &Chat) -> String {
        format!("read_mark:{}", hex(chat_key(chat)))
    }

    /// Whether Read receipts are off for this chat.
    pub(crate) fn hides_reads(&self, chat: &Chat) -> bool {
        chat.is_some() && !self.privacy().read_receipts
    }

    /// How far we read while receipts were off (lamport), kept here instead of a receipt.
    // shortcut: not synced to our other devices.
    pub(crate) fn read_mark(&self, chat: &Chat) -> Result<Option<u64>> {
        let st = self.st.lock().unwrap();
        let v = st.store.meta(&Self::read_mark_key(chat))?;
        Ok(v.and_then(|v| v.try_into().ok().map(u64::from_le_bytes)))
    }

    pub(crate) fn set_read_mark(&self, chat: &Chat, lamport: u64) -> Result<()> {
        let st = self.st.lock().unwrap();
        st.store
            .set_meta(&Self::read_mark_key(chat), &lamport.to_le_bytes())
    }
}
