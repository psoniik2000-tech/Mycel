use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use mycel_core::{Node, Opts};
use std::{sync::Arc, time::Duration};
async fn until(label: &str, f: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(12), async {
        while !f() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect(label);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connected_appearance_writer_can_run_on_a_plain_host_thread() {
    let mut relay_config = ServerConfig::default();
    relay_config.relay = Some(RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = Server::spawn(relay_config).await.unwrap();
    let opts = Opts {
        extra_relays: vec![format!("http://{}", relay.http_addr().unwrap())],
        ..Default::default()
    };
    let root = tempfile::tempdir().unwrap();
    let (node, _rx) = Node::open(&root.path().join("host"), "fixture-host", &opts)
        .await
        .unwrap();
    node.create_space().unwrap();
    let (peer, _px) = Node::open(&root.path().join("linked"), "fixture-peer", &opts)
        .await
        .unwrap();
    peer.join(&node.device_invite().await.unwrap())
        .await
        .unwrap();
    until("real encrypted peer connected", || {
        node.devices().contains(&peer.device_id()) && node.peers_online() > 0
    })
    .await;
    let no_peer_dir = root.path().join("alone");
    let (alone, _) = Node::open(&no_peer_dir, "fixture-no-peer", &Opts::default())
        .await
        .unwrap();
    alone.create_space().unwrap();
    let closed = Arc::clone(&alone);
    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        closed.set_setting("look", b"light blue".to_vec()).unwrap();
    })
    .join()
    .expect("same operation with no peer is safe");
    println!("CONTROL no peer: appearance write succeeds on a plain host thread");
    let host = Arc::clone(&node);
    let result = std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        for i in 0..51 {
            let value = if i == 50 {
                b"system blue".as_slice()
            } else if i % 2 == 0 {
                b"dark blue".as_slice()
            } else {
                b"light blue".as_slice()
            };
            host.set_setting("look", value.to_vec()).unwrap();
        }
    })
    .join();
    if let Err(panic) = result {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("non-string");
        panic!("connected appearance write panicked on host thread: {message}");
    }
    assert_eq!(
        node.setting("look").as_deref(),
        Some(b"system blue".as_slice())
    );
    until("last choice reached the linked device", || {
        peer.setting("look").as_deref() == Some(b"system blue".as_slice())
    })
    .await;
    println!(
        "PASS connected host thread: 51 writes without panic; final setting persisted and synchronized"
    );
    node.close().await;
    peer.close().await;
    alone.close().await;
}
