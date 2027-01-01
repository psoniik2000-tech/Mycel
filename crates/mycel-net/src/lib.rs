//! iroh transport (DESIGN.md §6.1 T1–T2, §14.3): Envelopes over ALPN `mycel/sync/1`.

use anyhow::{Result, ensure};
use iroh::endpoint::presets;
use iroh::{Endpoint, RelayConfig, RelayMap, RelayMode, TransportAddr, Watcher};
use mycel_proto::SyncMsg;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

pub use iroh::endpoint::{Connection, SendStream};
pub use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};
pub use iroh_tickets::endpoint::EndpointTicket;

pub const ALPN: &[u8] = b"mycel/sync/1";
pub const JOIN_ALPN: &[u8] = b"mycel/join/1";
pub const BLOBS_ALPN: &[u8] = b"mycel/blobs/1";
/// Call media (§9): audio as QUIC datagrams, video one uni stream per frame.
pub const CALL_ALPN: &[u8] = b"mycel/call/1";
pub const CALL_STATUS_ALPN: &[u8] = b"mycel/call-status/1";
/// Username directory on a main server (DESIGN.md §4.6).
pub const DIR_ALPN: &[u8] = b"mycel/dir/1";
pub const MAX_MSG: usize = 16 << 20;
/// How long a cached connection gets to acknowledge a message before it is replaced.
const ACK_TIMEOUT: Duration = Duration::from_secs(5);
/// No home relay this long (our relays down: anchor PC off, server gone) → the fallback relays come back.
const NO_RELAY_FOR: Duration = Duration::from_secs(15);
/// While on the fallback relays, our relays are probed this often; one answering → back to them.
const PROBE_EVERY: Duration = Duration::from_secs(30);

/// Incoming sync messages with the authenticated sender.
pub type Inbox = mpsc::Receiver<(EndpointId, SyncMsg)>;
/// Incoming join requests: (sender, request bytes, reply). Dropping the reply refuses.
pub type JoinInbox = mpsc::Receiver<(EndpointId, Vec<u8>, oneshot::Sender<Vec<u8>>)>;
/// Incoming `mycel/blobs/1`, `mycel/call/1` and `mycel/dir/1` connections; the owner checks membership and serves them.
pub type ConnInbox = mpsc::Receiver<Connection>;

type Dial = tokio::sync::OnceCell<Result<Connection, Arc<iroh::endpoint::ConnectError>>>;

#[derive(Default)]
struct FailedProbe {
    attempts: u8,
    next: Option<std::time::Instant>,
}
impl FailedProbe {
    fn failed(&mut self, now: std::time::Instant) {
        // Keep the initial recovery fast. A long-offline device should not
        // trigger a new QUIC handshake every five minutes all day.
        let delay = [65, 130, 260, 300, 600, 900][self.attempts.min(5) as usize];
        self.next = Some(now + Duration::from_secs(delay));
        self.attempts = self.attempts.saturating_add(1);
    }
}

struct Seen {
    at: u64,
    disconnected: Option<std::time::Instant>,
}

#[derive(Clone)]
pub struct Net {
    ep: Endpoint,
    conns: Arc<Mutex<HashMap<EndpointId, Connection>>>,
    dials: Arc<Mutex<HashMap<EndpointId, Arc<Dial>>>>,
    offline: Arc<Mutex<HashMap<EndpointId, FailedProbe>>>,
    /// Unix ms of the last message received from each peer.
    seen: Arc<Mutex<HashMap<EndpointId, Seen>>>,
    tx: mpsc::Sender<(EndpointId, SyncMsg)>,
    /// Our relays: every dial also tries them, so peers whose stored address names a dead relay
    /// (n0 blocked) are still found on the relay we share.
    relays: Arc<Mutex<Vec<RelayUrl>>>,
    /// Relays used only while none of ours is reachable (the public n0 ones when `n0` is on).
    fallback: Arc<Mutex<Vec<RelayUrl>>>,
    fallback_on: Arc<AtomicBool>,
    /// Gets the peer of every cached sync connection that closed (`on_lost`).
    lost: Arc<Mutex<Option<mpsc::UnboundedSender<EndpointId>>>>,
    /// Bytes of sync messages written (`bytes_sent`).
    sent: Arc<AtomicU64>,
    /// Last failed dial or send: (unix ms, error), for Settings → Связь.
    last_err: Arc<Mutex<Option<(u64, String)>>>,
}

