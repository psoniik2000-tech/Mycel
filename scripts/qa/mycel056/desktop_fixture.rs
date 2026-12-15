use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use mycel_core::mycel_proto::{BlobRef, MediaKind};
use mycel_core::{Node, Opts};
use serde_json::json;
use std::{path::Path, sync::Arc, time::Duration};

const PASSWORD: &str = "QA-local-synthetic-passphrase-056";

async fn until(label: &str, truth: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(25), async {
        while !truth() {
            tokio::time::sleep(Duration::from_millis(90)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("fixture timeout: {label}"));
}
async fn node(dir: &Path, opts: &Opts) -> Arc<Node> {
    let (node, mut incoming) = Node::open(dir, PASSWORD, opts).await.unwrap();
    tokio::spawn(async move { while incoming.recv().await.is_some() {} });
    node
}
async fn contact(root: &Path, host: &Node, opts: &Opts, name: &str) -> Arc<Node> {
    let b = node(&root.join(name), opts).await;
    b.join(&host.contact_invite().await.unwrap()).await.unwrap();
    b.set_profile(name, "", 0).unwrap();
    until("named encrypted contact", || {
        host.profiles()
            .unwrap()
            .get(&b.account())
            .is_some_and(|p| p.0 == name)
    })
    .await;
    b
}
fn sidecar(dir: &Path, relay: &str) {
    let j = json!({"last":"alpha","n0":false,"relays":[relay],"mailbox":null,
        "spaces":[{"id":"alpha","name":"Личные чаты"},{"id":"beta","name":"Личные чаты"}]});
    std::fs::write(dir.join("spaces.json"), serde_json::to_vec(&j).unwrap()).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn disposable_windows_peer_and_history() {
    let root = std::path::PathBuf::from(
        std::env::var_os("MYCEL_QA_ROOT").expect("temporary runner fixture directory"),
    );
    assert!(root.join("qa-runner-fixture-marker").is_file());
    let mut config = ServerConfig::default();
    config.relay = Some(RelayConfig::new(([127, 0, 0, 1], 0)));
    let relay = Server::spawn(config).await.unwrap();
    let url = format!("http://{}", relay.http_addr().unwrap());
    let opts = Opts {
        n0: false,
        extra_relays: vec![url.clone()],
        ..Opts::default()
    };
    let peers_root = root.join("standalone-peers");
    let mut linked = vec![];
    let mut live_peers = vec![];
    for version in ["control", "candidate", "memory"] {
        let dir = root.join(version);
        let a = node(&dir.join("spaces").join("alpha"), &opts).await;
        a.create_space().unwrap();
        a.set_profile("QA Alpha", "A", 0).unwrap();
        let b = node(&dir.join("spaces").join("beta"), &opts).await;
        b.create_space().unwrap();
        b.set_profile("QA Beta", "B", 2).unwrap();
        sidecar(&dir, &url);
        if version == "memory" {
            let light = contact(&peers_root.join(version), &a, &opts, "QA Light").await;
            let media = contact(&peers_root.join(version), &a, &opts, "QA Media").await;
            let light_id = Some(light.account());
            let media_id = Some(media.account());
            for n in 0..18 {
                a.send_text(
                    &light_id,
                    &format!("QA text message {n:02} — {}", "sample ".repeat(14)),
                    None,
                )
                .unwrap();
            }
            for n in 0..36 {
                let image = root.join("images").join(format!("portrait-{n}.png"));
                let b = BlobRef {
                    hash: [0; 32],
                    size: 0,
                    key: [0; 32],
                    mime: "image/png".into(),
                    name: Some(format!("qa-synthetic-{n}.png")),
                    preview: None,
                    duration_ms: None,
                    dims: Some((720, 540)),
                };
                a.send_media(
                    &media_id,
                    MediaKind::Photo,
                    &image,
                    b,
                    Some(format!("QA photo {n:02}")),
                )
                .await
                .unwrap();
            }
            a.send_text(&media_id, "QA media history complete", None)
                .unwrap();
            light.close().await;
            media.close().await;
        } else {
            let contact = contact(&peers_root.join(version), &a, &opts, "QA Linked Contact").await;
            a.send_text(&Some(contact.account()), "QA linked fixture chat", None)
                .unwrap();
            let mirror = node(&peers_root.join(format!("{version}-mirror")), &opts).await;
            mirror
                .join(&a.device_invite().await.unwrap())
                .await
                .unwrap();
            a.set_setting("look", b"light blue".to_vec()).unwrap();
            until("real peer linked and sees exact initial setting", || {
                a.devices().contains(&mirror.device_id())
                    && mirror.setting("look").as_deref() == Some(b"light blue".as_slice())
            })
            .await;
            linked.push((version, mirror));
            live_peers.push((version, contact));
        }
        a.close().await;
        b.close().await;
    }

    std::fs::write(root.join("relay.txt"), url).unwrap();
    std::fs::write(root.join("ready"), b"real encrypted fixtures ready").unwrap();
    while !root.join("stop").exists() {
        for (case, peer) in &linked {
            let raw = peer.setting("look").unwrap_or_default();
            let look = String::from_utf8_lossy(&raw);
            if let Some((theme, accent)) = look.split_once(' ') {
                if ["light", "dark", "system", "amoled"].contains(&theme)
                    && ["blue", "amber", "green", "red", "purple", "pink"].contains(&accent)
                {
                    std::fs::write(root.join(format!("{case}-peer-look.txt")), raw).unwrap();
                }
            }
        }
        for (case, contact) in &live_peers {
            if root.join(format!("{case}-emit")).exists()
                && !root.join(format!("{case}-emitted")).exists()
            {
                let own = contact.contacts().unwrap();
                if let Some(id) = own.first() {
                    contact
                        .send_text(&Some(*id), "QA incoming notification", None)
                        .unwrap();
                    std::fs::write(root.join(format!("{case}-emitted")), b"1").unwrap();
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    for (_, peer) in linked.into_iter().chain(live_peers) {
        peer.close().await;
    }
}
