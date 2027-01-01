//! Calls (DESIGN.md §9): signalling as `Call` events in the chat, media on ALPN `mycel/call/1`.
//! Mesh: one connection per pair. The smaller id dials first, the answering side can recover.
//! Frames are encoded by the client. The core encrypts and transports them.

use crate::{Chat, Node, hex};
use anyhow::{Context, Result, ensure};
use mycel_net::{CALL_ALPN, CALL_STATUS_ALPN, Connection, EndpointAddr, EndpointId};
use mycel_proto::{CallAction, Event, EventBody};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout};

/// Frame kinds: audio goes as a datagram (loss is fine), video as a reliable stream per frame.
pub const AUDIO: u8 = 0;
pub const VIDEO_KEY: u8 = 1;
pub const VIDEO_DELTA: u8 = 2;
/// "Send a key frame now" (like PLI): empty datagram to a sender, or our own signal to the UI after a drop.
/// A 0.2.x peer takes it for a broken video frame and waits for the next key frame, which this very request brings.
pub const KEY_REQUEST: u8 = 3;
/// Key frame requests (and the key frames they cause) are spaced at least this far apart.
const KEY_GAP: Duration = Duration::from_millis(400);
const MAX_FRAME: usize = 4 << 20;
const STATUS_TIMEOUT: Duration = Duration::from_millis(1500);
const SOLO_LIMIT: Duration = Duration::from_secs(180);
const DIAL_TIMEOUT: Duration = Duration::from_secs(2);
// Keep the initial quick retries and give a switching mobile network time to recover.
const DIAL_DELAYS_MS: [u64; 11] = [
    0, 250, 500, 1000, 2000, 4000, 8000, 12000, 20000, 25000, 30000,
];
/// After an epoch switch, frames under the old call secret are accepted this long (peers apply the commit later).
const PREV_WINDOW: Duration = Duration::from_secs(30);

/// A decrypted frame from a call participant.
#[derive(Debug, Clone)]
pub struct Frame {
    pub from: [u8; 32],
    pub kind: u8,
    pub seq: u64,
    pub data: Vec<u8>,
}

