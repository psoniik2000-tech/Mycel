//! Settings follow the account: changed on one device, they reach its other devices (the later
//! change wins) and nobody else.
use mycel_core::{Node, Opts, Who};
use std::time::Duration;

async fn until(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("not reached: {what}");
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_reach_our_other_device_only() {
    let url = "http://127.0.0.1:34884";
    let data = tempfile::tempdir().unwrap();
    let _server = mycel_core::spawn_anchor(url, data.path()).await.unwrap();
    let opts = Opts {
        extra_relays: vec![url.into()],
        mailbox: Some(url.into()),
        ..Default::default()
    };
    let dirs: Vec<_> = (0..3).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut nodes = vec![];
    for (i, d) in dirs.iter().enumerate() {
        nodes.push(
            Node::open(d.path(), &format!("p{i}"), &opts)
                .await
                .unwrap()
                .0,
        );
    }
    let (a, a2, b) = (&nodes[0], &nodes[1], &nodes[2]);
    a.create_space().unwrap();
    a.set_profile("Аня", "", 1).unwrap();
    b.create_space().unwrap();
    a2.join(&a.device_invite().await.unwrap()).await.unwrap();
    until("linked", || a.devices() == [a.device_id(), a2.device_id()]).await;

    let mut p = a.privacy();
    p.last_seen = Who::Nobody;
    a.set_privacy(p).unwrap();
    a.set_setting("muted", b"chat1".to_vec()).unwrap();
    until("privacy at a2", || a2.privacy().last_seen == Who::Nobody).await;
    until("muted at a2", || {
        a2.setting("muted").as_deref() == Some(b"chat1")
    })
    .await;

    // A later change on the other device wins everywhere.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let mut p = a2.privacy();
    p.last_seen = Who::Contacts;
    a2.set_privacy(p).unwrap();
    until("privacy back at a", || {
        a.privacy().last_seen == Who::Contacts
    })
    .await;

    // A stranger's device (here: another account in the same space) sees nothing.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(b.privacy(), Default::default());
    assert!(b.setting("muted").is_none());
}
