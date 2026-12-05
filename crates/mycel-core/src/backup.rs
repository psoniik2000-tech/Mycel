//! Encrypted backup file `.mycelbak` (DESIGN §10): the history and, optionally, the media of
//! spaces, sealed by a password. A full backup also has the device state (device key, MLS
//! groups, peers, settings), so the restored device carries on as the same one; its first open
//! skips ahead its sending ratchets (see `Node::open`), so it does not reuse the old keys.
//!
//! Format: `MAGIC | salt 16 | nonce prefix 19 | segments`, a segment `u32 LE len | ciphertext`
//! of the STREAM construction (XChaCha20-Poly1305, Argon2id key), so reordering and truncation
//! fail. The plaintext is a run of `u32 LE len | postcard (tag, a, b)` items.
//!
//! Recovery phrase (DESIGN §4.1): 24 BIP-39 words (256 bits) used as the password, normalized by
//! [`phrase`], so a backup file plus the words restore it.

use anyhow::{Context, Result, bail, ensure};
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use mycel_proto::{Event, EventBody};
use mycel_store::Store;
use std::collections::HashSet;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"MYCELBK1";
const SEGMENT: usize = 1 << 20;
const FILE_PART: usize = 256 << 10;
/// Item tags: (SPACE, name, [1] if full), (EVENT, chat, postcard Event),
/// (FILE, media file name, bytes), (STATE, table byte ++ key, value).
const SPACE: u8 = 0;
const EVENT: u8 = 1;
const FILE: u8 = 2;
const STATE: u8 = 3;
/// Meta key set by a full restore: the next `Node::open` skips ahead its sending ratchets.
pub const RESTORED: &str = "restored";
pub const BAD_PASSWORD: &str = "wrong password or damaged backup";
pub const BAD_PHRASE: &str = "not a valid recovery phrase";

/// A new recovery phrase: 24 BIP-39 English words.
pub fn new_phrase() -> Result<String> {
    let mut e = [0u8; 32];
    getrandom::fill(&mut e)?;
    Ok(bip39::Mnemonic::from_entropy(&e)?.to_string())
}

/// Checks typed words (word list, checksum, 24 of them) and returns the phrase normalized:
/// the backup password.
pub fn phrase(words: &str) -> Result<String> {
    let m = bip39::Mnemonic::parse_in(bip39::Language::English, words.to_lowercase())
        .map_err(|_| anyhow::anyhow!(BAD_PHRASE))?;
    ensure!(m.word_count() == 24, BAD_PHRASE);
    Ok(m.to_string())
}

/// The BIP-39 English word list, for autocomplete.
pub fn words() -> &'static [&'static str; 2048] {
    bip39::Language::English.word_list()
}

fn cipher(password: &str, salt: &[u8]) -> Result<XChaCha20Poly1305> {
    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(XChaCha20Poly1305::new(&key.into()))
}

struct Sealer {
    out: BufWriter<std::fs::File>,
    enc: EncryptorBE32<XChaCha20Poly1305>,
    buf: Vec<u8>,
}