impl Net {
    /// Relays are our anchors' iroh-relay URLs (§6.1 T2); more can be added with `add_relay`.
    /// `n0 = true` also uses the public n0 relays and address lookup (last resort). `port = 0`: any free port.
    pub async fn bind(
        key: SecretKey,
        port: u16,
        relays: &[String],
        n0: bool,
    ) -> Result<(Self, Inbox, JoinInbox, ConnInbox)> {
        let mut b = if n0 {
            Endpoint::builder(presets::N0)
        } else {
            Endpoint::builder(presets::Minimal).relay_mode(RelayMode::Custom(RelayMap::empty()))
        };
        b = b.ca_tls_config(relay_certs()).secret_key(key).alpns(vec![
            ALPN.to_vec(),
            JOIN_ALPN.to_vec(),
            BLOBS_ALPN.to_vec(),
            CALL_ALPN.to_vec(),
            CALL_STATUS_ALPN.to_vec(),
            DIR_ALPN.to_vec(),
        ]);
        if port != 0 {
            b = b
                .clear_ip_transports()
                .bind_addr(SocketAddr::from(([0, 0, 0, 0], port)))?;
        }
        let ep = b.bind().await?;
        // LAN peers found over mDNS (DESIGN.md §6.2): direct Wi-Fi path without internet or relay.
        // Best effort: no multicast (locked-down Wi-Fi) just means no LAN discovery.
        match iroh_mdns_address_lookup::MdnsAddressLookup::builder()
            .service_name("mycel")
            .build(ep.id())
        {
            Ok(mdns) => ep.address_lookup()?.add(mdns),
            Err(e) => eprintln!("mycel: mDNS off: {e}"),
        }
        let (tx, rx) = mpsc::channel(256);
        let (jtx, jrx) = mpsc::channel(16);
        let (btx, brx) = mpsc::channel(16);
        let net = Self {
            ep,
            conns: Default::default(),
            dials: Default::default(),
            offline: Default::default(),
            seen: Default::default(),
            tx,
            relays: Default::default(),
            fallback: Arc::new(Mutex::new(if n0 {
                RelayMode::Default.relay_map().urls()
            } else {
                vec![]
            })),
            fallback_on: Arc::new(AtomicBool::new(n0)),
            lost: Default::default(),
            sent: Default::default(),
            last_err: Default::default(),
        };
        let n = net.clone();
        tokio::spawn(async move {
            while let Some(incoming) = n.ep.accept().await {
                let Ok(conn) = incoming.await else { continue };
                if conn.alpn() == JOIN_ALPN {
                    tokio::spawn(serve_join(conn, jtx.clone()));
                } else if [BLOBS_ALPN, CALL_ALPN, CALL_STATUS_ALPN, DIR_ALPN].contains(&conn.alpn())
                {
                    let _ = btx.send(conn).await;
                } else {
                    n.track(conn);
                }
            }
        });
        for r in relays {
            net.add_relay(r).await?;
        }
        tokio::spawn(net.clone().watch_relays());
        Ok((net, rx, jrx, brx))
    }

