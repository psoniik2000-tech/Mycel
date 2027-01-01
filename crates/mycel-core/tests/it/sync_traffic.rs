use mycel_core::mycel_proto::EventBody;
use mycel_core::{Node, Opts};
use std::time::Duration;

/// A resync with nothing new sends a digest, not every event id: its size doesn't grow with history.
#[tokio::test(flavor = "multi_thread")]
async fn idle_resync_is_small() {
    let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
    let (a, _rx_a) = Node::open(dirs[0].path(), "pa", &Opts::default())
        .await
        .unwrap();
    let (b, mut rx_b) = Node::open(dirs[1].path(), "pb", &Opts::default())
        .await
        .unwrap();
    a.create_space().unwrap();
    b.join(&a.invite().await.unwrap()).await.unwrap();

    const N: usize = 200;
    for i in 0..N {
        a.send_text(&None, &format!("message {i}"), None).unwrap();
    }
    let mut got = 0;
    while got < N {
        let ev = tokio::time::timeout(Duration::from_secs(30), rx_b.recv())
            .await
            .expect("timeout")
            .expect("closed");
        if matches!(ev.body, EventBody::Text { .. }) {
            got += 1;
        }
    }
    // Receipts trickle in and a debug build works through its inbox slowly; each side also first
    // learns the other speaks Digest. Once settled, a resync must be small.
    let mut sent = u64::MAX;
    for _ in 0..30 {
        let before = a.bytes_sent() + b.bytes_sent();
        a.sync_now().await;
        b.sync_now().await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        sent = a.bytes_sent() + b.bytes_sent() - before;
        if sent < 4_000 {
            break;
        }
    }
    // A full `Have` alone would be > 2 * N * 32 bytes (texts plus receipts).
    assert!(sent < 4_000, "idle resync sent {sent} bytes");
    eprintln!("idle resync: {sent} bytes");
}

/// Include QUIC traffic when a group member is offline. The payload-only check
/// above cannot catch reconnect loops or a second set of heartbeat connections.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[ignore = "observes an entire minute of idle traffic with real loopback sockets"]
async fn idle_group_with_disconnected_peers() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _rx) = Node::open(&dir.path().join("a"), "local", &Opts::default())
        .await
        .unwrap();
    a.create_space().unwrap();
    let mut peers = vec![];
    for i in 0..4 {
        let (b, rx) = Node::open(&dir.path().join(i.to_string()), "local", &Opts::default())
            .await
            .unwrap();
        b.join(&a.invite().await.unwrap()).await.unwrap();
        peers.push((b, rx));
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    for (peer, _) in peers.iter().skip(1) {
        peer.close().await;
    }
    a.set_active(true);
    a.sync_now().await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    let before = a.net_info();
    let payload = a.bytes_sent();
    tokio::time::sleep(Duration::from_secs(65)).await;
    let after = a.net_info();
    let sent = after.sent_bytes - before.sent_bytes;
    eprintln!(
        "idle 65s: quic_tx={sent} quic_rx={} app_attempted={} direct={} relayed={}",
        after.received_bytes - before.received_bytes,
        a.bytes_sent() - payload,
        after.direct,
        after.relayed
    );
    assert_eq!(after.call_bytes, [0; 4]);
    assert!(
        sent < 1024 * 1024,
        "idle QUIC usage unexpectedly high: {sent}"
    );
    // The first window includes force-sync and the lost-link reconnect. Check
    // steady-state separately so that a permanent retry loop cannot pass.
    tokio::time::sleep(Duration::from_secs(65)).await;
    let steady = a.net_info();
    let delta = steady.sent_bytes - after.sent_bytes;
    eprintln!(
        "steady 65s: quic_tx={delta} quic_rx={}",
        steady.received_bytes - after.received_bytes
    );
    assert!(delta < 64 * 1024, "persistent idle retries: {delta} bytes");
    peers[0].0.close().await;
    a.close().await;
}
