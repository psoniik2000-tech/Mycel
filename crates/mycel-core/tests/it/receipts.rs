use mycel_core::mycel_proto::EventBody;
use mycel_core::{Node, Opts};
use std::time::Duration;

/// Only the latest receipt per member and kind stays: stored receipts don't grow with messages,
/// and ✓✓ / unread still work.
#[tokio::test(flavor = "multi_thread")]
async fn receipts_stay_compact() {
    let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
    let (a, _rx_a) = Node::open(dirs[0].path(), "pa", &Opts::default())
        .await
        .unwrap();
    let (b, mut rx_b) = Node::open(dirs[1].path(), "pb", &Opts::default())
        .await
        .unwrap();
    a.create_space().unwrap();
    b.join(&a.invite().await.unwrap()).await.unwrap();

    const N: usize = 30;
    for i in 0..N {
        a.send_text(&None, &format!("message {i}"), None).unwrap();
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(10), rx_b.recv())
                .await
                .expect("timeout")
                .expect("closed");
            if matches!(ev.body, EventBody::Text { .. }) {
                break;
            }
        }
        b.mark_read(&None).unwrap();
    }
    let receipts = |n: &Node| {
        n.history(&None)
            .unwrap()
            .iter()
            .filter(|e| matches!(e.body, EventBody::Receipt { .. }))
            .count()
    };
    for _ in 0..100 {
        let read = a.statuses(&None).unwrap().iter().all(|(_, s)| *s == 2);
        if read && receipts(&a) <= 2 && receipts(&b) <= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // B sent ~2N receipts (Delivered and Read); one of each kind is left on both sides.
    assert!(receipts(&a) <= 2, "A keeps {} receipts", receipts(&a));
    assert!(receipts(&b) <= 2, "B keeps {} receipts", receipts(&b));
    let st = a.statuses(&None).unwrap();
    assert_eq!(st.len(), N);
    assert!(st.iter().all(|(_, s)| *s == 2), "{st:?}");
    assert!(b.unread(&None).unwrap().is_empty());

    // Their envelopes went too: about one per message is stored, not three.
    a.close().await;
    let envs = mycel_store::Store::open(dirs[0].path(), "pa")
        .unwrap()
        .envelopes()
        .unwrap()
        .len();
    assert!(envs < N + 15, "A keeps {envs} envelopes");
}
