use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use mycel_core::{Node, Opts, mycel_proto::EventBody};
use std::time::Duration;

async fn local_relay() -> (Server, Opts) {
    // Restricted CI networks don't enumerate local IPs for peer tickets.
    // Use a private ephemeral loopback only, never a public n0 relay.
    let mut cfg = ServerConfig::default();
    cfg.relay = Some(RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = Server::spawn(cfg).await.unwrap();
    let url = format!("http://{}", relay.http_addr().unwrap());
    (
        relay,
        Opts {
            n0: false,
            extra_relays: vec![url],
            ..Default::default()
        },
    )
}

fn sample() -> Vec<u8> {
    // Canonical opaque 160 x 160 WebP fixture, generated from flat color.
    use data_encoding::BASE64;
    BASE64
        .decode(include_str!("profile_photo.txt").trim().as_bytes())
        .unwrap()
}

async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(16), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn avatar_sync_reopen_remove_and_unrelated_space() {
    let root = tempfile::tempdir().unwrap();
    let (_relay, opts) = local_relay().await;
    let (a, _ae) = Node::open(&root.path().join("alpha"), "synthetic-a", &opts)
        .await
        .unwrap();
    let (b, _be) = Node::open(&root.path().join("beta"), "synthetic-b", &opts)
        .await
        .unwrap();
    let (isolated, _ie) = Node::open(&root.path().join("other"), "synthetic-c", &opts)
        .await
        .unwrap();
    a.create_space().unwrap();
    isolated.create_space().unwrap();
    b.join(&a.invite().await.unwrap()).await.unwrap();
    let id = a.account();
    let bytes = sample();
    a.set_profile("Fixture Alpha", "A", 0).unwrap();
    a.set_profile_photo(Some(bytes.clone())).unwrap();
    let stamp = a.profile_photo_revision(&id).unwrap().unwrap();
    until(|| b.profile_photo_revision(&id).unwrap().as_deref() == Some(&stamp)).await;
    assert_eq!(b.profile_photo_bytes(&id, &stamp).unwrap(), Some(bytes));
    assert!(isolated.profile_photo_revision(&id).unwrap().is_none());
    assert_eq!(&b.profiles().unwrap()[&id].1, "A");
    assert!(
        !b.history(&None)
            .unwrap()
            .iter()
            .any(|m| matches!(m.body, EventBody::Text { .. }))
    );
    a.send_text(&None, "ordinary message after the photo", None)
        .unwrap();
    until(|| b.history(&None).unwrap().iter().any(|e| matches!(&e.body, EventBody::Text { text, .. } if text == "ordinary message after the photo"))).await;
    b.close().await;
    drop(b);
    let (b, _be) = Node::open(&root.path().join("beta"), "synthetic-b", &opts)
        .await
        .unwrap();
    assert_eq!(
        b.profile_photo_revision(&id).unwrap().as_deref(),
        Some(stamp.as_str())
    );
    a.set_profile_photo(None).unwrap();
    until(|| b.profile_photo_revision(&id).unwrap().is_none()).await;
    assert!(b.profile_photo_bytes(&id, &stamp).unwrap().is_none());
    a.close().await;
    b.close().await;
    isolated.close().await;
}

#[tokio::test]
async fn avatar_received_after_link_does_not_break_existing_profile() {
    let root = tempfile::tempdir().unwrap();
    let (_relay, opts) = local_relay().await;
    let (a, _ae) = Node::open(&root.path().join("alpha"), "synthetic-a", &opts)
        .await
        .unwrap();
    a.create_space().unwrap();
    a.set_profile("Fixture Alpha", "A", 3).unwrap();
    a.set_profile_photo(Some(sample())).unwrap();
    let root_id = a.account();
    let expect = a.profile_photo_revision(&root_id).unwrap().unwrap();
    let (linked, _rx) = Node::open(&root.path().join("linked"), "synthetic-linked", &opts)
        .await
        .unwrap();
    linked
        .join(&a.device_invite().await.unwrap())
        .await
        .unwrap();
    assert_eq!(linked.account(), root_id);
    until(|| linked.profile_photo_revision(&root_id).unwrap().as_deref() == Some(&expect)).await;
    assert_eq!(linked.profiles().unwrap()[&root_id].0, "Fixture Alpha");
    linked.set_profile_photo(None).unwrap();
    until(|| a.profile_photo_revision(&root_id).unwrap().is_none()).await;
    a.close().await;
    linked.close().await;
}