    /// Without this, a space whose relays are all down (anchor PC off) leaves us on no relay at
    /// all: brings the fallback relays back after `NO_RELAY_FOR`, drops them again once one of
    /// ours answers.
    async fn watch_relays(self) {
        let mut down_since: Option<tokio::time::Instant> = None;
        let mut probed = tokio::time::Instant::now();
        let (mut tls_down, mut tls_probed) = (None, None::<tokio::time::Instant>);
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if self.ep.is_closed() {
                break;
            }
            // Plain path blocked: try our relays' HTTPS twins on 443 (an anchor may serve one).
            if self.relay_up() {
                tls_down = None;
            } else if tls_down
                .get_or_insert_with(tokio::time::Instant::now)
                .elapsed()
                >= NO_RELAY_FOR
                && tls_probed.is_none_or(|t| t.elapsed() >= PROBE_EVERY)
            {
                tls_probed = Some(tokio::time::Instant::now());
                let ours = self.relays.lock().unwrap().clone();
                for t in ours.iter().filter_map(tls_twin) {
                    if !ours.contains(&t) && answers(&t).await {
                        eprintln!("mycel: plain relay path blocked, trying {t}");
                        let _ = self.add_relay(t.as_str()).await;
                    }
                }
            }
            let fallback = self.fallback.lock().unwrap().clone();
            let ours = self.relays.lock().unwrap().clone();
            if fallback.is_empty() || ours.is_empty() {
                continue;
            }
            if !self.fallback_on.load(Ordering::Relaxed) {
                if self.relay_up() {
                    down_since = None;
                } else if down_since
                    .get_or_insert_with(tokio::time::Instant::now)
                    .elapsed()
                    >= NO_RELAY_FOR
                {
                    eprintln!("mycel: no relay of ours is reachable, using the fallback ones");
                    for u in fallback.iter().filter(|u| !ours.contains(u)) {
                        let cfg = Arc::new(RelayConfig::new(u.clone(), None));
                        self.ep.insert_relay(u.clone(), cfg).await;
                    }
                    self.fallback_on.store(true, Ordering::Relaxed);
                    down_since = None;
                    probed = tokio::time::Instant::now();
                }
            } else if probed.elapsed() >= PROBE_EVERY {
                probed = tokio::time::Instant::now();
                let mut any = false;
                for u in &ours {
                    any |= answers(u).await;
                }
                if any {
                    eprintln!("mycel: a relay of ours is back, leaving the fallback ones");
                    self.drop_fallback().await;
                }
            }
        }
    }

    /// Removes the fallback relays (not ours) from the relay map.
    async fn drop_fallback(&self) {
        let ours = self.relays.lock().unwrap().clone();
        let fallback = self.fallback.lock().unwrap().clone();
        for u in fallback.iter().filter(|u| !ours.contains(u)) {
            self.ep.remove_relay(u).await;
        }
        self.fallback_on.store(false, Ordering::Relaxed);
    }

    /// Tests: relays to fall back on instead of the n0 ones (not in the relay map until ours fail).
    #[doc(hidden)]
    pub fn set_fallback(&self, urls: Vec<RelayUrl>) {
        *self.fallback.lock().unwrap() = urls;
        self.fallback_on.store(false, Ordering::Relaxed);
    }

    /// Whether a home relay is connected right now.
    pub fn relay_up(&self) -> bool {
        self.ep
            .home_relay_status()
            .get()
            .iter()
            .any(|s| s.is_connected())
    }

    /// Peers whose cached sync connection closed come out of the returned receiver (replacing an
    /// older one), so the owner can reconnect and catch up at once, not on the next periodic sync.
    pub fn on_lost(&self) -> mpsc::UnboundedReceiver<EndpointId> {
        let (tx, rx) = mpsc::unbounded_channel();
        *self.lost.lock().unwrap() = Some(tx);
        rx
    }

    /// The OS network may have changed (resume from sleep, app back in the foreground):
    /// iroh re-checks its paths and relay now.
    pub async fn network_change(&self) {
        self.ep.network_change().await
    }

    /// Adds a relay to the relay map; the endpoint picks the best one as its home relay.
    /// Once a space has its own relay (an anchor or an added server), the public n0 relays
    /// are dropped, so every member meets there; n0 address lookup stays.
    pub async fn add_relay(&self, url: &str) -> Result<()> {
        let url: RelayUrl = url.parse()?;
        let cfg = Arc::new(RelayConfig::new(url.clone(), None));
        // n0's public relays (also the staging ones in the default backup list) are a fallback,
        // never a space relay: they must not win the home relay over the anchor.
        if url.host_str().is_some_and(|h| h.ends_with(".n0.iroh.link")) {
            self.fallback.lock().unwrap().push(url.clone());
            let ours = !self.relays.lock().unwrap().is_empty();
            if !ours || self.fallback_on.load(Ordering::Relaxed) {
                self.ep.insert_relay(url, cfg).await;
            }
            return Ok(());
        }
        self.relays.lock().unwrap().push(url.clone());
        self.ep.insert_relay(url, cfg).await;
        self.drop_fallback().await;
        Ok(())
    }

    fn reach(&self, to: EndpointAddr) -> EndpointAddr {
        let rs = self.relays.lock().unwrap().clone();
        to.with_addrs(rs.into_iter().map(TransportAddr::Relay))
    }

    pub fn id(&self) -> EndpointId {
        self.ep.id()
    }

    pub fn secret_key(&self) -> &SecretKey {
        self.ep.secret_key()
    }

    pub fn addr(&self) -> EndpointAddr {
        self.ep.addr()
    }

    /// Waits (up to 5 s) until a relay is connected, so `addr()` includes it.
    pub async fn online(&self) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), self.ep.online()).await;
    }

    /// Bytes of sync messages sent so far (retries counted again).
    pub fn bytes_sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed)
    }

    /// Received and sent QUIC bytes across all protocols, including closed connections.
    pub fn traffic(&self) -> (u64, u64) {
        let m = &self.ep.metrics().socket;
        (
            m.recv_data_ipv4.get() + m.recv_data_ipv6.get() + m.recv_data_relay.get(),
            m.send_ipv4.get() + m.send_ipv6.get() + m.send_relay.get(),
        )
    }

    /// One uni stream per message; the stream end is the frame boundary.
    pub async fn send(&self, to: EndpointAddr, msg: &SyncMsg) -> Result<()> {
        let bytes = postcard::to_allocvec(msg)?;
        ensure!(
            bytes.len() <= MAX_MSG,
            "sync message exceeds the stream limit"
        );
        self.sent.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        let cached = self.conns.lock().unwrap().get(&to.id).cloned();
        if let Some(conn) = cached {
            // A cached connection can be half-dead (phone switched network, VPN): the write
            // succeeds locally but never arrives. No ack in time → drop it and dial afresh.
            if let Ok(Ok(())) = tokio::time::timeout(ACK_TIMEOUT, write(&conn, &bytes)).await {
                return Ok(());
            }
            conn.close(0u32.into(), b"stale");
        }
        let res = async {
            let conn = self.sync_connection(to).await?;
            write(&conn, &bytes).await
        }
        .await;
        self.note(res)
    }

    /// Only periodic sync has a short probe budget. A simultaneous user send
    /// keeps waiting on the same dial and can take over if this future expires.
    pub async fn idle_sync(&self, to: EndpointAddr, messages: Vec<SyncMsg>) {
        let id = to.id;
        if self.defer_idle(id) {
            return;
        }
        let conn =
            match tokio::time::timeout(Duration::from_secs(3), self.sync_connection(to)).await {
                Ok(Ok(conn)) => conn,
                Ok(Err(_)) => return,
                Err(_) => {
                    let mut dials = self.dials.lock().unwrap();
                    if dials
                        .get(&id)
                        .is_some_and(|d| Arc::strong_count(d) == 1 && !d.initialized())
                    {
                        dials.remove(&id);
                        if !self.conns.lock().unwrap().contains_key(&id) {
                            self.offline
                                .lock()
                                .unwrap()
                                .entry(id)
                                .or_default()
                                .failed(std::time::Instant::now());
                        }
                    }
                    return;
                }
            };
        for msg in messages {
            let Ok(bytes) = postcard::to_allocvec(&msg) else {
                continue;
            };
            if bytes.len() > MAX_MSG {
                continue;
            }
            self.sent.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            if !matches!(
                tokio::time::timeout(ACK_TIMEOUT, write(&conn, &bytes)).await,
                Ok(Ok(()))
            ) {
                conn.close(0u32.into(), b"stale");
                break;
            }
        }
    }

    /// Simultaneous sends to a cold peer share one handshake, including its failure.
    async fn sync_connection(&self, to: EndpointAddr) -> Result<Connection> {
        let id = to.id;
        let dial = {
            let mut dials = self.dials.lock().unwrap();
            if let Some(existing) = self.conns.lock().unwrap().get(&id)
                && existing.close_reason().is_none()
            {
                return Ok(existing.clone());
            }
            dials.entry(id).or_default().clone()
        };
        let result = dial
            .get_or_init(|| async {
                self.ep
                    .connect(self.reach(to), ALPN)
                    .await
                    .map(|conn| self.track(conn))
                    .map_err(Arc::new)
            })
            .await;
        let mut dials = self.dials.lock().unwrap();
        if dials
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, &dial))
        {
            dials.remove(&id);
            if result.is_err() && !self.conns.lock().unwrap().contains_key(&id) {
                self.offline
                    .lock()
                    .unwrap()
                    .entry(id)
                    .or_default()
                    .failed(std::time::Instant::now());
            }
        }
        Ok(result.clone()?)
    }

    /// Back off only redundant background probes. A message, call, manual sync,
    /// network transition or inbound connection can still reach the peer immediately.
    pub fn defer_idle(&self, id: EndpointId) -> bool {
        self.offline
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|v| v.next)
            .is_some_and(|until| std::time::Instant::now() < until)
    }

    /// Keeps the error of a failed dial or send (`last_error`).
    fn note<T>(&self, res: Result<T>) -> Result<T> {
        if let Err(e) = &res {
            *self.last_err.lock().unwrap() = Some((now_ms(), format!("{e:#}")));
        }
        res
    }

    /// The last failed dial or send: (unix ms, error).
    pub fn last_error(&self) -> Option<(u64, String)> {
        self.last_err.lock().unwrap().clone()
    }

    /// Whether the fallback relays (n0) stand in for ours right now.
    pub fn on_fallback(&self) -> bool {
        self.fallback_on.load(Ordering::Relaxed) && !self.relays.lock().unwrap().is_empty()
    }

    /// Open sync connections: (direct, via a relay).
    pub fn link_counts(&self) -> (usize, usize) {
        let conns: Vec<_> = self.conns.lock().unwrap().values().cloned().collect();
        conns
            .iter()
            .filter(|c| c.close_reason().is_none())
            .fold((0, 0), |(d, r), c| {
                let relay = c
                    .paths()
                    .iter()
                    .find(|p| p.is_selected())
                    .is_some_and(|p| p.is_relay());
                if relay { (d, r + 1) } else { (d + 1, r) }
            })
    }

    /// Our addresses as seen from the internet (not LAN / loopback ones).
    pub fn public_addrs(&self) -> Vec<SocketAddr> {
        self.ep
            .addr()
            .ip_addrs()
            .filter(|a| is_public(a.ip()))
            .copied()
            .collect()
    }

    /// One request/response on `mycel/join/1`.
    pub async fn join(&self, to: EndpointAddr, req: &[u8]) -> Result<Vec<u8>> {
        let res = self.join_once(to, req).await;
        self.note(res)
    }

    async fn join_once(&self, to: EndpointAddr, req: &[u8]) -> Result<Vec<u8>> {
        let conn = self.ep.connect(self.reach(to), JOIN_ALPN).await?;
        let (mut s, mut r) = conn.open_bi().await?;
        s.write_all(req).await?;
        s.finish()?;
        let resp = r.read_to_end(MAX_MSG).await?;
        conn.close(0u32.into(), b"");
        Ok(resp)
    }

    /// A fresh connection on `alpn` (blobs: iroh-blobs requests run over it; calls).
    pub async fn connect(&self, to: EndpointAddr, alpn: &[u8]) -> Result<Connection> {
        let res = self.ep.connect(self.reach(to), alpn).await;
        self.note(res.map_err(Into::into))
    }

    pub async fn close(&self) {
        self.ep.close().await
    }

    pub fn is_closed(&self) -> bool {
        self.ep.is_closed()
    }

    /// Number of peers with an open sync connection.
    pub fn connected(&self) -> usize {
        let conns = self.conns.lock().unwrap();
        conns
            .values()
            .filter(|c| c.close_reason().is_none())
            .count()
    }

    /// Link to `peer`: `Some(true)` via a relay, `Some(false)` direct, `None` no open connection;
    /// and when (unix ms) we last received a message from it.
    pub fn link(&self, peer: EndpointId) -> (Option<bool>, Option<u64>) {
        let conn = self.conns.lock().unwrap().get(&peer).cloned();
        let link = conn.filter(|c| c.close_reason().is_none()).map(|c| {
            c.paths()
                .iter()
                .find(|p| p.is_selected())
                .is_some_and(|p| p.is_relay())
        });
        (link, self.seen.lock().unwrap().get(&peer).map(|s| s.at))
    }

    /// Only a live session can be in a short handover, never one restored from disk.
    pub fn reconnecting(&self, peer: EndpointId) -> bool {
        self.seen
            .lock()
            .unwrap()
            .get(&peer)
            .and_then(|s| s.disconnected)
            .is_some_and(|at| at.elapsed() < Duration::from_secs(8))
    }

    /// Caches the connection for replies and reads envelopes from it until it closes.
    fn track(&self, conn: Connection) -> Connection {
        let peer = conn.remote_id();
        let mut selected = conn.clone();
        {
            let mut conns = self.conns.lock().unwrap();
            if let Some(old) = conns.get(&peer)
                && old.close_reason().is_none()
            {
                // Crossed dials: both ends keep the smaller id's outgoing connection.
                // Give in-flight streams on the other one time to finish before stopping heartbeats.
                let keep_old = old.side() != conn.side()
                    && (old.side() == iroh::endpoint::Side::Client) == (self.id() < peer);
                let extra = if keep_old {
                    selected = old.clone();
                    conn.clone()
                } else {
                    old.clone()
                };
                tokio::spawn(async move {
                    tokio::time::sleep(ACK_TIMEOUT).await;
                    extra.close(0u32.into(), b"superseded");
                });
            }
            conns.insert(peer, selected.clone());
            self.offline.lock().unwrap().remove(&peer);
        }
        let (tx, seen) = (self.tx.clone(), self.seen.clone());
        let (conns, lost) = (self.conns.clone(), self.lost.clone());
        tokio::spawn(async move {
            while let Ok(mut rs) = conn.accept_uni().await {
                let Ok(bytes) = rs.read_to_end(MAX_MSG).await else {
                    continue;
                };
                seen.lock().unwrap().insert(
                    peer,
                    Seen {
                        at: now_ms(),
                        disconnected: None,
                    },
                );
                if let Ok(msg) = postcard::from_bytes::<SyncMsg>(&bytes)
                    && tx.send((peer, msg)).await.is_err()
                {
                    break;
                }
            }
            // Still the cached one (not replaced by a newer dial): the link to `peer` is gone.
            let mut cs = conns.lock().unwrap();
            if cs
                .get(&peer)
                .is_some_and(|c| c.stable_id() == conn.stable_id())
            {
                cs.remove(&peer);
                if let Some(s) = seen.lock().unwrap().get_mut(&peer) {
                    s.disconnected = Some(std::time::Instant::now());
                }
                if let Some(l) = &*lost.lock().unwrap() {
                    let _ = l.send(peer);
                }
            }
        });
        selected
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Not loopback, LAN, link-local or carrier-grade NAT.
fn is_public(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || (o[0] == 100 && (o[1] & 0xc0) == 64))
        }
        std::net::IpAddr::V6(v) => {
            let s = v.segments()[0];
            !(v.is_loopback()
                || v.is_unspecified()
                || (s & 0xfe00) == 0xfc00
                || (s & 0xffc0) == 0xfe80)
        }
    }
}