pub(crate) struct Call {
    id: [u8; 16],
    /// The chat whose members take part (the space chat: a group call; a 1:1 chat: just us two).
    chat: Chat,
    /// Frame keys derive from it per sender; an invite carries it to someone outside the chat.
    secret: [u8; 32],
    key: [u8; 32],
    /// The secret before the last epoch switch, still accepted until the given time.
    prev: Option<([u8; 32], Instant)>,
    /// The secret follows the MLS epoch; off once an invite fixed it (outsiders cannot follow the group).
    rotate: bool,
    video: bool,
    seq: u64,
    /// When we last sent a key frame request / last let one reach the encoder.
    asked_at: Option<Instant>,
    key_at: Option<Instant>,
    conns: HashMap<EndpointId, CallConn>,
    participants: Roster,
    dialers: HashMap<EndpointId, JoinHandle<()>>,
    pending_redial: Option<(EndpointId, oneshot::Sender<()>)>,
    joined_at: Instant,
    solo_since: Option<Instant>,
    join_state: JoinState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CallPeerState {
    Waiting,
    Joined,
    Left,
    Declined,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Participant {
    Joined,
    Left,
    Inactive,
}

/// Last signalling clock per device. A delayed End must not undo a later Accept.
type Roster = HashMap<[u8; 32], (u64, Participant)>;

impl Drop for Call {
    fn drop(&mut self) {
        for task in self.dialers.values() {
            task.abort();
        }
    }
}

enum JoinState {
    Starting,
    Announced,
    Superseded,
}

/// True (and restarts the gap) if `KEY_GAP` has passed since `at`.
fn gap_over(at: &mut Option<Instant>) -> bool {
    let now = Instant::now();
    if at.is_some_and(|t| now.duration_since(t) < KEY_GAP) {
        return false;
    }
    *at = Some(now);
    true
}

impl Call {
    fn update_solo(&mut self) {
        if self.conns.is_empty() {
            self.solo_since.get_or_insert_with(Instant::now);
        } else {
            self.solo_since = None;
        }
    }

    /// Switches to a new secret, keeping the old one valid for `PREV_WINDOW`.
    fn set_secret(&mut self, secret: [u8; 32], me: &[u8; 32]) {
        if secret != self.secret {
            self.prev = Some((self.secret, Instant::now() + PREV_WINDOW));
            self.secret = secret;
            self.key = frame_key(&secret, me);
        }
    }

    /// Keys a frame from `sender` may be sealed with: current secret, then the previous one in its window.
    fn keys_for(&self, sender: &[u8; 32]) -> Vec<[u8; 32]> {
        let mut keys = vec![frame_key(&self.secret, sender)];
        if let Some((s, until)) = self.prev
            && Instant::now() < until
        {
            keys.push(frame_key(&s, sender));
        }
        keys
    }

    fn waiting(&self, now: Instant) -> Option<Duration> {
        self.solo_since
            .map(|since| SOLO_LIMIT.saturating_sub(now.saturating_duration_since(since)))
    }
}

/// Secret, video, invited peers, whether the secret follows the epoch (not from an invite).
type CallSecret = ([u8; 32], bool, Vec<Vec<u8>>, bool);

/// Connection, its ordered video queue and (sent, lost) packets at the last `call_stats`.
type CallConn = (Connection, mpsc::Sender<Vec<u8>>, (u64, u64));

/// Link quality to one participant (the signal icon in the call).
#[derive(Debug, Clone)]
pub struct LinkStats {
    pub peer: [u8; 32],
    /// Round-trip time of the selected path, ms (QUIC estimate).
    pub rtt_ms: u32,
    /// Share of our packets lost since the previous query.
    pub loss: f64,
    pub relay: bool,
}

impl Node {
    /// Checks live state so a closed app or lost End event cannot leave an account stuck busy.
    pub async fn call_busy(&self) -> bool {
        if self.call_id().is_some() {
            return true;
        }
        let me = self.device_id();
        let devices = self.devices();
        let peers: Vec<_> = {
            let st = self.st.lock().unwrap();
            devices
                .into_iter()
                .filter(|d| *d != me)
                .filter_map(|d| crate::peer_addr(&st.store.peer(&d).ok()?))
                .collect()
        };
        let mut checks = JoinSet::new();
        for addr in peers {
            let net = self.net.clone();
            checks.spawn(async move {
                timeout(STATUS_TIMEOUT, async {
                    let conn = net.connect(addr, CALL_STATUS_ALPN).await?;
                    let mut stream = conn.accept_uni().await?;
                    Ok::<_, anyhow::Error>(stream.read_to_end(1).await? == [1])
                })
                .await
                .is_ok_and(|r| r.unwrap_or(false))
            });
        }
        while let Some(result) = checks.join_next().await {
            if result.unwrap_or(false) {
                return true;
            }
        }
        self.call_id().is_some()
    }

    pub(crate) async fn serve_call_status(&self, conn: Connection) {
        if !self.devices().contains(conn.remote_id().as_bytes()) {
            conn.close(0u32.into(), b"not a linked device");
            return;
        }
        let _ = timeout(STATUS_TIMEOUT, async {
            let mut stream = conn.open_uni().await?;
            stream
                .write_all(&[u8::from(self.call_id().is_some())])
                .await?;
            stream.finish()?;
            let _ = stream.stopped().await;
            Ok::<_, anyhow::Error>(())
        })
        .await;
    }

    /// Starts a call: sends an Offer to the chat. Others join with `call_accept`.
    pub fn call_offer(self: &Arc<Self>, chat: &Chat, video: bool) -> Result<([u8; 16], Event)> {
        ensure!(self.call.lock().unwrap().is_none(), "already in a call");
        let mut id = [0u8; 16];
        getrandom::fill(&mut id)?;
        Ok((id, self.join_call(id, *chat, CallAction::Offer { video })?))
    }

    /// Invites the members of `chat` (a 1:1 chat or another group) to the call we are in.
    pub fn call_invite(&self, chat: &Chat) -> Result<Event> {
        let (id, secret, video, conns) = {
            let g = self.call.lock().unwrap();
            let c = g.as_ref().context("not in a call")?;
            let conns: Vec<_> = c.conns.keys().map(|p| *p.as_bytes()).collect();
            (c.id, c.secret, c.video, conns)
        };
        // Connected ones and those who joined but are still being dialled.
        let mut all = conns;
        for p in self.call_members(id)? {
            if !all.contains(&p) && p != self.device_id() {
                all.push(p);
            }
        }
        let peers = {
            let st = self.st.lock().unwrap();
            all.iter().filter_map(|p| st.store.peer(p).ok()).collect()
        };
        let action = CallAction::Invite {
            video,
            secret,
            peers,
        };
        self.call_event(id, chat, action)
    }

    pub fn call_accept(self: &Arc<Self>, id: [u8; 16]) -> Result<Event> {
        ensure!(self.call.lock().unwrap().is_none(), "already in a call");
        self.join_call(id, self.call_chat(id)?, CallAction::Accept)
    }

    /// In the call before the event goes out, so a peer dialling us on it is not refused.
    fn join_call(self: &Arc<Self>, id: [u8; 16], chat: Chat, action: CallAction) -> Result<Event> {
        let joined_at = self.enter_call(id, chat, &action)?;
        let event = self.call_event(id, &chat, action).inspect_err(|_| {
            self.call
                .lock()
                .unwrap()
                .take_if(|c| c.joined_at == joined_at);
        })?;
        let superseded = {
            let mut call = self.call.lock().unwrap();
            let current = call
                .as_mut()
                .filter(|c| c.joined_at == joined_at)
                .context("call ended")?;
            if matches!(current.join_state, JoinState::Superseded) {
                call.take()
            } else {
                current.join_state = JoinState::Announced;
                None
            }
        };
        if let Some(c) = superseded {
            self.finish_call(c)?;
            anyhow::bail!("Звонок принят на другом устройстве");
        }
        Ok(event)
    }

    pub fn call_reject(&self, id: [u8; 16]) -> Result<Event> {
        self.call_event(id, &self.call_chat(id)?, CallAction::Reject)
    }

    /// The chat a call was offered in.
    pub fn call_chat(&self, id: [u8; 16]) -> Result<Chat> {
        self.readable_events()?
            .0
            .into_iter()
            .find(|(_, e)| matches!(e.body, EventBody::Call { call_id, .. } if call_id == id))
            .map(|(c, _)| c)
            .context("no such call")
    }

    /// Leaves the current call (sends End); no-op outside a call.
    pub fn call_end(&self) -> Result<Option<Event>> {
        self.end_session(None)
    }

    /// A delayed UI action must not hang up a newer call.
    pub fn call_end_if(&self, id: [u8; 16]) -> Result<Option<Event>> {
        self.end_session(Some(id))
    }

    fn end_session(&self, id: Option<[u8; 16]>) -> Result<Option<Event>> {
        let ended = self
            .call
            .lock()
            .unwrap()
            .take_if(|c| id.is_none_or(|i| c.id == i));
        ended.map(|c| self.finish_call(c)).transpose()
    }

    fn finish_call(&self, c: Call) -> Result<Event> {
        for (conn, ..) in c.conns.values() {
            conn.close(0u32.into(), b"end");
        }
        let end = self.call_event(c.id, &c.chat, CallAction::End)?;
        for chat in self.invited_chats(c.id)? {
            if chat != c.chat
                && let Err(e) = self.call_event(c.id, &chat, CallAction::End)
            {
                eprintln!("mycel: failed to end invitation: {e}");
            }
        }
        Ok(end)
    }

    /// Id of the call we are in.
    pub fn call_id(&self) -> Option<[u8; 16]> {
        self.call.lock().unwrap().as_ref().map(|c| c.id)
    }

    /// Avoid encoding media when nobody can receive it.
    pub fn call_media_ready(&self, id: [u8; 16]) -> bool {
        self.call
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.id == id && !c.conns.is_empty())
    }

    /// Restart exhausted dialers only for members still active in this call.
    pub fn retry_voice(self: &Arc<Self>, id: [u8; 16]) {
        let peers: Vec<_> = {
            let guard = self.call.lock().unwrap();
            let Some(c) = guard.as_ref().filter(|c| c.id == id) else {
                return;
            };
            c.participants
                .iter()
                .filter_map(|(p, (_, s))| (*s == Participant::Joined).then_some(*p))
                .collect()
        };
        for peer in peers {
            self.dial(id, peer, None);
        }
    }

    /// Current signalling state without rescanning the history on each audio tick.
    pub fn call_peer_state(&self, id: [u8; 16]) -> Option<CallPeerState> {
        let guard = self.call.lock().unwrap();
        let c = guard.as_ref().filter(|c| c.id == id)?;
        Some(
            if !c.conns.is_empty()
                || c.participants
                    .values()
                    .any(|(_, s)| *s == Participant::Joined)
            {
                CallPeerState::Joined
            } else if c
                .participants
                .values()
                .any(|(_, s)| *s == Participant::Left)
            {
                CallPeerState::Left
            } else if c.participants.is_empty() {
                CallPeerState::Waiting
            } else {
                CallPeerState::Declined
            },
        )
    }

    /// Current call and the time left waiting for a participant, if alone.
    pub fn call_session(&self) -> Option<([u8; 16], Option<Duration>)> {
        self.call
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| (c.id, c.waiting(Instant::now())))
    }

