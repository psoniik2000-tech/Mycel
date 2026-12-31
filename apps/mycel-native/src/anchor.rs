//! Optional Windows anchor, scoped to the current profile. No listener by default.
use super::*;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
#[path = "../../mycel-app/src-tauri/src/relay_map.rs"]
mod relay_map;
const CONFIG: &str = "native-anchor.json";

#[derive(Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    pub enabled: bool,
    pub url: String,
    pub upnp: bool,
    pub tls: bool,
}
impl Config {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(CONFIG);
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }
    fn port(&self) -> Result<u16> {
        let url = url::Url::parse(self.url.trim()).context("Нужен адрес вида http://адрес:3340")?;
        ensure!(
            url.scheme() == "http"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.path() == "/",
            "Укажите адрес якоря без пароля и пути"
        );
        url.port()
            .filter(|p| *p > 1023)
            .context("Укажите порт якоря, например 3340")
    }
    fn available(&self) -> Result<()> {
        let port = self.port()?;
        let _listener = std::net::TcpListener::bind(("0.0.0.0", port)).with_context(|| {
            format!(
                "Порт {port} занят. Если уже запущен отдельный сервер, оставьте якорь выключенным"
            )
        })?;
        Ok(())
    }
    pub fn store(&self, dir: &Path, current: Option<u16>) -> Result<()> {
        if self.enabled && Some(self.port()?) != current {
            self.available()?;
        }
        if !self.enabled && !dir.join(CONFIG).exists() {
            return Ok(());
        }
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(file.as_file(), self)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(CONFIG))?;
        Ok(())
    }
    pub fn plan(dir: &Path) -> Result<Option<Self>> {
        let mut cfg = Self::load(dir)?;
        if !cfg.enabled {
            return Ok(None);
        }
        cfg.url = cfg.url.trim().to_owned();
        cfg.available()?;
        Ok(Some(cfg))
    }
}
pub struct Anchor {
    status: Arc<Mutex<String>>,
    task: tokio::task::JoinHandle<()>,
    mapped: Arc<AtomicBool>,
    pub(super) port: u16,
}
impl Drop for Anchor {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Anchor {
    pub fn start(config: Config, root: PathBuf) -> Self {
        let port = config.port().expect("checked in plan");
        let status = Arc::new(Mutex::new("Запуск якоря…".to_string()));
        let mapped = Arc::new(AtomicBool::new(false));
        let map = mapped.clone();
        let state = status.clone();
        let task = tokio::spawn(async move {
            loop {
                match mycel_core::spawn_anchor(&config.url, &root).await {
                    Ok(mut relay) => {
                        let mut text = format!("Якорь запущен · {}", config.url);
                        if config.tls {
                            text.push_str(if relay.serve_tls(443).await.is_ok() {
                                " · HTTPS включён"
                            } else {
                                " · порт 443 недоступен"
                            });
                        }
                        *state.lock().unwrap() = text.clone();
                        loop {
                            if config.upnp {
                                let ok = relay_map::upnp(port, true).await.is_ok();
                                if ok {
                                    map.store(true, Ordering::Relaxed);
                                }
                                *state.lock().unwrap() = format!(
                                    "{text} · UPnP {}",
                                    if ok {
                                        "подтверждён"
                                    } else {
                                        "недоступен"
                                    }
                                );
                            }
                            tokio::select! {
                                _=relay.join()=>break,
                                _=tokio::time::sleep(Duration::from_secs(6*3600))=>{}
                            }
                        }
                        *state.lock().unwrap() = "Якорь остановился, повторный запуск…".into();
                    }
                    Err(e) => *state.lock().unwrap() = format!("Якорь недоступен · {e}"),
                }
                tokio::time::sleep(Duration::from_secs(15)).await;
            }
        });
        Self {
            status,
            task,
            mapped,
            port,
        }
    }
    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }
    pub async fn shutdown(&self) {
        self.task.abort();
        if self.mapped.swap(false, Ordering::Relaxed) {
            let _ = tokio::time::timeout(Duration::from_secs(4), relay_map::upnp(self.port, false))
                .await;
        }
    }
}

#[test]
fn off_by_default_and_cannot_take_another_services_port() {
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind(("0.0.0.0", 0)).unwrap();
    let cfg = Config {
        enabled: true,
        url: format!("http://127.0.0.1:{}", port.local_addr().unwrap().port()),
        ..Default::default()
    };
    assert!(Config::plan(dir.path()).unwrap().is_none());
    assert!(cfg.store(dir.path(), None).is_err());
    assert!(!dir.path().join(CONFIG).exists());
    drop(port);
    cfg.store(dir.path(), None).unwrap();
    assert_eq!(Config::load(dir.path()).unwrap(), cfg);
    Config::default().store(dir.path(), None).unwrap();
    assert!(Config::plan(dir.path()).unwrap().is_none());
}
