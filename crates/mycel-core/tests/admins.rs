use mycel_core::{Node, Opts};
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

/// 9.14: the owner names a co-admin, who deletes for all and invites (the owner admits the
/// joiner, so commits stay with one device); taken back, it can do neither.
#[tokio::test(flavor = "multi_thread")]
async fn co_admin_invites_and_deletes() {
    let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let mut n = vec![];
    for (i, d) in dirs.iter().enumerate() {
        n.push(
            Node::open(d.path(), &format!("p{i}"), &Opts::default())
                .await
                .unwrap()
                .0,
        );
    }
    let (a, b, c, d) = (&n[0], &n[1], &n[2], &n[3]);
    a.create_space().unwrap();
    b.join(&a.invite().await.unwrap()).await.unwrap();
    c.join(&a.invite().await.unwrap()).await.unwrap();
    until(|| n[..3].iter().all(|x| x.members().len() == 3)).await;
    assert!(b.invite().await.is_err());
    assert!(a.set_admin(b.device_id(), true).is_ok());
    assert!(b.set_admin(c.device_id(), true).is_err(), "only the owner");
    until(|| {
        n[..3]
            .iter()
            .all(|x| x.admins().unwrap().contains(&b.device_id()))
    })
    .await;

    let has = |x: &Node, id| x.history(&None).unwrap().iter().any(|e| e.id == id);
    let m = c.send_text(&None, "spam", None).unwrap();
    until(|| has(b, m.id)).await;
    b.delete(m.id, true).unwrap();
    until(|| !has(a, m.id) && !has(c, m.id)).await;

    let link = b.invite().await.unwrap();
    let mut joined = false;
    for _ in 0..20 {
        // The owner may not have the Invite event yet.
        if d.join(&link).await.is_ok() {
            joined = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(joined, "the owner admits a co-admin's invitee");
    until(|| a.members().len() == 4).await;
    assert!(d.join(&link).await.is_err(), "one-time");

    a.set_admin(b.device_id(), false).unwrap();
    until(|| !b.admins().unwrap().contains(&b.device_id())).await;
    let m = c.send_text(&None, "more", None).unwrap();
    until(|| has(b, m.id)).await;
    assert!(b.delete(m.id, true).is_err());
    assert!(b.invite().await.is_err());
    for x in &n {
        x.close().await;
    }
}