impl Sealer {
    fn item(&mut self, tag: u8, a: &[u8], b: &[u8]) -> Result<()> {
        let it = postcard::to_allocvec(&(tag, a, b))?;
        self.buf.extend_from_slice(&(it.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(&it);
        while self.buf.len() >= SEGMENT {
            let rest = self.buf.split_off(SEGMENT);
            let ct = self
                .enc
                .encrypt_next(self.buf.as_slice())
                .map_err(|_| anyhow::anyhow!("encrypt"))?;
            write_segment(&mut self.out, &ct)?;
            self.buf = rest;
        }
        Ok(())
    }

    fn finish(self) -> Result<()> {
        let mut out = self.out;
        let ct = self
            .enc
            .encrypt_last(self.buf.as_slice())
            .map_err(|_| anyhow::anyhow!("encrypt"))?;
        write_segment(&mut out, &ct)?;
        out.flush()?;
        out.into_inner()?.sync_all()?;
        Ok(())
    }
}

fn write_segment(out: &mut impl Write, ct: &[u8]) -> Result<()> {
    out.write_all(&(ct.len() as u32).to_le_bytes())?;
    Ok(out.write_all(ct)?)
}

/// Writes a backup of `spaces` — (name, data folder, store password) — to `out`.
/// `media`: also the media files this device has (blob ciphertext; the keys are in the events).
/// `full`: also the device state, so the restore continues the chats.
pub fn write(
    out: &Path,
    password: &str,
    spaces: &[(&str, &Path, &str)],
    media: bool,
    full: bool,
) -> Result<()> {
    write_file(out, password, spaces, media, full, false)
}

/// Writes a server backup with text and the metadata needed to display it.
pub fn write_text(out: &Path, phrase: &str, space: (&str, &Path, &str)) -> Result<()> {
    write_file(out, phrase, &[space], false, false, true)
}

fn write_file(
    out: &Path,
    password: &str,
    spaces: &[(&str, &Path, &str)],
    media: bool,
    full: bool,
    text_only: bool,
) -> Result<()> {
    let res = write_inner(out, password, spaces, media, full, text_only);
    if res.is_err() {
        let _ = std::fs::remove_file(out);
    }
    res
}

fn write_inner(
    out: &Path,
    password: &str,
    spaces: &[(&str, &Path, &str)],
    media: bool,
    full: bool,
    text_only: bool,
) -> Result<()> {
    let mut salt = [0u8; 16];
    let mut nonce = [0u8; 19];
    getrandom::fill(&mut salt)?;
    getrandom::fill(&mut nonce)?;
    let mut f = BufWriter::new(std::fs::File::create(out)?);
    f.write_all(MAGIC)?;
    f.write_all(&salt)?;
    f.write_all(&nonce)?;
    let mut s = Sealer {
        out: f,
        enc: EncryptorBE32::from_aead(cipher(password, &salt)?, (&nonce).into()),
        buf: Vec::new(),
    };
    for (name, dir, pw) in spaces {
        let store = Store::open(dir, pw).with_context(|| format!("space «{name}»"))?;
        s.item(SPACE, name.as_bytes(), if full { &[1] } else { &[] })?;
        if full {
            for (t, k, v) in store.state_rows()? {
                s.item(STATE, &[&[t], k.as_slice()].concat(), &v)?;
            }
        }
        let events = store.all_events()?;
        if text_only {
            let parsed: Vec<Event> = events
                .iter()
                .map(|(_, ev)| postcard::from_bytes(ev))
                .collect::<postcard::Result<_>>()?;
            let deleted: HashSet<_> = parsed
                .iter()
                .filter_map(|e| match &e.body {
                    EventBody::Delete { target } => Some(*target),
                    _ => None,
                })
                .collect();
            let text: HashSet<_> = parsed
                .iter()
                .filter(|e| {
                    e.body.ttl_secs() == 0
                        && matches!(e.body.msg(), EventBody::Text { .. })
                        && !deleted.contains(&e.id)
                })
                .map(|e| e.id)
                .collect();
            for ((chat, bytes), e) in events.iter().zip(parsed) {
                if text.contains(&e.id)
                    || matches!(
                        e.body,
                        EventBody::Profile { .. } | EventBody::Account { .. }
                    )
                    || matches!(e.body, EventBody::Edit { target, .. } if text.contains(&target))
                {
                    s.item(EVENT, chat, bytes)?;
                }
            }
        } else {
            for (chat, ev) in events {
                s.item(EVENT, &chat, &ev)?;
            }
        }
        drop(store);
        if !media {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(dir.join("media")) else {
            continue;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // Encrypted `<hash>` files (Node::media_enc) and 0.3 plaintext ones; `.part`/`.new` are half-written.
            if !e.file_type()?.is_file() || name.ends_with(".part") || name.ends_with(".new") {
                continue;
            }
            let mut r = std::fs::File::open(e.path())?;
            let mut part = vec![0u8; FILE_PART];
            loop {
                let n = r.read(&mut part)?;
                if n == 0 {
                    break;
                }
                s.item(FILE, name.as_bytes(), &part[..n])?;
            }
        }
    }
    s.finish()
}

/// Restores a backup: for each space calls `space(name, full)` for an empty data folder and
/// fills it, the store keyed by `store_password`. Returns the restored spaces' names.
/// A wrong password fails before `space` is called.
pub fn restore(
    file: &Path,
    password: &str,
    store_password: &str,
    mut space: impl FnMut(&str, bool) -> Result<PathBuf>,
) -> Result<Vec<String>> {
    let mut f = BufReader::new(std::fs::File::open(file)?);
    let mut head = [0u8; 8 + 16 + 19];
    f.read_exact(&mut head).context("not a Mycel backup")?;
    ensure!(&head[..8] == MAGIC, "not a Mycel backup");
    let nonce: [u8; 19] = head[24..].try_into()?;
    let mut dec = Some(DecryptorBE32::from_aead(
        cipher(password, &head[8..24])?,
        (&nonce).into(),
    ));
    let mut buf = Vec::new();
    let mut cur: Option<(Store, PathBuf)> = None;
    let mut names = vec![];
    let mut next = read_segment(&mut f)?.context(BAD_PASSWORD)?;
    loop {
        let after = read_segment(&mut f)?;
        let pt = match (&after, dec.take()) {
            (None, Some(d)) => d.decrypt_last(next.as_slice()),
            (Some(_), Some(mut d)) => {
                let r = d.decrypt_next(next.as_slice());
                dec = Some(d);
                r
            }
            (_, None) => unreachable!(),
        }
        .map_err(|_| anyhow::anyhow!(BAD_PASSWORD))?;
        buf.extend_from_slice(&pt);
        let mut at = 0;
        while buf.len() >= at + 4 {
            let len = u32::from_le_bytes(buf[at..at + 4].try_into()?) as usize;
            if buf.len() < at + 4 + len {
                break;
            }
            let (tag, a, b): (u8, Vec<u8>, Vec<u8>) =
                postcard::from_bytes(&buf[at + 4..at + 4 + len])?;
            at += 4 + len;
            match tag {
                SPACE => {
                    let name = String::from_utf8(a)?;
                    let full = b == [1];
                    let dir = space(&name, full)?;
                    let store = Store::open(&dir, store_password)?;
                    if full {
                        store.set_meta(RESTORED, &[1])?;
                    }
                    cur = Some((store, dir));
                    names.push(name);
                }
                EVENT => {
                    let (store, _) = cur.as_ref().context("damaged backup")?;
                    let ev: Event = postcard::from_bytes(&b)?;
                    store.insert_event(&ev.id, &a, ev.lamport, ev.timestamp_ms, &b)?;
                }
                STATE => {
                    let (store, _) = cur.as_ref().context("damaged backup")?;
                    let (t, k) = a.split_first().context("damaged backup")?;
                    store.put_state_row(*t, k, &b)?;
                }
                FILE => {
                    let (_, dir) = cur.as_ref().context("damaged backup")?;
                    let name = String::from_utf8(a)?;
                    // Only a bare file name: the backup is untrusted input.
                    let name = Path::new(&name).file_name().context("bad file name")?;
                    std::fs::create_dir_all(dir.join("media"))?;
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(dir.join("media").join(name))?
                        .write_all(&b)?;
                }
                _ => bail!("damaged backup"),
            }
        }
        buf.drain(..at);
        match after {
            Some(s) => next = s,
            None => break,
        }
    }
    ensure!(buf.is_empty(), "damaged backup");
    Ok(names)
}

fn read_segment(f: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match f.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let len = u32::from_le_bytes(len) as usize;
    // An encrypted segment is SEGMENT plus the 16-byte tag at most.
    ensure!(len <= SEGMENT + 16, "damaged backup");
    let mut ct = vec![0u8; len];
    f.read_exact(&mut ct).context("damaged backup")?;
    Ok(Some(ct))
}
