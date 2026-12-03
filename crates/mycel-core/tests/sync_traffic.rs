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