/// `http://host:port` → `https://host` (443): where an anchor serves the same relay over TLS.
fn tls_twin(url: &RelayUrl) -> Option<RelayUrl> {
    (url.scheme() == "http").then_some(())?;
    format!("https://{}", url.host_str()?).parse().ok()
}

/// Relay TLS: real certificates for named hosts, any certificate for an IP host (an anchor
/// without a domain serves a self-signed one on 443). Relayed traffic is end-to-end encrypted
/// by QUIC either way; TLS here only makes it look like HTTPS, and plain `http://` relays
/// have none at all.
fn relay_certs() -> iroh::tls::CaTlsConfig {
    use rustls::client::danger::ServerCertVerifier;
    iroh::tls::CaTlsConfig::custom_server_cert_verifier(Arc::new(|p| {
        let web = iroh::tls::CaTlsConfig::embedded().server_cert_verifier(p)?;
        Ok(Arc::new(RelayCerts(web)) as Arc<dyn ServerCertVerifier>)
    }))
}

#[derive(Debug)]
struct RelayCerts(Arc<dyn rustls::client::danger::ServerCertVerifier>);

impl rustls::client::danger::ServerCertVerifier for RelayCerts {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if matches!(server_name, rustls::pki_types::ServerName::IpAddress(_)) {
            return Ok(rustls::client::danger::ServerCertVerified::assertion());
        }
        self.0
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.0.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.supported_verify_schemes()
    }
}

