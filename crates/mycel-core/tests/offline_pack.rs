//! Offline packet (§6, T7): a message goes from A to B as a file, with no network between them.
use mycel_core::mycel_proto::EventBody;
use mycel_core::{Node, Opts};
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread")]
async fn message_by_file() {
    let dirs: Vec<_> = (0..2).map(|_| tempfile::tempdir().unwrap()).collect();
    let opts = Opts::default();
    let (a, _) = Node::open(dirs[0].path(), "pa", &opts).await.unwrap();
    let (b, _) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
    a.create_space().unwrap();
    b.join(&a.contact_invite().await.unwrap()).await.unwrap();
    let (ka, kb) = (Some(a.device_id()), Some(b.device_id()));
    b.close().await;
    drop(b);

    a.send_text(&kb, "флешкой", None).unwrap();
    let pack = a.export_pack().unwrap();
    a.close().await;
    drop(a);

    let (b, _) = Node::open(dirs[1].path(), "pb", &opts).await.unwrap();
    let has = || {
        b.history(&ka)
            .unwrap()
            .iter()
            .any(|e| matches!(e.body.msg(), EventBody::Text { text, .. } if text == "флешкой"))
    };
    assert!(!has());
    assert!(b.import_pack(b"junk").await.is_err());
    assert!(b.import_pack(&pack).await.unwrap() > 0);
    let end = Instant::now() + Duration::from_secs(30);
    while !has() {
        assert!(Instant::now() < end, "not imported");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Twice is harmless.
    b.import_pack(&pack).await.unwrap();
    b.close().await;
}
