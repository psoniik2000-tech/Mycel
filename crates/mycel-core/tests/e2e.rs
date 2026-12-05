//! End to end in one process: two accounts (A with a linked second device, and B) on local
//! addresses, no relay, an in-memory mailbox. Walks the paths that broke before releases:
//! receipts, own messages on the linked device («Не отправлено»), messages that came while a node
//! was closed (mailbox seq, MLS state), quick account switches, call signaling.
use mycel_core::mycel_proto::{CallAction, Event, EventBody};
use mycel_core::{Node, Opts};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::mpsc::Receiver;

mod common;

const WAIT: Duration = Duration::from_secs(30);

/// Waits for `cond`, failing after `WAIT`.
async fn until(what: &str, cond: impl Fn() -> bool) {
    let end = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < end, "not reached: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn open(dir: &TempDir, opts: &Opts) -> (Arc<Node>, Receiver<Event>) {
    Node::open(dir.path(), "pw", opts).await.unwrap()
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

fn has(n: &Node, chat: &Option<[u8; 32]>, text: &str) -> bool {
    texts(n, chat).iter().any(|t| t == text)
}

fn status(n: &Node, chat: &Option<[u8; 32]>, id: [u8; 32]) -> Option<u8> {
    let st = n.statuses(chat).unwrap();
    st.into_iter().find(|(i, _)| *i == id).map(|(_, s)| s)
}

/// No own message in the chat shows as «Не отправлено» (⏱).
fn none_unsent(n: &Node, chat: &Option<[u8; 32]>) -> bool {
    n.statuses(chat).unwrap().iter().all(|(_, s)| *s > 0)
}

async fn recv_call(rx: &mut Receiver<Event>) -> ([u8; 16], CallAction) {
    loop {
        let ev = tokio::time::timeout(WAIT, rx.recv())
            .await
            .expect("timeout")
            .expect("closed");
        if let EventBody::Call { call_id, action } = ev.body {
            return (call_id, action);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn messenger_end_to_end() {
    let opts = Opts {
        mailbox: Some(common::mock_mailbox().await),
        ..Default::default()
    };
    // 0: A, 1: A's linked PC, 2: B, 3: B's other account (switched to and back).
    let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
    let a = open(&dirs[0], &opts).await.0;
    let a2 = open(&dirs[1], &opts).await.0;
    let b = open(&dirs[2], &opts).await.0;
    a.create_space().unwrap();
    a.set_profile("Аня", "А", 1).unwrap();
    b.join(&a.contact_invite().await.unwrap()).await.unwrap();
    b.set_profile("Боря", "Б", 2).unwrap();
    a2.join(&a.device_invite().await.unwrap()).await.unwrap();
    until("A sees its PC", || a.devices().len() == 2).await;
    let (ka, kb) = (Some(a.device_id()), Some(b.device_id()));

    // Messages both ways, Delivered then Read receipts.
    let m = a.send_text(&kb, "привет", None).unwrap();
    until("B got it", || has(&b, &ka, "привет")).await;
    until("✓ on A", || status(&a, &kb, m.id) >= Some(1)).await;
    b.mark_read(&ka).unwrap();
    until("✓✓ on A", || status(&a, &kb, m.id) == Some(2)).await;
    let r = b.send_text(&ka, "и тебе", None).unwrap();
    until("A got it", || has(&a, &kb, "и тебе")).await;
    a.mark_read(&kb).unwrap();
    until("✓✓ on B", || status(&b, &ka, r.id) == Some(2)).await;

    // The linked device: same chat, own messages from the phone are not unsent, and its own
    // message reaches B as A's and shows as sent on the phone.
    until("PC synced", || {
        has(&a2, &kb, "привет") && has(&a2, &kb, "и тебе")
    })
    .await;
    assert!(none_unsent(&a2, &kb), "{:?}", a2.statuses(&kb));
    let p = a2.send_text(&kb, "с компа", None).unwrap();
    until("B got PC's", || has(&b, &ka, "с компа")).await;
    assert_eq!(b.account_of(&a2.device_id()), a.device_id());
    until("phone has PC's", || has(&a, &kb, "с компа")).await;
    assert!(status(&a, &kb, p.id) >= Some(1));
    assert!(none_unsent(&a, &kb), "{:?}", a.statuses(&kb));
    until("PC: ✓ on its own", || status(&a2, &kb, p.id) >= Some(1)).await;

    // B is closed; A writes, the mailbox takes it, A's devices go offline too: B, reopened, gets
    // it from the mailbox alone, and MLS works both ways after.
    b.close().await;
    drop(b);
    let w = a.send_text(&kb, "пока тебя не было", None).unwrap();
    until("mailbox has it", || status(&a, &kb, w.id) == Some(1)).await;
    a.close().await;
    a2.close().await;
    drop((a, a2));
    let b = open(&dirs[2], &opts).await.0;
    until("B got it from the mailbox", || {
        has(&b, &ka, "пока тебя не было")
    })
    .await;
    let (a, mut rx_a) = open(&dirs[0], &opts).await;
    let a2 = open(&dirs[1], &opts).await.0;
    b.send_text(&ka, "я вернулся", None).unwrap();
    until("A got B's", || has(&a, &kb, "я вернулся")).await;
    a.send_text(&kb, "вижу", None).unwrap();
    until("B got A's", || has(&b, &ka, "вижу")).await;

    // Account switches B → X → B as the app does them: the old node closes in the background,
    // the other opens at once, a space is reopened only after its own close finished. A writes
    // during each switch; nothing is lost and B's store keeps working.
    let mut b = b;
    let mut x_closing: Option<tokio::task::JoinHandle<()>> = None;
    for i in 0..5 {
        let b_closing = tokio::spawn(async move { b.close().await });
        if let Some(t) = x_closing.take() {
            t.await.unwrap();
        }
        let x = open(&dirs[3], &opts).await.0;
        a.send_text(&kb, &format!("переключение {i}"), None)
            .unwrap();
        x_closing = Some(tokio::spawn(async move { x.close().await }));
        b_closing.await.unwrap();
        b = open(&dirs[2], &opts).await.0;
    }
    x_closing.unwrap().await.unwrap();
    until("B got every switch message", || {
        (0..5).all(|i| has(&b, &ka, &format!("переключение {i}")))
    })
    .await;
    b.send_text(&ka, "после переключений", None).unwrap();
    until("A got it", || has(&a, &kb, "после переключений")).await;
    until("PC got it", || has(&a2, &kb, "после переключений")).await;
    let l = a.send_text(&kb, "последнее", None).unwrap();
    until("B got the last", || has(&b, &ka, "последнее")).await;
    b.mark_read(&ka).unwrap();
    until("✓✓ after switches", || status(&a, &kb, l.id) == Some(2)).await;
    assert!(none_unsent(&a, &kb) && none_unsent(&a2, &kb) && none_unsent(&b, &ka));

    // Call signaling: Offer reaches B, Accept and End reach A.
    b.close().await;
    drop(b);
    let (b, mut rx_b) = open(&dirs[2], &opts).await;
    let (id, _) = a.call_offer(&kb, false).unwrap();
    assert_eq!(
        recv_call(&mut rx_b).await,
        (id, CallAction::Offer { video: false })
    );
    b.call_accept(id).unwrap();
    assert_eq!(recv_call(&mut rx_a).await, (id, CallAction::Accept));
    b.call_end().unwrap();
    assert_eq!(recv_call(&mut rx_a).await, (id, CallAction::End));

    for n in [a, a2, b] {
        n.close().await;
    }
}
