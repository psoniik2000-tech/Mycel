//! Password authentication for directory accounts over the pinned Iroh connection.

use super::{
    DIR_ALPN, DIR_BUSY, DIR_TIMEOUT, Db, DirReq, DirResp, Node, pinned, resolve, username,
};
use crate::serverbox::Rate;
use anyhow::{Context, Result, bail, ensure};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use mycel_crypto::SecretKey;
use mycel_net::{Connection, EndpointAddr, SendStream};
use opaque_ke::{
    ClientLogin, ClientLoginFinishParameters, ClientRegistration,
    ClientRegistrationFinishParameters, CredentialFinalization, CredentialRequest,
    CredentialResponse, RegistrationRequest, RegistrationResponse, RegistrationUpload, ServerLogin,
    ServerLoginParameters, ServerRegistration, ServerSetup, ciphersuite::CipherSuite,
};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

struct Suite;

impl CipherSuite for Suite {
    type OprfCs = opaque_ke::Ristretto255;
    type KeyExchange = opaque_ke::TripleDh<opaque_ke::Ristretto255, sha2::Sha512>;
    type Ksf = opaque_ke::argon2::Argon2<'static>;
}

const BAD_LOGIN: &str = "wrong username or account password";
const NONCE_LEN: usize = 24;
const VAULT_LEN: usize = NONCE_LEN + 32 + 16;

#[derive(Serialize, Deserialize)]
struct Vault {
    registration: Vec<u8>,
    locked_key: Vec<u8>,
}

pub(super) struct Vaults {
    setup: ServerSetup<Suite>,
    dir: PathBuf,
    write: Mutex<()>,
}

impl Vaults {
    pub(super) fn open(data: &Path) -> Result<Self> {
        let dir = data.join("account-login");
        fs::create_dir_all(&dir)?;
        let file = dir.join("opaque-key");
        let setup = match fs::read(&file) {
            Ok(bytes) => ServerSetup::deserialize(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let setup = ServerSetup::new(&mut OsRng);
                let tmp = file.with_extension("tmp");
                fs::write(&tmp, setup.serialize())?;
                fs::rename(&tmp, file)?;
                setup
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            setup,
            dir,
            write: Mutex::new(()),
        })
    }

    fn get(&self, owner: &[u8; 32]) -> Result<Option<Vault>> {
        match fs::read(self.dir.join(crate::hex(owner))) {
            Ok(bytes) => Ok(Some(postcard::from_bytes(&bytes)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn insert(&self, owner: &[u8; 32], vault: &Vault) -> Result<()> {
        let _lock = self.write.lock().unwrap();
        let file = self.dir.join(crate::hex(owner));
        ensure!(!file.try_exists()?, "account password is already set");
        let tmp = file.with_extension("tmp");
        fs::write(&tmp, postcard::to_allocvec(vault)?)?;
        fs::rename(tmp, file)?;
        Ok(())
    }
}

fn cipher(export: &[u8]) -> XChaCha20Poly1305 {
    let key = blake3::derive_key("Mycel account login vault v1", export);
    XChaCha20Poly1305::new(&key.into())
}

fn seal(export: &[u8], key: &SecretKey) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce)?;
    let encrypted = cipher(export)
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &key.to_bytes(),
                aad: key.public().as_bytes(),
            },
        )
        .map_err(|_| anyhow::anyhow!("cannot encrypt account key"))?;
    Ok([nonce.as_slice(), &encrypted].concat())
}

fn unseal(export: &[u8], owner: &[u8; 32], vault: &[u8]) -> Result<SecretKey> {
    ensure!(vault.len() == VAULT_LEN, "invalid account vault");
    let (nonce, ciphertext) = vault.split_at(NONCE_LEN);
    let key = cipher(export)
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: owner,
            },
        )
        .map_err(|_| anyhow::anyhow!("invalid account vault"))?;
    let key = SecretKey::from_bytes(
        &key.try_into()
            .map_err(|_| anyhow::anyhow!("invalid account key"))?,
    );
    ensure!(
        key.public().as_bytes() == owner,
        "account vault belongs to another account"
    );
    Ok(key)
}