    /// Encrypts a frame and sends it to every connected participant.
    pub fn call_send(&self, kind: u8, data: &[u8]) -> Result<()> {
        self.send_frame(None, kind, data)
    }

    /// Frame from one particular encoder session, possibly queued before a hangup.
    pub fn call_send_if(&self, id: [u8; 16], kind: u8, data: &[u8]) -> Result<()> {
        self.send_frame(Some(id), kind, data)
    }

    fn send_frame(&self, id: Option<[u8; 16]>, kind: u8, data: &[u8]) -> Result<()> {
        let me = self.device_id();
        let mut g = self.call.lock().unwrap();
        let c = g.as_mut().context("not in a call")?;
        ensure!(id.is_none_or(|i| c.id == i), "call ended");
        if c.conns.is_empty() || kind == KEY_REQUEST && !gap_over(&mut c.asked_at) {
            return Ok(());
        }
        c.seq += 1;
        let pkt = mycel_media::seal_frame(&c.key, kind, c.seq, data);
        let mut dropped = false;
        let mut accepted = 0;
        for (conn, video, _) in c.conns.values() {
            if kind == AUDIO || kind == KEY_REQUEST {
                if conn.send_datagram(pkt.clone().into()).is_ok() {
                    accepted += 1;
                }
            } else if video.try_send(pkt.clone()).is_err() {
                dropped = true;
            } else {
                accepted += 1;
            }
        }
        let index = if kind == AUDIO { 1 } else { 3 };
        self.call_bytes[index].fetch_add(
            data.len() as u64 * accepted,
            std::sync::atomic::Ordering::Relaxed,
        );
        // A full queue dropped the frame: the next one must be a key frame, so tell our encoder.
        if dropped && gap_over(&mut c.key_at) {
            let tx = self.frames.lock().unwrap().clone();
            if let Some(tx) = tx {
                let _ = tx.try_send(Frame {
                    from: me,
                    kind: KEY_REQUEST,
                    seq: 0,
                    data: vec![],
                });
            }
        }
        Ok(())
    }

    /// Frames of the current and later calls go to the returned receiver (replacing an older one).
    pub fn call_frames(&self) -> mpsc::Receiver<Frame> {
        let (tx, rx) = mpsc::channel(512);
        *self.frames.lock().unwrap() = Some(tx);
        rx
    }

    /// Per-participant RTT and packet loss since the previous query.
    pub fn call_stats(&self) -> Vec<LinkStats> {
        let mut g = self.call.lock().unwrap();
        let Some(c) = g.as_mut() else { return vec![] };
        c.conns
            .iter_mut()
            .map(|(peer, (conn, _, prev))| {
                let st = conn.stats();
                let (ds, dl) = (
                    st.sent_packets.saturating_sub(prev.0),
                    st.lost_packets.saturating_sub(prev.1),
                );
                *prev = (st.sent_packets, st.lost_packets);
                let paths = conn.paths();
                let path = paths.iter().find(|p| p.is_selected());
                LinkStats {
                    peer: *peer.as_bytes(),
                    rtt_ms: path.as_ref().map_or(0, |p| p.rtt().as_millis() as u32),
                    loss: if ds == 0 { 0.0 } else { dl as f64 / ds as f64 },
                    relay: path.is_some_and(|p| p.is_relay()),
                }
            })
            .collect()
    }

