use mycel_core::{Node, Opts};
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn closed_nodes_release_their_inbox_and_encrypted_state() {
    let root = tempfile::tempdir().unwrap();
    let mut retired = Vec::new();
    let mut account = None;
    for _ in 0..4 {
        let (node, mut events) = Node::open(root.path(), "test-fixture", &Opts::default())
            .await
            .unwrap();
        if account.is_none() {
            node.create_space().unwrap();
            account = Some(node.account());
        }
        assert_eq!(Some(node.account()), account);
        node.close().await;
        retired.push(Arc::downgrade(&node));
        drop(node);
        // Holding the receiver without reading from it must not hold the Node.
        let _ = tokio::time::timeout(Duration::from_millis(150), events.recv()).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while retired.iter().any(|n| n.strong_count() != 0) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let remaining: Vec<_> = retired.iter().map(|n| n.strong_count()).collect();
    assert_eq!(remaining, [0; 4], "closed Node instances still held alive");
}
