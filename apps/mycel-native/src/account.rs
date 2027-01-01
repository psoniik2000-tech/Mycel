use super::*;
use crate::dir_errors::dir_err;
use anyhow::{anyhow, bail};
use mycel_core::dir;
use serde::{Deserialize, Serialize};

pub const DEFAULT_SERVER: &str = "http://5.130.50.199:3340";
pub const DEFAULT_BOX: &str = "https://mycel-box.psoniik2000.workers.dev";
pub const DEFAULT_RELAYS: [&str; 2] = [
    "https://euc1-1.staging-relay.n0.iroh.link",
    "https://use1-1.staging-relay.n0.iroh.link",
];

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Method {
    #[default]
    Local,
    Password,
    Register,
    Phrase,
    Device,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Directory {
    pub server: String,
    pub username: String,
}
impl Default for Directory {
    fn default() -> Self {
        Self {
            server: DEFAULT_SERVER.into(),
            username: String::new(),
        }
    }
}
impl Directory {
    pub fn load(n: &Node) -> Self {
        n.local_get("native-directory")
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
    fn save(&self, n: &Node) -> Result<()> {
        n.local_set("native-directory", &serde_json::to_vec(self)?)
    }
    fn pin(&mut self, pin: &str) {
        let address = |s: &str| {
            s.split('#')
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_owned()
        };
        self.server = self
            .server
            .split_whitespace()
            .map(|s| if address(s) == address(pin) { pin } else { s })
            .collect::<Vec<_>>()
            .join(" ");
    }
}
#[derive(Default)]
pub struct Credentials {
    pub method: Method,
    pub space_name: String,
    pub directory: Directory,
    pub phrase: Zeroizing<String>,
}
fn username(raw: &str) -> Result<String> {
    dir::username(raw).context("Для имени нужны 5–32 знака. Используйте латинские буквы, цифры и _")
}
fn friendly(e: anyhow::Error) -> anyhow::Error {
    anyhow!(dir_err(e))
}

pub fn addresses(raw: &str, pins: bool) -> Result<Vec<String>> {
    let mut list = Vec::new();
    for entry in raw.split_whitespace() {
        let mut v = entry.to_owned();
        if !v.contains("://") {
            v.insert_str(0, "https://");
        }
        let parsed = url::Url::parse(&v).context("Проверьте адрес сервера")?;
        ensure!(
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some()
                && parsed.password().is_none()
                && parsed.username().is_empty()
                && parsed.query().is_none()
                && (pins || parsed.fragment().is_none()),
            "Проверьте адрес сервера"
        );
        if !list.contains(&v) {
            list.push(v);
        }
    }
    Ok(list)
}
impl Credentials {
    pub fn validate(&mut self, name: &str, password: &str, invite: &str) -> Result<()> {
        ensure!(!password.is_empty(), "Введите пароль");
        match self.method {
            Method::Local => {
                ensure!(!name.trim().is_empty(), "Введите имя");
                return Ok(());
            }
            Method::Device => {
                ensure!(
                    invite.trim().starts_with("mycel://device/"),
                    "Вставьте ссылку из раздела «Устройства»"
                );
                return Ok(());
            }
            Method::Phrase => {
                self.phrase =
                    Zeroizing::new(mycel_core::backup::phrase(&self.phrase).map_err(friendly)?);
            }
            Method::Register | Method::Password => {
                self.directory.username = username(&self.directory.username)?;
                if self.method == Method::Register {
                    ensure!(
                        (1..=1024).contains(&password.chars().count()),
                        "Для пароля аккаунта нужно от 1 до 1024 символов"
                    );
                }
            }
        }
        self.directory.server = addresses(&self.directory.server, true)?.join(" ");
        ensure!(!self.directory.server.is_empty(), "Укажите сервер аккаунта");
        Ok(())
    }
    pub async fn provision(
        mut self,
        n: &Node,
        name: &str,
        pw: &str,
        invite: &str,
    ) -> Result<(String, Option<String>)> {
        let invite = invite.trim();
        let d = &mut self.directory;
        let mut warning = None;
        let pin = match self.method {
            Method::Local => {
                if invite.is_empty() || invite.starts_with("mycel://contact/") {
                    n.create_space()?;
                }
                if !invite.is_empty() {
                    n.join(invite).await?;
                }
                if !invite.starts_with("mycel://device/") {
                    n.set_profile(name.trim(), "", 0)?;
                }
                let local = self.space_name.trim();
                return Ok((
                    if local.is_empty() { name.trim() } else { local }.to_owned(),
                    None,
                ));
            }
            Method::Device => {
                n.join(invite).await?;
                return Ok(("Личные чаты".into(), None));
            }
            Method::Password => n
                .dir_password_login(&d.server, &d.username, pw)
                .await
                .map_err(friendly)?,
            Method::Phrase => {
                let (user, pin) = n
                    .dir_phrase_login(&d.server, &self.phrase)
                    .await
                    .map_err(friendly)?;
                d.username = user;
                pin
            }
            Method::Register => {
                n.create_space()?;
                n.set_profile(
                    if name.trim().is_empty() {
                        &d.username
                    } else {
                        name.trim()
                    },
                    "",
                    0,
                )?;
                let pin = n
                    .dir_register(&d.server, &d.username)
                    .await
                    .map_err(friendly)?;
                // The username already belongs to this device. Keep access even when enrollment fails.
                if let Err(e) = n.dir_enroll_password(&pin, &d.username, pw).await {
                    warning = Some(format!(
                        "Имя зарегистрировано. Вход на других устройствах пока не включён. Повторите в профиле. {}",
                        dir_err(e)
                    ));
                }
                pin
            }
        };
        d.pin(&pin);
        d.save(n)?;
        Ok((format!("@{}", d.username), warning))
    }
}
#[derive(Clone)]
pub struct Network {
    pub n0: bool,
    pub relays: String,
    pub mailbox: String,
}
impl Network {
    pub fn from_list(l: &List) -> Self {
        Self {
            n0: l.n0,
            relays: l.relays.join("\n"),
            mailbox: l
                .mailbox
                .as_deref()
                .unwrap_or_default()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
    pub fn apply(&self, l: &mut List) -> Result<()> {
        let relays = addresses(&self.relays, false)?;
        let boxes = addresses(&self.mailbox, false)?;
        l.n0 = self.n0;
        l.relays = relays;
        l.mailbox = (!boxes.is_empty()).then(|| boxes.join(" "));
        Ok(())
    }
    pub fn add_server(&mut self, raw: &str) -> Result<()> {
        for v in addresses(raw, true)? {
            let addr = v.split('#').next().unwrap_or_default();
            for text in [&mut self.relays, &mut self.mailbox] {
                if !text.split_whitespace().any(|s| s == addr) {
                    text.push('\n');
                    text.push_str(addr);
                }
            }
        }
        Ok(())
    }
}
impl Default for Network {
    fn default() -> Self {
        Self {
            n0: true,
            relays: DEFAULT_RELAYS.join("\n"),
            mailbox: DEFAULT_BOX.into(),
        }
    }
}
pub enum Command {
    Search(String),
    Add(String),
    Register(String),
    Identify,
    Enroll(Zeroizing<String>),
    Phrase(Zeroizing<String>),
    SaveServer,
    Check(Network),
}
pub enum Response {
    Results(String, Vec<(String, String)>),
    Registered(Directory, String),
    Added(Id),
    Diagnostics(String),
}
pub async fn execute(n: &Node, mut d: Directory, command: Command) -> Result<Response> {
    use Command::*;
    if let Check(net) = command {
        let mut out = String::new();
        for (urls, mailbox) in [(&net.relays, false), (&net.mailbox, true)] {
            for url in addresses(urls, false)? {
                let ms = match tokio::time::timeout(
                    Duration::from_secs(8),
                    mycel_core::check_server(&url, mailbox),
                )
                .await
                {
                    Ok(Ok(ms)) => format!("{ms} мс"),
                    _ => "недоступен".into(),
                };
                out.push_str(&format!(
                    "{} · {url} · {ms}\n",
                    if mailbox { "Почта" } else { "Реле" }
                ));
            }
        }
        return Ok(Response::Diagnostics(out));
    }
    d.server = addresses(&d.server, true)?.join(" ");
    ensure!(!d.server.is_empty(), "Укажите сервер аккаунта");
    let status = match command {
        Search(input) => {
            let q = input.trim().trim_start_matches('@').to_ascii_lowercase();
            ensure!(
                (2..=32).contains(&q.len())
                    && q.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Введите хотя бы два символа имени пользователя"
            );
            let results = n.dir_search(&d.server, &q).await.map_err(friendly)?;
            return Ok(Response::Results(input, results));
        }
        Add(input) => {
            return Ok(Response::Added(
                n.dir_add(&d.server, &username(&input)?)
                    .await
                    .map_err(friendly)?,
            ));
        }
        Register(input) => {
            d.username = username(&input)?;
            let pin = n
                .dir_register(&d.server, &d.username)
                .await
                .map_err(friendly)?;
            d.pin(&pin);
            "Имя пользователя сохранено"
        }
        Identify => {
            let Some(record) = n
                .dir_name_of(&d.server, n.account())
                .await
                .map_err(friendly)?
            else {
                bail!("На этом сервере имя ещё не зарегистрировано")
            };
            d.username = record.username;
            "Имя найдено"
        }
        Enroll(password) => {
            d.username = username(&d.username)?;
            if n.account_link_state()? == Some("required") {
                let pin = n
                    .resume_account_link(&d.server, &d.username, &password)
                    .await
                    .map_err(friendly)?;
                d.pin(&pin);
                "Запрошена синхронизация с исходным устройством"
            } else {
                ensure!(
                    (1..=1024).contains(&password.chars().count()),
                    "Для пароля аккаунта нужно от 1 до 1024 символов"
                );
                let pin = n
                    .dir_register(&d.server, &d.username)
                    .await
                    .map_err(friendly)?;
                d.pin(&pin);
                d.save(n)?;
                n.dir_enroll_password(&pin, &d.username, &password)
                    .await
                    .map_err(friendly)?;
                "Вход по имени и паролю включён"
            }
        }
        Phrase(words) => {
            let key = Zeroizing::new(mycel_core::backup::phrase(&words).map_err(friendly)?);
            n.dir_enroll_phrase(&d.server, &key)
                .await
                .map_err(friendly)?;
            "Восстановление по фразе включено"
        }
        SaveServer => "Адрес сервера сохранён",
        Check(_) => unreachable!(),
    };
    d.save(n)?;
    Ok(Response::Registered(d, status.into()))
}

#[test]
fn registration_accepts_short_passwords_without_trimming() {
    let mut c = Credentials {
        method: Method::Register,
        ..Default::default()
    };
    c.directory.username = "test_user".into();
    for pw in ["7", "я", " 12 "] {
        c.validate("Test", pw, "").unwrap();
    }
    assert!(c.validate("Test", "", "").is_err());
    assert!(c.validate("Test", &"ю".repeat(1025), "").is_err());
}

#[test]
fn server_pinning_preserves_other_endpoints() {
    let mut d = Directory {
        server: "http://one/ https://two#key".into(),
        username: String::new(),
    };
    d.pin("http://one#identity");
    assert_eq!(d.server, "http://one#identity https://two#key");
    let mut net = Network {
        n0: false,
        relays: String::new(),
        mailbox: String::new(),
    };
    net.add_server(&d.server).unwrap();
    let mut l = List::default();
    net.apply(&mut l).unwrap();
    assert_eq!(l.relays, ["http://one", "https://two"]);
    assert!(addresses("file:///bad", false).is_err());
    assert!(addresses("http://bad#pin", false).is_err());
}