    /// One invitation per call. Roster refreshes and replayed offers must not
    /// start the ringtone after this account answered or declined elsewhere.
    pub fn call_should_ring(&self, ev: &Event) -> bool {
        let EventBody::Call {
            call_id,
            action: CallAction::Offer { .. } | CallAction::Invite { .. },
        } = &ev.body
        else {
            return false;
        };
        if self.call_id() == Some(*call_id)
            || !crate::now_ms().is_ok_and(|t| t.abs_diff(ev.timestamp_ms) < 60_000)
        {
            return false;
        }
        let own = self.devices();
        if own.contains(&ev.author_device) {
            return false;
        }
        let Ok((events, _)) = self.readable_events() else {
            return false;
        };
        let mut present = false;
        for (_, e) in events {
            let EventBody::Call {
                call_id: id,
                action,
            } = e.body
            else {
                continue;
            };
            if id != *call_id {
                continue;
            }
            if own.contains(&e.author_device) {
                return false;
            }
            if e.author_device == ev.author_device {
                if e.id == ev.id {
                    present = true;
                } else if (e.lamport < ev.lamport
                    && matches!(action, CallAction::Offer { .. } | CallAction::Invite { .. }))
                    || (e.lamport > ev.lamport
                        && matches!(action, CallAction::End | CallAction::Reject))
                {
                    return false;
                }
            }
        }
        present
    }

    /// Devices in call `id` by the chat history: last action Offer/Accept = in, End/Reject = out.
    pub fn call_members(&self, id: [u8; 16]) -> Result<Vec<[u8; 32]>> {
        Ok(self
            .call_roster(id)?
            .into_iter()
            .filter_map(|(d, (_, state))| (state == Participant::Joined).then_some(d))
            .collect())
    }

    fn call_roster(&self, id: [u8; 16]) -> Result<Roster> {
        let mut last = HashMap::new();
        for (_, e) in self.readable_events()?.0 {
            if let EventBody::Call { call_id, action } = e.body
                && call_id == id
            {
                let state = match action {
                    CallAction::End | CallAction::Reject => Participant::Inactive,
                    _ => Participant::Joined,
                };
                last.insert(e.author_device, (e.lamport, state));
            }
        }
        Ok(last)
    }

    fn invited_chats(&self, id: [u8; 16]) -> Result<Vec<Chat>> {
        let me = self.device_id();
        let mut chats = vec![];
        for (chat, e) in self.readable_events()?.0 {
            if e.author_device == me
                && matches!(e.body, EventBody::Call { call_id, action: CallAction::Invite { .. } } if call_id == id)
                && !chats.contains(&chat)
            {
                chats.push(chat);
            }
        }
        Ok(chats)
    }

    /// Sends a fresh Invite to every chat we invited into call `id`.
    fn reinvite(&self, id: [u8; 16]) -> Result<()> {
        for chat in self.invited_chats(id)? {
            self.call_invite(&chat)?;
        }
        Ok(())
    }

    /// An Offer can overtake the End of the previous call on a different QUIC stream.
    /// Wait off the inbox loop so it can process that End, and deliver the Offer only once.
    pub(crate) async fn forward_event(self: &Arc<Self>, ev: Event, tx: &mpsc::Sender<Event>) {
        if let Some(wait) = self.redial(&ev, true) {
            let (n, tx) = (self.clone(), tx.clone());
            tokio::spawn(async move {
                if let Ok(Ok(())) = timeout(Duration::from_secs(2), wait).await {
                    n.redial(&ev, false);
                }
                let _ = tx.send(ev).await;
            });
            return;
        }
        self.on_call_event(&ev);
        let wake = if let EventBody::Call {
            call_id,
            action: CallAction::End,
        } = &ev.body
        {
            self.call
                .lock()
                .unwrap()
                .as_mut()
                .filter(|c| c.id == *call_id)
                .and_then(|c| {
                    c.pending_redial
                        .take_if(|(p, _)| p.as_bytes() == &ev.author_device)
                })
        } else {
            None
        };
        let _ = tx.send(ev).await;
        if let Some((_, wake)) = wake {
            let _ = wake.send(());
        }
    }

    /// Only a new call from the last participant who explicitly left this chat can
    /// replace our empty lobby. A missing media connection alone is never an End.
    fn redial(&self, ev: &Event, may_wait: bool) -> Option<oneshot::Receiver<()>> {
        let EventBody::Call {
            call_id,
            action: CallAction::Offer { .. },
        } = &ev.body
        else {
            return None;
        };
        let peer = EndpointId::from_bytes(&ev.author_device).ok()?;
        if self.call_id().is_none_or(|id| id == *call_id)
            || crate::now_ms().ok()?.abs_diff(ev.timestamp_ms) >= SOLO_LIMIT.as_millis() as u64
            || self.account_of(&ev.author_device) == self.account()
        {
            return None;
        }
        let (chat, _) = self.event(&ev.id).ok()?;
        let mut current = self.call.lock().unwrap();
        let c = current.as_mut()?;
        let &(last, state) = c.participants.get(&ev.author_device)?;
        if c.id == *call_id
            || chat != c.chat
            || !matches!(c.join_state, JoinState::Announced)
            || last >= ev.lamport
            || c.conns.keys().any(|p| *p != peer)
            || c.participants
                .iter()
                .any(|(p, (_, s))| *p != ev.author_device && *s == Participant::Joined)
        {
            return None;
        }
        if state == Participant::Joined
            && may_wait
            && c.pending_redial
                .as_ref()
                .is_none_or(|(_, tx)| tx.is_closed())
        {
            let (tx, rx) = oneshot::channel();
            c.pending_redial = Some((peer, tx));
            return Some(rx);
        }
        if state == Participant::Left && c.conns.is_empty() {
            let ended = current.take()?;
            drop(current);
            if let Err(e) = self.finish_call(ended) {
                eprintln!("mycel: failed to leave old call lobby: {e}");
            }
        }
        None
    }

