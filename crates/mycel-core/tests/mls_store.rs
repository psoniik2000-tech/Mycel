//! The MLS store is saved row by row; a whole-store dump of older versions moves in on start.
use mycel_core::mycel_proto::EventBody;
use mycel_core::{Node, Opts};
use mycel_store::Store;
use std::time::Duration;

async fn until(cond: impl Fn() -> bool) {
    for _ in 0..150 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("condition not reached");
}

fn texts(n: &Node, chat: &Option<[u8; 32]>) -> Vec<String> {
    n.history(chat)
        .unwrap()
        .into_iter()
        .filter_map(|e| match e.body.msg() {
            EventBody::Text { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// B restarts three times: from rows, from a legacy dump (migrated), and from rows again;
/// each time both the space chat and the 1:1 chat keep working.
#[tokio::test(flavor = "multi_thread")]
async fn restart_and_legacy_dump_keep_the_conversation() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let opts = Opts::default();
    let (a, _ra) = Node::open(da.path(), "pa", &opts).await.unwrap();
    let (mut b, mut _rb) = Node::open(db.path(), "pb", &opts).await.unwrap();
    a.create_space().unwrap();
    b.join(&a.invite().await.unwrap()).await.unwrap();
    until(|| a.members().len() == 2 && b.members().len() == 2).await;
    a.set_profile("Аня", "", 1).unwrap();
    b.set_profile("Боря", "", 1).unwrap();
    until(|| a.profiles().unwrap().len() == 2 && b.profiles().unwrap().len() == 2).await;
    let (ka, kb) = (Some(a.device_id()), Some(b.device_id()));
    a.open_dm(b.device_id()).unwrap();
    a.send_text(&kb, "лично 0", None).unwrap();
    until(|| texts(&b, &ka) == ["лично 0"]).await;

    for round in 1..=3 {
        b.close().await;
        drop(b);
        if round == 2 {
            // Turn B's store into what an older version left: one dump in meta, no rows.
            let s = Store::open(db.path(), "pb").unwrap();
            let rows = s.mls_rows(|_| unreachable!()).unwrap();
            assert!(!rows.is_empty());
            let keys: Vec<&[u8]> = rows.iter().map(|(k, _)| k.as_slice()).collect();
            s.mls_write(&[], &keys).unwrap();
            s.set_meta("mls", &postcard::to_allocvec(&rows).unwrap())
                .unwrap();
        }
        (b, _rb) = Node::open(db.path(), "pb", &opts).await.unwrap();
        let (space, dm) = (format!("общий {round}"), format!("лично {round}"));
        b.send_text(&None, &space, None).unwrap();
        b.send_text(&ka, &dm, None).unwrap();
        until(|| texts(&a, &None).contains(&space) && texts(&a, &kb).contains(&dm)).await;
        let reply = format!("ответ {round}");
        a.send_text(&kb, &reply, None).unwrap();
        until(|| texts(&b, &ka).contains(&reply)).await;
    }
    b.close().await;
    a.close().await;
    // The dump is gone after the migration.
    drop(b);
    let s = Store::open(db.path(), "pb").unwrap();
    assert!(s.meta("mls").unwrap().is_none());
}
