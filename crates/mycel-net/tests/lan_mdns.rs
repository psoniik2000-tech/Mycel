use mycel_net::{EndpointAddr, Net, SecretKey};
use mycel_proto::SyncMsg;

/// Two nodes with no relay and only each other's id find each other over mDNS (§6.2 п.4).
#[tokio::test]
async fn lan_peers_find_each_other() {
    let (a, ..) = Net::bind(SecretKey::generate(), 0, &[], false)
        .await
        .unwrap();
    let (b, mut inbox, ..) = Net::bind(SecretKey::generate(), 0, &[], false)
        .await
        .unwrap();
    let msg = SyncMsg::Have {
        ids: vec![],
        reply: false,
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(20),
        a.send(EndpointAddr::new(b.id()), &msg),
    )
    .await
    .unwrap()
    .unwrap();
    let (from, _) = tokio::time::timeout(std::time::Duration::from_secs(10), inbox.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(from, a.id());
}