    /// Reacts to a peer's Call event: dial a newcomer (if we are the smaller id), drop a leaver.
    fn on_call_event(self: &Arc<Self>, ev: &Event) {
        let EventBody::Call { call_id, action } = &ev.body else {
            return;
        };
        let call_id = *call_id;
        let me = self.device_id();
        if matches!(action, CallAction::Accept)
            && ev.author_device != me
            && self.account_of(&ev.author_device) == self.account()
        {
            // If both linked devices answer before learning about the other, keep just one.
            if ev.author_device < me {
                let superseded = {
                    let mut call = self.call.lock().unwrap();
                    match call.as_mut().filter(|c| c.id == call_id) {
                        Some(c) if matches!(c.join_state, JoinState::Announced) => call.take(),
                        Some(c) => {
                            c.join_state = JoinState::Superseded;
                            None
                        }
                        None => None,
                    }
                };
                if let Some(c) = superseded
                    && let Err(e) = self.finish_call(c)
                {
                    eprintln!("mycel: failed to leave duplicate call: {e}");
                }
            }
            return;
        }
        let Ok(peer) = EndpointId::from_bytes(&ev.author_device) else {
            return;
        };
        let mut g = self.call.lock().unwrap();
        let Some(c) = g.as_mut().filter(|c| c.id == call_id) else {
            return;
        };
        let prev = c.participants.get(&ev.author_device);
        if prev.is_some_and(|(clock, _)| *clock >= ev.lamport) {
            return;
        }
        let state = match action {
            CallAction::End if matches!(prev, Some((_, Participant::Joined))) => Participant::Left,
            CallAction::End | CallAction::Reject => Participant::Inactive,
            _ => Participant::Joined,
        };
        c.participants.insert(ev.author_device, (ev.lamport, state));
        match action {
            CallAction::Accept => {
                // Both sides may have seen a previous End. The higher id will wait
                // for the preferred direction before trying its own path.
                let dial = me != ev.author_device && !c.conns.contains_key(&peer);
                drop(g);
                if dial {
                    self.dial(call_id, ev.author_device, None);
                }
                // Those we invited do not see this Accept: tell them who is in now.
                if let Err(e) = self.reinvite(call_id) {
                    eprintln!("mycel: re-invite failed: {e}");
                }
            }
            // A fresh list from the inviter: dial whoever joined since (they do not know us).
            CallAction::Invite { peers, secret, .. } => {
                let me = self.device_id();
                // We joined by invite: the inviter re-sends it with the new secret after an epoch switch.
                if !c.rotate {
                    c.set_secret(*secret, &me);
                }
                let new: Vec<_> = peers
                    .iter()
                    .filter_map(|a| crate::peer_addr(a))
                    .filter(|a| *a.id.as_bytes() != me && !c.conns.contains_key(&a.id))
                    .collect();
                drop(g);
                for a in new {
                    self.dial(call_id, *a.id.as_bytes(), Some(a));
                }
            }
            CallAction::End | CallAction::Reject => {
                if let Some(task) = c.dialers.remove(&peer) {
                    task.abort();
                }
                if let Some((conn, ..)) = c.conns.remove(&peer) {
                    conn.close(0u32.into(), b"end");
                }
                c.update_solo();
            }
            _ => {}
        }
    }

    /// The call's secret: from an invite to it, else the MLS exporter of the chat's group (current epoch) over the call id.
    fn call_secret(&self, id: [u8; 16], chat: &Chat) -> Result<CallSecret> {
        let mut video = false;
        let mut invite = None;
        for (_, e) in self.readable_events()?.0 {
            match e.body {
                EventBody::Call {
                    call_id,
                    action:
                        CallAction::Invite {
                            secret,
                            peers,
                            video,
                        },
                } if call_id == id => invite = Some((secret, video, peers)),
                EventBody::Call {
                    call_id,
                    action: CallAction::Offer { video: v },
                } if call_id == id => video = v,
                _ => {}
            }
        }
        if let Some((secret, video, peers)) = invite {
            return Ok((secret, video, peers, false));
        }
        Ok((self.epoch_secret(id, chat)?, video, vec![], true))
    }

    /// The MLS exporter of the chat's group (current epoch) over the call id.
    fn epoch_secret(&self, id: [u8; 16], chat: &Chat) -> Result<[u8; 32]> {
        let st = self.st.lock().unwrap();
        let k = st.mls.export(&st.gid(chat)?, "mycel call", &id, 32)?;
        Ok(k.try_into().expect("32 bytes"))
    }

    /// A commit moved the chat's epoch: switch the call secret and re-send it to those we invited.
    fn follow_epoch(&self, joined_at: Instant) -> Result<()> {
        let Some((id, chat)) = self
            .call
            .lock()
            .unwrap()
            .as_ref()
            .filter(|c| c.joined_at == joined_at && c.rotate)
            .map(|c| (c.id, c.chat))
        else {
            return Ok(());
        };
        let secret = self.epoch_secret(id, &chat)?;
        let me = self.device_id();
        let changed = {
            let mut g = self.call.lock().unwrap();
            let Some(c) = g.as_mut().filter(|c| c.joined_at == joined_at) else {
                return Ok(());
            };
            let changed = secret != c.secret;
            c.set_secret(secret, &me);
            changed
        };
        if changed {
            self.reinvite(id)?;
        }
        Ok(())
    }