/// The relay's host accepts a TCP connection within 3 s.
async fn answers(url: &RelayUrl) -> bool {
    let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
        return false;
    };
    let host = host.trim_end_matches('.').to_string();
    let dial = tokio::net::TcpStream::connect((host, port));
    matches!(
        tokio::time::timeout(Duration::from_secs(3), dial).await,
        Ok(Ok(_))
    )
}

async fn write(conn: &Connection, bytes: &[u8]) -> Result<()> {
    let mut s = conn.open_uni().await?;
    s.write_all(bytes).await?;
    s.finish()?;
    // Delivered only once the peer acknowledged all of it.
    ensure!(s.stopped().await?.is_none(), "peer stopped the sync stream");
    Ok(())
}

async fn serve_join(
    conn: Connection,
    jtx: mpsc::Sender<(EndpointId, Vec<u8>, oneshot::Sender<Vec<u8>>)>,
) -> Result<()> {
    let (mut s, mut r) = conn.accept_bi().await?;
    let req = r.read_to_end(64 << 10).await?;
    let (tx, rx) = oneshot::channel();
    jtx.send((conn.remote_id(), req, tx)).await?;
    s.write_all(&rx.await?).await?;
    s.finish()?;
    conn.closed().await;
    Ok(())
}

#[test]
fn failed_probes_back_off_and_remain_bounded() {
    let now = std::time::Instant::now();
    let mut probe = FailedProbe::default();
    for seconds in [65, 130, 260, 300, 600, 900, 900] {
        probe.failed(now);
        assert_eq!(probe.next, Some(now + Duration::from_secs(seconds)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn offline_idle_probe_stops_and_recovers_on_inbound() {
        let mut cfg = iroh_relay::server::ServerConfig::default();
        cfg.relay = Some(iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0)));
        let relay = iroh_relay::server::Server::spawn(cfg).await.unwrap();
        let urls = [format!("http://{}", relay.http_addr().unwrap())];
        let (a, mut rx, ..) = Net::bind(SecretKey::generate(), 0, &urls, false)
            .await
            .unwrap();
        let (baseline, _rx, ..) = Net::bind(SecretKey::generate(), 0, &urls, false)
            .await
            .unwrap();
        tokio::join!(a.online(), baseline.online());
        let key = SecretKey::generate();
        let addr = EndpointAddr::new(key.public()).with_relay_url(urls[0].parse().unwrap());
        let before = a.traffic().1;
        let old = baseline.traffic().1;
        let msg = SyncMsg::Digest([1; 32]);
        let _ = tokio::join!(
            tokio::time::timeout(Duration::from_secs(15), baseline.send(addr.clone(), &msg)),
            a.idle_sync(addr.clone(), vec![msg.clone()])
        );
        assert!(a.defer_idle(addr.id));
        assert!(a.dials.lock().unwrap().is_empty());
        let (sent, previous) = (a.traffic().1 - before, baseline.traffic().1 - old);
        eprintln!("offline 15s previous={previous} idle={sent}");
        let dials = a.ep.metrics().socket.num_conns_opened.get();
        a.idle_sync(addr.clone(), vec![msg.clone()]).await;
        assert_eq!(a.ep.metrics().socket.num_conns_opened.get(), dials);
        let (b, mut reply, ..) = Net::bind(key, 0, &urls, false).await.unwrap();
        b.online().await;
        b.send(a.addr(), &msg).await.unwrap();
        assert!(rx.recv().await.is_some());
        assert!(!a.defer_idle(addr.id));
        a.idle_sync(addr, vec![msg]).await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), reply.recv())
                .await
                .unwrap()
                .is_some()
        );
        tokio::join!(a.close(), b.close(), baseline.close());
    }

    #[tokio::test]
    async fn concurrent_messages_share_one_dial_and_count_actual_traffic() {
        let mut cfg = iroh_relay::server::ServerConfig::default();
        cfg.relay = Some(iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0)));
        let relay = iroh_relay::server::Server::spawn(cfg).await.unwrap();
        let urls = [format!("http://{}", relay.http_addr().unwrap())];
        let (a, _rx, ..) = Net::bind(SecretKey::generate(), 0, &urls, false)
            .await
            .unwrap();
        let (b, mut rx, ..) = Net::bind(SecretKey::generate(), 0, &urls, false)
            .await
            .unwrap();
        tokio::join!(a.online(), b.online());
        let before = a.traffic();
        let mut sends = tokio::task::JoinSet::new();
        for i in 0..16 {
            let (net, addr) = (a.clone(), b.addr());
            sends.spawn(async move { net.send(addr, &SyncMsg::Digest([i; 32])).await.unwrap() });
        }
        let mut received = vec![];
        tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(done) = sends.join_next().await {
                done.unwrap();
                let Some((_, SyncMsg::Digest(hash))) = rx.recv().await else {
                    panic!()
                };
                received.push(hash[0]);
            }
        })
        .await
        .unwrap();
        received.sort_unstable();
        assert_eq!(received, (0..16).collect::<Vec<_>>());
        assert_eq!(a.ep.metrics().socket.num_conns_opened.get(), 1);
        assert_eq!(b.ep.metrics().socket.num_conns_opened.get(), 1);
        let (rx, tx) = a.traffic();
        assert!(rx > before.0 && tx >= before.1 + 16 * 32);
        assert!(b.traffic().0 >= 16 * 32);
        assert!(!b.reconnecting(a.id()));
        let mut lost = b.on_lost();
        a.close().await;
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(8), lost.recv())
                .await
                .unwrap(),
            Some(a.id())
        );
        assert!(b.reconnecting(a.id()));
        b.seen
            .lock()
            .unwrap()
            .get_mut(&a.id())
            .unwrap()
            .disconnected = Some(std::time::Instant::now() - Duration::from_secs(9));
        assert!(!b.reconnecting(a.id()));
        b.close().await;
    }

    #[test]
    fn tls_twin() {
        let t = |u: &str| super::tls_twin(&u.parse().unwrap()).map(|u| u.to_string());
        assert_eq!(
            t("http://1.2.3.4:3340").as_deref(),
            Some("https://1.2.3.4/")
        );
        assert_eq!(t("https://relay.example.com"), None);
    }

    #[test]
    fn public_ips() {
        for (ip, public) in [
            ("8.8.8.8", true),
            ("192.168.1.5", false),
            ("10.0.0.1", false),
            ("100.64.1.1", false),
            ("100.128.0.1", true),
            ("2a00:1450::1", true),
            ("fd00::1", false),
            ("fe80::1", false),
        ] {
            assert_eq!(super::is_public(ip.parse().unwrap()), public, "{ip}");
        }
    }
}
