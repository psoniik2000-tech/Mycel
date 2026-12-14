//! One process can have a WebView, a cold Android worker and notification actions.
//! Every owner must finish closing its transient node before the next owner can
//! open the encrypted space. The gate precedes creation of any Tauri AppHandle.
use super::{Node, Opts, R, err};
use mycel_core::mycel_proto::Event;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::{Mutex, MutexGuard, mpsc, watch};

pub(super) static ACCESS: LazyLock<Lifecycle> = LazyLock::new(Lifecycle::new);

pub(super) struct Lifecycle {
    lane: Mutex<()>,
    generation: AtomicU64,
    handoff: watch::Sender<()>,
}

impl Lifecycle {
    fn new() -> Self {
        Self {
            lane: Mutex::new(()),
            generation: AtomicU64::new(0),
            handoff: watch::channel(()).0,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn retire(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub async fn foreground(&self) -> MutexGuard<'_, ()> {
        // A foreground request shortens the worker's quiet period. It must still
        // await Node::close; dropping or aborting the task is not a handoff.
        self.handoff.send_replace(());
        self.lane.lock().await
    }

    pub async fn opening(&self, expected: Option<u64>) -> R<MutexGuard<'_, ()>> {
        let guard = self.foreground().await;
        if expected.is_some_and(|v| v != self.generation()) {
            return Err("session retired".into());
        }
        Ok(guard)
    }

    #[cfg(any(target_os = "android", test))]
    pub fn worker(&self) -> Option<(MutexGuard<'_, ()>, watch::Receiver<()>)> {
        let stop = self.handoff.subscribe();
        Some((self.lane.try_lock().ok()?, stop))
    }
}

/// An existing authenticated node can be reused on resume, not as proof that
/// an explicitly submitted password is right. Don't fall back to the vault on
/// an explicit authentication failure.
pub(super) fn credential(
    submitted: Option<&str>,
    active: Option<&str>,
    load: impl FnOnce() -> Option<String>,
) -> R<String> {
    match (submitted, active) {
        (Some(given), Some(live)) if live != given => {
            Err("wrong password or corrupt database".into())
        }
        (Some(given), _) => Ok(given.into()),
        (None, Some(live)) => Ok(live.into()),
        (None, None) => load().ok_or_else(|| "no saved password".into()),
    }
}

/// A separate process or a storage actor draining shutdown can still own redb.
/// Only retry this exact lock class. Never touch the lock file or retry bad keys.
fn busy(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        let message = e.to_string();
        message.contains("Database already open. Cannot acquire lock.")
    })
}

pub(super) async fn open(
    dir: &Path,
    password: &str,
    opts: &Opts,
) -> R<(Arc<Node>, mpsc::Receiver<Event>)> {
    let mut delays = [120, 350, 900].into_iter();
    loop {
        match Node::open(dir, password, opts).await {
            Ok(open) => return Ok(open),
            Err(e) if busy(&e) => {
                let Some(ms) = delays.next() else {
                    return Err("session busy".into());
                };
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            }
            Err(e) => return Err(err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn credentials_do_not_fall_back_on_invalid_or_missing_password() {
        assert!(credential(Some("wrong"), Some("right"), || panic!()).is_err());
        assert_eq!(
            credential(None, None, || None).unwrap_err(),
            "no saved password"
        );
        assert_eq!(credential(None, Some("live"), || panic!()).unwrap(), "live");
        assert_eq!(
            credential(None, None, || Some("vault".into())).unwrap(),
            "vault"
        );
        assert!(!busy(&anyhow::anyhow!(
            "wrong password or corrupt database"
        )));
        assert!(busy(&anyhow::anyhow!(
            "database error: Database already open. Cannot acquire lock."
        )));
    }

    #[tokio::test]
    async fn queued_resume_cannot_undo_logout() {
        let gate = Lifecycle::new();
        let initial = gate.generation();
        let owner = gate.foreground().await;
        assert!(gate.worker().is_none());
        let ((), next) = tokio::join!(
            async {
                tokio::task::yield_now().await;
                gate.retire();
                drop(owner);
            },
            gate.opening(Some(initial))
        );
        assert_eq!(next.unwrap_err(), "session retired");
        assert!(gate.opening(Some(gate.generation())).await.is_ok());
    }

    #[tokio::test]
    async fn push_then_parallel_resumes_share_one_encrypted_node() {
        let gate = Lifecycle::new();
        let dir = std::env::temp_dir().join(format!("mycel-resume-{}", spaces::new_id()));
        let opts = Opts::default();
        let (owner, mut stop) = gate.worker().unwrap();
        let (worker, _) = Node::open(&dir, "fixture", &opts).await.unwrap();
        worker.create_space().unwrap();
        let original = worker.account();
        // Negative control on a real encrypted store: this is the pre-gate
        // call sequence that used to ask for the password on resume.
        #[cfg(target_os = "linux")]
        {
            let conflict = Node::open(&dir, "fixture", &opts).await.err().unwrap();
            assert!(busy(&conflict), "{conflict:#}");
        }
        let opens = AtomicUsize::new(0);
        let live = std::sync::Mutex::new(None::<Arc<Node>>);
        let resume = || async {
            let _guard = gate.opening(Some(0)).await.unwrap();
            if let Some(node) = live.lock().unwrap().as_ref() {
                return node.clone();
            }
            opens.fetch_add(1, Ordering::Relaxed);
            let (node, _) = open(&dir, "fixture", &opts).await.unwrap();
            *live.lock().unwrap() = Some(node.clone());
            node
        };
        let ((), a, b, c) = tokio::join!(
            async {
                stop.changed().await.unwrap();
                worker.close().await;
                drop(worker);
                drop(owner);
            },
            resume(),
            resume(),
            resume()
        );
        assert_eq!(opens.load(Ordering::Relaxed), 1);
        assert!(Arc::ptr_eq(&a, &b) && Arc::ptr_eq(&a, &c));
        assert_eq!(a.account(), original);
        assert!(a.admin().is_ok());
        a.close().await;
        drop((a, b, c, live));
        let wrong = open(&dir, "invalid", &opts).await.err().unwrap();
        assert!(wrong.starts_with("wrong password or corrupt database"));
        let (cold, _) = open(&dir, "fixture", &opts).await.unwrap();
        assert_eq!(cold.account(), original);
        cold.close().await;
        drop(cold);
        let _ = std::fs::remove_dir_all(dir);
    }
}