pub(super) async fn respond(mut stream: SendStream, response: DirResp) -> Result<()> {
    stream.write_all(&postcard::to_allocvec(&response)?).await?;
    stream.finish()?;
    stream.stopped().await?;
    Ok(())
}

pub(super) async fn serve(
    conn: Connection,
    stream: SendStream,
    db: &Mutex<Db>,
    rate: &Rate,
    vaults: &Vaults,
    req: DirReq,
) -> Result<()> {
    let (enroll, name, request) = match req {
        DirReq::EnrollPassword(name, req) => (true, name, req),
        DirReq::LoginPassword(name, req) => (false, name, req),
        _ => unreachable!(),
    };
    let Some(name) = username(&name) else {
        return respond(stream, DirResp::Err(BAD_LOGIN.into())).await;
    };
    let owner = db.lock().unwrap().names.get(&name).map(|r| r.owner());
    let rate_key = owner.as_ref().map_or(name, |id| crate::hex(id));
    if !rate.hit(&format!("password {rate_key}"), 12) {
        return respond(stream, DirResp::Err(DIR_BUSY.into())).await;
    }
    let owner = owner.unwrap_or([0; 32]);
    if enroll {
        if conn.remote_id().as_bytes() != &owner {
            return respond(
                stream,
                DirResp::Err("account signing key unavailable on this device".into()),
            )
            .await;
        }
        if vaults.get(&owner)?.is_some() {
            return respond(
                stream,
                DirResp::Err("account password is already set".into()),
            )
            .await;
        }
        let registration = ServerRegistration::start(
            &vaults.setup,
            RegistrationRequest::deserialize(&request)?,
            &owner,
        )?;
        respond(
            stream,
            DirResp::PasswordChallenge(owner, registration.message.serialize().to_vec()),
        )
        .await?;
        let (s, mut r) = conn.accept_bi().await?;
        let mut vault: Vault = postcard::from_bytes(&r.read_to_end(1024).await?)?;
        ensure!(vault.locked_key.len() == VAULT_LEN, "invalid account vault");
        let upload = RegistrationUpload::<Suite>::deserialize(&vault.registration)?;
        vault.registration = ServerRegistration::finish(upload).serialize().to_vec();
        let result = match vaults.insert(&owner, &vault) {
            Ok(()) => DirResp::Ok,
            Err(e) => DirResp::Err(e.to_string()),
        };
        return respond(s, result).await;
    }

    let vault = vaults.get(&owner)?;
    let registration = vault
        .as_ref()
        .map(|v| ServerRegistration::deserialize(&v.registration))
        .transpose()?;
    let login = ServerLogin::start(
        &mut OsRng,
        &vaults.setup,
        registration,
        CredentialRequest::deserialize(&request)?,
        &owner,
        ServerLoginParameters::default(),
    )?;
    respond(
        stream,
        DirResp::PasswordChallenge(owner, login.message.serialize().to_vec()),
    )
    .await?;
    let (s, mut r) = conn.accept_bi().await?;
    let bytes: Vec<u8> = postcard::from_bytes(&r.read_to_end(256).await?)?;
    let finalization = CredentialFinalization::deserialize(&bytes)?;
    let response = match (
        login
            .state
            .finish(finalization, ServerLoginParameters::default()),
        vault,
    ) {
        (Ok(_), Some(vault)) => DirResp::AccountVault(vault.locked_key),
        _ => DirResp::Err(BAD_LOGIN.into()),
    };
    respond(s, response).await
}

async fn exchange(conn: &Connection, message: impl Serialize) -> Result<DirResp> {
    let (mut s, mut r) = conn.open_bi().await?;
    s.write_all(&postcard::to_allocvec(&message)?).await?;
    s.finish()?;
    match postcard::from_bytes(&r.read_to_end(1024).await?)? {
        DirResp::Err(e) => bail!(e),
        response => Ok(response),
    }
}