    fn enter_call(
        self: &Arc<Self>,
        id: [u8; 16],
        chat: Chat,
        action: &CallAction,
    ) -> Result<Instant> {
        let me = self.device_id();
        let mut seq = [0u8; 8];
        // Random start: rejoining the same call must not reuse nonces.
        getrandom::fill(&mut seq)?;
        let (secret, video, invited, rotate) = self.call_secret(id, &chat)?;
        let video = match action {
            CallAction::Offer { video } => *video,
            _ => video,
        };
        let own_devices = self.devices();
        // Take the final roster snapshot under the same lock as on_call_event:
        // a racing End is either in this snapshot or applied to the new session.
        let mut current = self.call.lock().unwrap();
        ensure!(current.is_none(), "already in a call");
        let mut participants = self.call_roster(id)?;
        participants.retain(|p, _| !own_devices.contains(p));
        let members: Vec<_> = participants
            .iter()
            .filter_map(|(p, (_, state))| (*state == Participant::Joined).then_some(*p))
            .collect();
        ensure!(
            !matches!(action, CallAction::Accept) || !members.is_empty(),
            "Этот звонок уже завершён"
        );
        let joined_at = Instant::now();
        *current = Some(Call {
            id,
            chat,
            secret,
            key: frame_key(&secret, &me),
            prev: None,
            rotate,
            video,
            seq: u64::from_be_bytes(seq) >> 2,
            asked_at: None,
            key_at: None,
            conns: HashMap::new(),
            participants,
            dialers: HashMap::new(),
            pending_redial: None,
            joined_at,
            solo_since: Some(joined_at),
            join_state: JoinState::Starting,
        });
        drop(current);
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                sleep(Duration::from_secs(1)).await;
                let Some(n) = weak.upgrade() else { break };
                let expired = {
                    let mut call = n.call.lock().unwrap();
                    if !call.as_ref().is_some_and(|c| c.joined_at == joined_at) {
                        break;
                    }
                    call.take_if(|c| c.waiting(Instant::now()) == Some(Duration::ZERO))
                };
                if let Some(c) = expired {
                    if let Err(e) = n.finish_call(c) {
                        eprintln!("mycel: failed to end idle call: {e}");
                    }
                    break;
                }
                if let Err(e) = n.follow_epoch(joined_at) {
                    eprintln!("mycel: call rekey failed: {e}");
                }
            }
        });
        for p in &members {
            self.dial(id, *p, None);
        }
        // Participants outside our chat never see our Accept: we dial them all.
        for a in invited.iter().filter_map(|a| crate::peer_addr(a)) {
            let p = *a.id.as_bytes();
            if !own_devices.contains(&p) && !members.contains(&p) {
                self.dial(id, p, Some(a));
            }
        }
        Ok(joined_at)
    }

    fn dial(self: &Arc<Self>, id: [u8; 16], peer: [u8; 32], addr: Option<EndpointAddr>) {
        let Ok(p) = EndpointId::from_bytes(&peer) else {
            return;
        };
        let mut current = self.call.lock().unwrap();
        let Some(c) = current.as_mut().filter(|c| c.id == id) else {
            return;
        };
        if c.conns.contains_key(&p)
            || c.dialers.get(&p).is_some_and(|task| !task.is_finished())
            || c.participants
                .get(&peer)
                .is_some_and(|(_, state)| *state != Participant::Joined)
        {
            return;
        }
        let n = self.clone();
        // The lower id normally dials on Accept. If that event is delayed or
        // missing the answering endpoint must not wait for it indefinitely.
        let session = c.joined_at;
        let fallback = addr.is_none() && self.device_id() > peer;
        let task = tokio::spawn(async move {
            if fallback {
                sleep(Duration::from_secs(3)).await;
            }
            let mut attempt = 0;
            loop {
                let delay = DIAL_DELAYS_MS[attempt];
                if delay > 0 {
                    sleep(Duration::from_millis(delay)).await;
                }
                if n.net.is_closed()
                    || !n.call.lock().unwrap().as_ref().is_some_and(|c| {
                        c.id == id && !c.conns.contains_key(&p) && c.joined_at == session
                    })
                {
                    return;
                }
                // Retry using newly learned addresses. A missing address record
                // still permits dialing the authenticated endpoint over our relays.
                let known = || {
                    let st = n.st.lock().unwrap();
                    crate::peer_addr(&st.store.peer(&peer).ok()?).filter(|a| a.id == p)
                };
                let target = if attempt % 2 == 0 {
                    addr.clone().or_else(known)
                } else {
                    known().or_else(|| addr.clone())
                }
                .unwrap_or_else(|| EndpointAddr::new(p));
                // A cold relay connection on mobile can exceed the initial 2s budget.
                let budget = if attempt == 0 {
                    DIAL_TIMEOUT
                } else {
                    Duration::from_secs(6)
                };
                let result =
                    async { timeout(budget, n.net.connect(target, CALL_ALPN)).await? }.await;
                let err = match result {
                    Ok(conn) => {
                        if n.add_call_conn(conn.clone(), Some(id)).is_err() {
                            return;
                        }
                        let connected = Instant::now();
                        let reason = conn.closed().await;
                        if connected.elapsed() >= DIAL_TIMEOUT {
                            attempt = 0;
                        }
                        reason.to_string()
                    }
                    Err(e) => e.to_string(),
                };
                attempt += 1;
                if attempt == DIAL_DELAYS_MS.len() {
                    eprintln!("mycel: call dial to {} failed: {err}", hex(&peer[..4]));
                    return;
                }
            }
        });
        c.dialers.insert(p, task);
    }

    /// Keeps a call connection (ours or incoming) and forwards its decrypted frames.
    // Anyone may connect while we are in a call: without the secret they can neither read our frames nor send ones we accept.
    pub(crate) fn add_call_conn(
        self: &Arc<Self>,
        conn: Connection,
        id: Option<[u8; 16]>,
    ) -> Result<()> {
        let peer = conn.remote_id();
        let from = *peer.as_bytes();
        let (vtx, mut vrx) = mpsc::channel::<Vec<u8>>(60);
        {
            let mut current = self.call.lock().unwrap();
            let call = current.as_mut().context("not in a call")?;
            // End can race an in-flight dial, followed by a rejoin with the same id.
            if let Some(id) = id {
                ensure!(
                    id == call.id
                        && call
                            .dialers
                            .get(&peer)
                            .is_some_and(|t| t.id() == tokio::task::id()),
                    "call dial cancelled"
                );
            }
            ensure!(
                call.participants
                    .get(&from)
                    .is_none_or(|(_, state)| *state == Participant::Joined),
                "peer left the call"
            );
            // Both paths can complete together. Keep the same direction at both ends.
            if let Some((current, ..)) = call.conns.get(&peer)
                && current.close_reason().is_none()
                && id.is_some() != (self.device_id() < from)
            {
                anyhow::bail!("call path already established");
            }
            if let Some((old, ..)) = call.conns.insert(peer, (conn.clone(), vtx, (0, 0))) {
                old.close(0u32.into(), b"replaced");
            }
            call.update_solo();
        }
        // Video frames in order, one uni stream each (the receiver reads streams in order).
        let c = conn.clone();
        tokio::spawn(async move {
            while let Some(pkt) = vrx.recv().await {
                let mut s = c.open_uni().await?;
                s.write_all(&pkt).await?;
                s.finish()?;
            }
            anyhow::Ok(())
        });
        let n = self.clone();
        let c = conn.clone();
        tokio::spawn(async move {
            while let Ok(d) = c.read_datagram().await {
                n.deliver(from, &d).await;
            }
            // Closed: someone outside our chat leaves without an End we would see.
            let mut g = n.call.lock().unwrap();
            if let Some(call) = g.as_mut()
                && call
                    .conns
                    .get(&peer)
                    .is_some_and(|(x, ..)| x.stable_id() == c.stable_id())
            {
                call.conns.remove(&peer);
                call.update_solo();
                // Outgoing connections have their own bounded retry loop. On an
                // incoming path we can still recover if the original dialer stopped.
                if id.is_none()
                    && matches!(call.participants.get(&from), Some((_, Participant::Joined)))
                {
                    let call_id = call.id;
                    drop(g);
                    n.dial(call_id, from, None);
                }
            }
        });
        let n = self.clone();
        tokio::spawn(async move {
            while let Ok(mut s) = conn.accept_uni().await {
                if let Ok(d) = s.read_to_end(MAX_FRAME).await {
                    n.deliver(from, &d).await;
                }
            }
        });
        Ok(())
    }

    async fn deliver(&self, from: [u8; 32], pkt: &[u8]) {
        let keys = match self.call.lock().unwrap().as_ref() {
            Some(c) => c.keys_for(&from),
            None => return,
        };
        let Some((kind, seq, data)) = keys
            .iter()
            .find_map(|k| mycel_media::open_frame(k, pkt).ok())
        else {
            eprintln!("mycel: undecryptable call frame from {}", hex(&from[..4]));
            return;
        };
        let index = if kind == AUDIO { 0 } else { 2 };
        self.call_bytes[index].fetch_add(data.len() as u64, std::sync::atomic::Ordering::Relaxed);
        if kind == KEY_REQUEST {
            let mut g = self.call.lock().unwrap();
            if !g.as_mut().is_some_and(|c| gap_over(&mut c.key_at)) {
                return;
            }
        }
        let tx = self.frames.lock().unwrap().clone();
        if let Some(tx) = tx {
            let _ = tx
                .send(Frame {
                    from,
                    kind,
                    seq,
                    data,
                })
                .await;
        }
    }

    fn call_event(&self, call_id: [u8; 16], chat: &Chat, action: CallAction) -> Result<Event> {
        self.send_event(chat, EventBody::Call { call_id, action })
    }
}