fn phrase_keys(words: &str) -> Result<([u8; 32], [u8; 32])> {
    let phrase = crate::backup::phrase(words)?;
    Ok((
        blake3::derive_key("Mycel account recovery slot v1", phrase.as_bytes()),
        blake3::derive_key("Mycel account recovery key v1", phrase.as_bytes()),
    ))
}

impl Node {
    /// Authenticates a fresh device and certifies its own identity with the recovered account key.
    pub async fn dir_password_login(
        &self,
        server: &str,
        name: &str,
        password: &str,
    ) -> Result<String> {
        ensure!(
            !self.st.lock().unwrap().in_space()?,
            "this device is already set up"
        );
        let (pin, record, key) = self.authenticate_account(server, name, password).await?;
        self.provision_account(&record, &key, &pin)?;
        Ok(pin)
    }

    /// Old password logins made a separate space. They need reauthentication to ask the
    /// original device for its existing groups, without recreating local storage.
    pub fn account_link_state(&self) -> Result<Option<&'static str>> {
        let me = self.device_id();
        let st = self.st.lock().unwrap();
        if !st.in_space()? || st.my_account(me)? == me || st.admin()? != me {
            return Ok(None);
        }
        Ok(Some(if st.store.meta("recover-link")?.is_some() {
            "pending"
        } else {
            "required"
        }))
    }

    pub async fn resume_account_link(
        &self,
        server: &str,
        name: &str,
        password: &str,
    ) -> Result<String> {
        ensure!(
            self.account_link_state()? == Some("required"),
            "this device is already linked"
        );
        let (pin, record, key) = self.authenticate_account(server, name, password).await?;
        ensure!(
            self.account() == record.owner(),
            "password belongs to a different account"
        );
        self.queue_account_link(&key, &pin)?;
        Ok(pin)
    }

    async fn authenticate_account(
        &self,
        server: &str,
        name: &str,
        password: &str,
    ) -> Result<(String, super::DirRecord, SecretKey)> {
        let name = username(name).context(BAD_LOGIN)?;
        ensure!(
            !password.is_empty() && password.chars().count() <= 1024,
            BAD_LOGIN
        );
        let req = DirReq::Lookup(name.clone());
        let mut last = anyhow::anyhow!("no main server set");
        let mut bad_login = false;
        for endpoint in server.split_whitespace() {
            let (pin, record) = match self.dir_call_one(endpoint, &req).await {
                Ok((pin, DirResp::Found(Some(record)))) => (pin, record),
                Ok(_) => {
                    bad_login = true;
                    continue;
                }
                Err(err) => {
                    last = err;
                    continue;
                }
            };
            record.check()?;
            // Directory mirrors may know the username without having its password vault.
            match self.dir_recover_account_key(&pin, &name, password).await {
                Ok(key) => {
                    ensure!(
                        key.public().as_bytes() == &record.owner(),
                        "account changed during login"
                    );
                    return Ok((pin, record, key));
                }
                Err(err) if err.to_string() == BAD_LOGIN => bad_login = true,
                Err(err) => last = err,
            }
        }
        if bad_login {
            bail!(BAD_LOGIN);
        }
        Err(last)
    }

    fn provision_account(
        &self,
        record: &super::DirRecord,
        key: &SecretKey,
        pin: &str,
    ) -> Result<()> {
        let owner = record.owner();
        ensure!(
            key.public().as_bytes() == &owner,
            "account changed during login"
        );
        self.create_space()?;
        self.st.lock().unwrap().store.set_meta("account", &owner)?;
        let display = record.name.trim_end_matches(super::UNLISTED).trim();
        self.set_profile(
            if display.is_empty() {
                &record.username
            } else {
                display
            },
            "",
            0,
        )?;
        self.queue_account_link(key, pin)
    }

    fn queue_account_link(&self, key: &SecretKey, pin: &str) -> Result<()> {
        let me = self.device_id();
        let cert = mycel_crypto::sign_bytes(key, &super::device_cert_msg(&me));
        let proof = mycel_crypto::sign_bytes(key, &super::account_link_msg(&me));
        let relay = pin.split('#').next().unwrap_or_default().to_string();
        let st = self.st.lock().unwrap();
        ensure!(
            st.my_account(me)? == *key.public().as_bytes()
                && st.admin()? == me
                && st.store.meta("recover-link")?.is_none(),
            "this device is already linked"
        );
        st.store.set_meta("devcert", &cert)?;
        self.learn_relays(&st, std::slice::from_ref(&relay))?;
        st.store
            .set_meta("recover-link", &postcard::to_allocvec(&(relay, proof))?)?;
        self.recover_wake.notify_one();
        Ok(())
    }

    /// Stores only the signing authority, encrypted by the separately derived phrase key.
    pub async fn dir_enroll_phrase(&self, server: &str, words: &str) -> Result<()> {
        ensure!(
            self.account() == self.device_id(),
            "account signing key unavailable on this device"
        );
        let (slot, secret) = phrase_keys(words)?;
        let owner = self.device_id();
        let mut data = owner.to_vec();
        data.extend(seal(&secret, self.net.secret_key())?);
        match super::history::get_archive(server, slot).await {
            Ok(existing) if existing.get(..32) != Some(owner.as_slice()) => {
                bail!("this phrase is already used for another account");
            }
            Ok(_) => {}
            Err(e) if e.to_string() == "no text archive for this phrase" => {}
            Err(e) => return Err(e),
        }
        self.put_archive(server, slot, data).await
    }

    /// Restores an account by its enabled phrase without reusing the old device identity.
    pub async fn dir_phrase_login(&self, server: &str, words: &str) -> Result<(String, String)> {
        ensure!(
            !self.st.lock().unwrap().in_space()?,
            "this device is already set up"
        );
        let (slot, secret) = phrase_keys(words)?;
        let first = server
            .split_whitespace()
            .next()
            .context("no main server set")?;
        let (relay, id) = resolve(first).await?;
        let pin = pinned(&relay, &id);
        let data = super::history::get_archive(&pin, slot).await?;
        ensure!(
            data.len() == 32 + VAULT_LEN,
            "invalid account recovery record"
        );
        let owner = data[..32].try_into()?;
        let authority = unseal(&secret, &owner, &data[32..])?;
        let (_, DirResp::Found(Some(record))) =
            self.dir_call_one(&pin, &DirReq::NameOf(owner)).await?
        else {
            bail!("account username is no longer registered");
        };
        record.check()?;
        self.provision_account(&record, &authority, &pin)?;
        Ok((record.username, pin))
    }

    // The first server owns the authentication record and its OPAQUE setup.
    async fn password_connection(&self, server: &str) -> Result<(String, Connection)> {
        let server = server
            .split_whitespace()
            .next()
            .context("no main server set")?;
        let (relay, id) = resolve(server).await?;
        let pin = pinned(&relay, &id);
        let conn = self
            .net
            .connect(EndpointAddr::new(id).with_relay_url(relay), DIR_ALPN)
            .await
            .context("main server unreachable")?;
        Ok((pin, conn))
    }

    /// Enroll this existing account for password-based key recovery on its directory server.
    pub async fn dir_enroll_password(
        &self,
        server: &str,
        name: &str,
        password: &str,
    ) -> Result<String> {
        ensure!(
            (1..=1024).contains(&password.chars().count()),
            "account password must be 1–1024 characters"
        );
        ensure!(
            self.account() == self.device_id(),
            "account signing key unavailable on this device"
        );
        ensure!(
            server
                .split_whitespace()
                .next()
                .is_some_and(|url| url.contains('#')),
            "enrolling a password requires a pinned directory server"
        );
        let name = username(name).context("invalid username")?;
        tokio::time::timeout(DIR_TIMEOUT, async {
            let (pin, conn) = self.password_connection(server).await?;
            let start = ClientRegistration::<Suite>::start(&mut OsRng, password.as_bytes())?;
            let req = DirReq::EnrollPassword(name, start.message.serialize().to_vec());
            let DirResp::PasswordChallenge(owner, challenge) = exchange(&conn, req).await? else {
                bail!("invalid password enrollment response");
            };
            ensure!(owner == self.account(), "name belongs to another account");
            let finish = start.state.finish(
                &mut OsRng,
                password.as_bytes(),
                RegistrationResponse::deserialize(&challenge)?,
                ClientRegistrationFinishParameters::default(),
            )?;
            let vault = Vault {
                registration: finish.message.serialize().to_vec(),
                locked_key: seal(&finish.export_key, self.net.secret_key())?,
            };
            ensure!(
                matches!(exchange(&conn, vault).await?, DirResp::Ok),
                "invalid password enrollment response"
            );
            Ok(pin)
        })
        .await?
    }

    /// Authenticate with the directory and recover the signing authority for the account.
    /// The returned key is for certification, never for opening a second copy of the device.
    pub async fn dir_recover_account_key(
        &self,
        server: &str,
        name: &str,
        password: &str,
    ) -> Result<SecretKey> {
        let name = username(name).context(BAD_LOGIN)?;
        ensure!(
            !password.is_empty() && password.chars().count() <= 1024,
            BAD_LOGIN
        );
        tokio::time::timeout(DIR_TIMEOUT, async {
            let (_, conn) = self.password_connection(server).await?;
            let start = ClientLogin::<Suite>::start(&mut OsRng, password.as_bytes())?;
            let req = DirReq::LoginPassword(name, start.message.serialize().to_vec());
            let DirResp::PasswordChallenge(owner, challenge) = exchange(&conn, req).await? else {
                bail!("invalid password login response");
            };
            let finish = start
                .state
                .finish(
                    &mut OsRng,
                    password.as_bytes(),
                    CredentialResponse::deserialize(&challenge)?,
                    ClientLoginFinishParameters::default(),
                )
                .map_err(|_| anyhow::anyhow!(BAD_LOGIN))?;
            let DirResp::AccountVault(vault) =
                exchange(&conn, finish.message.serialize().to_vec()).await?
            else {
                bail!("invalid password login response");
            };
            unseal(&finish.export_key, &owner, &vault)
        })
        .await?
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::Opts;

    #[tokio::test(flavor = "multi_thread")]
    async fn one_character_password_and_profile_lookup() {
        let server_data = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let anchor = crate::spawn_anchor(&url, server_data.path()).await.unwrap();
        let server = format!("{url}#{}", anchor.dir_id().unwrap());
        let opts = Opts {
            extra_relays: vec![url],
            n0: false,
            ..Opts::default()
        };
        let (n, _rx) = Node::open(data.path(), "7", &opts).await.unwrap();
        n.create_space().unwrap();
        n.dir_register(&server, "short_user").await.unwrap();
        let r = n.dir_name_of(&server, n.account()).await.unwrap().unwrap();
        assert_eq!(r.username, "short_user");
        assert!(
            n.dir_enroll_password(&server, "short_user", "")
                .await
                .is_err()
        );
        n.dir_enroll_password(&server, "short_user", "7")
            .await
            .unwrap();
        let owner = n.account();
        n.close().await;
        let fresh = tempfile::tempdir().unwrap();
        let (other, _rx) = Node::open(fresh.path(), "7", &opts).await.unwrap();
        other
            .dir_password_login(&server, "short_user", "7")
            .await
            .unwrap();
        assert_eq!(other.account(), owner);
        other.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn password_recovers_account_key_from_the_server_with_old_device_offline() {
        let server_data = tempfile::tempdir().unwrap();
        let original_data = tempfile::tempdir().unwrap();
        let new_data = tempfile::tempdir().unwrap();
        let recovery_data = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let anchor = crate::spawn_anchor(&url, server_data.path()).await.unwrap();
        let server = format!("{url}#{}", anchor.dir_id().unwrap());
        let mirror_data = tempfile::tempdir().unwrap();
        let mirror_port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mirror_url = format!("http://127.0.0.1:{mirror_port}");
        let mirror = crate::spawn_anchor(&mirror_url, mirror_data.path())
            .await
            .unwrap();
        let mirror_server = format!("{mirror_url}#{}", mirror.dir_id().unwrap());
        let cluster = format!("{mirror_server} {server}");
        let opts = Opts {
            extra_relays: vec![url, mirror_url],
            n0: false,
            ..Opts::default()
        };
        let (original, _rx) = Node::open(original_data.path(), "local", &opts)
            .await
            .unwrap();
        original.create_space().unwrap();
        original
            .dir_register(&server, "offline_account")
            .await
            .unwrap();
        let account = original.account();
        original
            .dir_enroll_password(&server, "offline_account", "correct test password")
            .await
            .unwrap();
        original
            .dir_register(&mirror_server, "offline_account")
            .await
            .unwrap();
        let words = crate::backup::new_phrase().unwrap();
        original.dir_enroll_phrase(&server, &words).await.unwrap();
        let before_login = original.send_text(&None, "before login", None).unwrap();
        original.close().await;
        drop(original);

        let (new, _rx) = Node::open(new_data.path(), "different local", &opts)
            .await
            .unwrap();
        assert_ne!(new.device_id(), account);
        assert!(
            new.dir_enroll_password(&server, "offline_account", "some other password")
                .await
                .is_err()
        );
        let wrong = new
            .dir_password_login(&server, "offline_account", "some other password")
            .await;
        assert_eq!(wrong.err().unwrap().to_string(), BAD_LOGIN);
        assert!(!new.st.lock().unwrap().in_space().unwrap());
        assert_eq!(
            new.dir_password_login(&cluster, "offline_account", "correct test password")
                .await
                .unwrap(),
            server
        );
        assert_eq!(new.account(), account);
        assert_ne!(new.device_id(), account);
        new.dir_register(&server, "offline_account").await.unwrap();
        let record = new
            .dir_lookup(&server, "offline_account")
            .await
            .unwrap()
            .unwrap();
        assert_eq!((record.owner(), record.key), (account, new.device_id()));
        record.check().unwrap();
        let (recovered, _rx) = Node::open(recovery_data.path(), "recovery local", &opts)
            .await
            .unwrap();
        assert!(
            recovered
                .dir_phrase_login(&server, &crate::backup::new_phrase().unwrap())
                .await
                .is_err()
        );
        let (name, _) = recovered.dir_phrase_login(&server, &words).await.unwrap();
        assert_eq!(name, "offline_account");
        assert_eq!(recovered.account(), account);
        assert_ne!(recovered.device_id(), account);
        recovered.close().await;

        let local = new
            .send_text(&None, "while the account root was offline", None)
            .unwrap();
        // An account signed into on an earlier release has no pending enrollment proof.
        new.st
            .lock()
            .unwrap()
            .store
            .take_meta("recover-link")
            .unwrap();
        assert_eq!(new.account_link_state().unwrap(), Some("required"));
        assert!(
            new.resume_account_link(&cluster, "offline_account", "some other password")
                .await
                .is_err()
        );
        new.resume_account_link(&cluster, "offline_account", "correct test password")
            .await
            .unwrap();
        let (original, _rx) = Node::open(original_data.path(), "local", &opts)
            .await
            .unwrap();
        original.relay_connected().await;
        new.relay_connected().await;
        new.recover_wake.notify_one();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while new
                .st
                .lock()
                .unwrap()
                .store
                .meta("recover-link")
                .unwrap()
                .is_some()
            {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        assert!(original.devices().contains(&new.device_id()));
        assert_eq!(new.account_link_state().unwrap(), None);
        let history = new.history(&None).unwrap();
        assert!(history.iter().any(|e| e.id == before_login.id));
        assert!(history.iter().any(|e| e.id == local.id));

        let to_new = original.send_text(&None, "from original", None).unwrap();
        let to_root = new.send_text(&None, "from recovered", None).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                if new
                    .history(&None)
                    .unwrap()
                    .iter()
                    .any(|e| e.id == to_new.id)
                    && original
                        .history(&None)
                        .unwrap()
                        .iter()
                        .any(|e| e.id == to_root.id)
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        new.close().await;
        original.close().await;
    }
}