/// One sender's frame key in a call.
fn frame_key(secret: &[u8; 32], sender: &[u8; 32]) -> [u8; 32] {
    *blake3::keyed_hash(secret, sender).as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_fresh_redial_after_end_can_replace_the_lobby() {
        let dir = tempfile::tempdir().unwrap();
        let (node, _) = Node::open(dir.path(), "test", &crate::Opts::default())
            .await
            .unwrap();
        node.create_space().unwrap();
        let (old, original) = node.call_offer(&None, false).unwrap();
        let peer = *mycel_net::SecretKey::generate().public().as_bytes();
        let other = *mycel_net::SecretKey::generate().public().as_bytes();
        let event = |clock: u8, author, chat, id, action| {
            let e = Event {
                id: [clock; 32],
                lamport: clock.into(),
                author_device: author,
                body: EventBody::Call {
                    call_id: id,
                    action,
                },
                ..original.clone()
            };
            node.st.lock().unwrap().store_event(&e, &chat).unwrap();
            e
        };
        let offer = CallAction::Offer { video: false };
        let unsolicited = event(2, peer, None, [2; 16], offer.clone());
        assert!(node.redial(&unsolicited, true).is_none());
        assert_eq!(node.call_id(), Some(old), "outgoing call was interrupted");
        node.on_call_event(&event(3, peer, None, old, CallAction::Accept));
        node.on_call_event(&event(4, peer, None, old, CallAction::End));
        let mut stale = event(5, peer, None, [5; 16], offer.clone());
        stale.timestamp_ms -= SOLO_LIMIT.as_millis() as u64;
        for ignored in [
            stale,
            unsolicited,
            event(6, other, None, [6; 16], offer.clone()),
            event(7, peer, Some(peer), [7; 16], offer.clone()),
        ] {
            assert!(node.redial(&ignored, true).is_none());
            assert_eq!(node.call_id(), Some(old));
        }

        node.on_call_event(&event(9, peer, None, old, CallAction::Accept));
        node.on_call_event(&event(8, peer, None, old, CallAction::End));
        let (tx, mut rx) = mpsc::channel(8);
        let new = event(11, peer, None, [11; 16], offer);
        node.forward_event(new.clone(), &tx).await;
        assert_eq!(node.call_id(), Some(old), "delayed End undid the rejoin");
        assert!(rx.try_recv().is_err(), "must wait for a confirmed End");
        let end = event(10, peer, None, old, CallAction::End);
        node.forward_event(end.clone(), &tx).await;
        assert_eq!(rx.recv().await, Some(end));
        assert_eq!(
            timeout(Duration::from_secs(1), rx.recv()).await.unwrap(),
            Some(new)
        );
        assert!(rx.try_recv().is_err());
        assert!(node.call_id().is_none());
        node.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn answering_peer_can_connect_before_accept_is_delivered() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let (a, rx1) = Node::open(dirs[0].path(), "a", &crate::Opts::default())
            .await
            .unwrap();
        let (b, rx2) = Node::open(dirs[1].path(), "b", &crate::Opts::default())
            .await
            .unwrap();
        let (caller, answer, mut rx) = if a.device_id() < b.device_id() {
            (a, b, rx2)
        } else {
            (b, a, rx1)
        };
        caller.create_space().unwrap();
        answer.join(&caller.invite().await.unwrap()).await.unwrap();
        let (id, _) = caller.call_offer(&None, false).unwrap();
        timeout(Duration::from_secs(10), async {
            while !matches!(rx.recv().await.unwrap().body, EventBody::Call { .. }) {}
            // Join locally without forwarding the Accept event to the caller.
            answer.enter_call(id, None, &CallAction::Accept).unwrap();
            let mut incoming = caller.call_frames();
            loop {
                answer.call_send_if(id, AUDIO, b"voice").unwrap();
                if let Ok(Some(f)) = timeout(Duration::from_millis(60), incoming.recv()).await {
                    assert_eq!(f.data, b"voice");
                    break;
                }
            }
        })
        .await
        .unwrap();
        caller.call_end().unwrap();
        answer.call_end().unwrap();
        caller.close().await;
        answer.close().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnects_a_lost_channel_but_stops_dialling_after_end() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let (a, _ra) = Node::open(dirs[0].path(), "a", &crate::Opts::default())
            .await
            .unwrap();
        let (b, mut rb) = Node::open(dirs[1].path(), "b", &crate::Opts::default())
            .await
            .unwrap();
        a.create_space().unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        let (id, _) = a.call_offer(&None, false).unwrap();
        timeout(Duration::from_secs(10), async {
            while !matches!(rb.recv().await.unwrap().body, EventBody::Call { .. }) {}
        })
        .await
        .unwrap();
        b.call_accept(id).unwrap();
        let (dialer, other) = if a.device_id() < b.device_id() {
            (&a, &b)
        } else {
            (&b, &a)
        };
        let peer = other.net.id();
        let link = || {
            dialer
                .call
                .lock()
                .unwrap()
                .as_ref()?
                .conns
                .get(&peer)
                .map(|(c, ..)| c.clone())
        };
        timeout(Duration::from_secs(10), async {
            while link().is_none() {
                sleep(Duration::from_millis(20)).await;
            }
            let conn = link().unwrap();
            conn.close(0u32.into(), b"test path outage");
            let mut frames = other.call_frames();
            loop {
                dialer.call_send(AUDIO, b"back").unwrap();
                if let Ok(Some(f)) = timeout(Duration::from_millis(50), frames.recv()).await {
                    assert_eq!(f.data, b"back");
                    assert_ne!(link().unwrap().stable_id(), conn.stable_id());
                    break;
                }
            }
            // Simulate the original dialer losing its network task as well.
            // Only the endpoint that received the first path can recover it.
            let previous = link().unwrap();
            dialer
                .call
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .dialers
                .remove(&peer)
                .unwrap()
                .abort();
            previous.close(0u32.into(), b"incoming path outage");
            let mut receive = dialer.call_frames();
            loop {
                other.call_send_if(id, AUDIO, b"reverse").unwrap();
                if let Ok(Some(f)) = timeout(Duration::from_millis(50), receive.recv()).await {
                    assert_eq!(f.data, b"reverse");
                    assert_ne!(link().unwrap().stable_id(), previous.stable_id());
                    break;
                }
            }
            other.call_end().unwrap();
            while dialer.call_peer_state(id) != Some(CallPeerState::Left) {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(link().is_none());
        assert!(
            !dialer
                .call
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .dialers
                .contains_key(&peer)
        );
        dialer.call_end().unwrap();
        a.close().await;
        b.close().await;
    }

    #[tokio::test]
    async fn solo_call_expires_and_records_end() {
        let dir = tempfile::tempdir().unwrap();
        let (node, _events) = Node::open(dir.path(), "test", &crate::Opts::default())
            .await
            .unwrap();
        node.create_space().unwrap();
        let (id, _) = node.call_offer(&None, false).unwrap();
        assert!(node.call_peer_state(id) == Some(CallPeerState::Waiting));
        node.call.lock().unwrap().as_mut().unwrap().solo_since = Some(Instant::now() - SOLO_LIMIT);
        timeout(Duration::from_secs(5), async {
            while !node.call_members(id).unwrap().is_empty() {
                sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(node.call_session().is_none());
        node.close().await;
    }

    #[tokio::test]
    async fn epoch_switch_keeps_old_key_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let (node, _events) = Node::open(dir.path(), "test", &crate::Opts::default())
            .await
            .unwrap();
        node.create_space().unwrap();
        node.call_offer(&None, false).unwrap();
        let me = node.device_id();
        {
            let mut g = node.call.lock().unwrap();
            let c = g.as_mut().unwrap();
            assert!(c.rotate);
            let old = frame_key(&c.secret, &me);
            c.set_secret([7; 32], &me);
            assert_eq!(c.key, frame_key(&[7; 32], &me));
            assert_eq!(c.keys_for(&me), vec![c.key, old]);
            c.prev.as_mut().unwrap().1 = Instant::now();
            assert_eq!(c.keys_for(&me), vec![c.key]);
        }
        node.close().await;
    }
}
