//! Encrypted local storage (DESIGN.md §10).

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// (table, key column, value column, key type) of the device state in a full backup.
const STATE_TABLES: [(&str, &str, &str, &str); 3] = [
    ("meta", "k", "v", "TEXT"),
    ("mls", "k", "v", "BLOB"),
    ("peers", "id", "addr", "BLOB"),
];

/// (table index, key, value) from [`Store::state_rows`].
pub type StateRow = (u8, Vec<u8>, Vec<u8>);

pub struct Store {
    db: Connection,
}

impl Store {
    /// Opens (or creates) `dir/mycel.db`, keyed by Argon2id(password, salt).
    /// The app keeps the password in the OS keystore (DPAPI / Android Keystore).
    pub fn open(dir: &Path, password: &str) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let hex = derive(dir, password)?;
        let db = Connection::open(dir.join("mycel.db"))?;
        db.pragma_update(None, "key", format!("x'{hex}'"))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS events (
                 id BLOB PRIMARY KEY, lamport INTEGER NOT NULL, ts INTEGER NOT NULL, data BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS envelopes (id BLOB PRIMARY KEY, data BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS peers (id BLOB PRIMARY KEY, addr BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS mls (k BLOB PRIMARY KEY, v BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS dropped (
                 id BLOB PRIMARY KEY, grp BLOB NOT NULL, ts INTEGER NOT NULL);",
        )
        .context("wrong password or corrupt database")?;
        // Receive time for retention (§7.3); fails harmlessly once the column exists.
        if db
            .execute(
                "ALTER TABLE envelopes ADD COLUMN ts INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .is_ok()
        {
            db.execute("UPDATE envelopes SET ts = ?1", [now_ms()])?;
        }
        // Chat of an event: empty = the space chat, else the 1:1 partner's device id.
        let _ = db.execute(
            "ALTER TABLE events ADD COLUMN chat BLOB NOT NULL DEFAULT x''",
            [],
        );
        // Envelope an event came in (receipts only), so a superseded receipt can drop it too.
        let _ = db.execute("ALTER TABLE events ADD COLUMN env BLOB", []);
        Ok(Self { db })
    }

    /// Re-encrypts the database under a new password (the salt stays).
    pub fn rekey(&self, dir: &Path, password: &str) -> Result<()> {
        self.db
            .pragma_update(None, "rekey", format!("x'{}'", derive(dir, password)?))?;
        Ok(())
    }

    pub fn meta(&self, k: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .db
            .query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, k: &str, v: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO meta (k, v) VALUES (?1, ?2)",
            params![k, v],
        )?;
        Ok(())
    }

    /// Deletes the key; true if it existed (one-time tokens).
    pub fn take_meta(&self, k: &str) -> Result<bool> {
        Ok(self.db.execute("DELETE FROM meta WHERE k = ?1", [k])? == 1)
    }

    /// The MLS store rows. A whole-store dump of older versions (meta `mls`, read by `legacy`)
    /// moves into the table once, in the same transaction that drops it.
    pub fn mls_rows(
        &self,
        legacy: impl FnOnce(&[u8]) -> Result<Vec<(Vec<u8>, Vec<u8>)>>,
    ) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let tx = self.db.unchecked_transaction()?;
        if let Some(dump) = self.meta("mls")? {
            let empty: bool =
                tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM mls)", [], |r| r.get(0))?;
            if empty {
                for (k, v) in legacy(&dump)? {
                    tx.execute("INSERT INTO mls (k, v) VALUES (?1, ?2)", params![k, v])?;
                }
            }
            tx.execute("DELETE FROM meta WHERE k = 'mls'", [])?;
        }
        let rows = tx
            .prepare("SELECT k, v FROM mls")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok(rows)
    }

    /// Writes changed MLS rows and drops deleted ones, all or nothing.
    /// Device state for a full backup: rows of `meta`, `mls` and `peers` (key, value), read in
    /// one transaction so the MLS state matches the device key and group ids.
    pub fn state_rows(&self) -> Result<Vec<StateRow>> {
        let tx = self.db.unchecked_transaction()?;
        let mut out = vec![];
        for (i, (t, kc, vc, _)) in STATE_TABLES.iter().enumerate() {
            let mut st = tx.prepare(&format!("SELECT CAST({kc} AS BLOB), {vc} FROM {t}"))?;
            let rows = st.query_map([], |r| Ok((i as u8, r.get(0)?, r.get(1)?)))?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    /// Puts a row from [`Store::state_rows`] back.
    pub fn put_state_row(&self, table: u8, k: &[u8], v: &[u8]) -> Result<()> {
        let (t, kc, vc, kt) = STATE_TABLES.get(table as usize).context("bad table")?;
        self.db.execute(
            &format!("INSERT OR REPLACE INTO {t} ({kc}, {vc}) VALUES (CAST(?1 AS {kt}), ?2)"),
            params![k, v],
        )?;
        Ok(())
    }

    pub fn mls_write(&self, put: &[(&[u8], &[u8])], del: &[&[u8]]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for (k, v) in put {
            tx.execute(
                "INSERT OR REPLACE INTO mls (k, v) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }
        for k in del {
            tx.execute("DELETE FROM mls WHERE k = ?1", [k])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_envelope(&self, id: &[u8], data: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO envelopes (id, data, ts) VALUES (?1, ?2, ?3)",
            params![id, data, now_ms()],
        )?;
        Ok(())
    }

    /// Stored or dropped (`drop_envelope`): either way not to be taken again.
    pub fn has_envelope(&self, id: &[u8]) -> Result<bool> {
        Ok(self
            .db
            .query_row(
                "SELECT 1 FROM envelopes WHERE id = ?1 UNION ALL SELECT 1 FROM dropped WHERE id = ?1",
                [id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// All (id, data) envelopes.
    pub fn envelopes(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut st = self.db.prepare("SELECT id, data FROM envelopes")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletes an envelope but remembers its id and group (`dropped`).
    pub fn drop_envelope(&self, id: &[u8], group: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT OR IGNORE INTO dropped (id, grp, ts) SELECT id, ?2, ts FROM envelopes WHERE id = ?1",
            params![id, group],
        )?;
        self.db
            .execute("DELETE FROM envelopes WHERE id = ?1", [id])?;
        Ok(())
    }

    /// (id, group) of every dropped envelope.
    pub fn dropped(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut st = self.db.prepare("SELECT id, grp FROM dropped")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records the envelope an event came in.
    pub fn set_event_env(&self, event: &[u8], env: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE events SET env = ?2 WHERE id = ?1",
            params![event, env],
        )?;
        Ok(())
    }

    /// (id, data) of the envelope an event came in, if known and still stored.
    pub fn event_env(&self, event: &[u8]) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .db
            .query_row(
                "SELECT n.id, n.data FROM events e JOIN envelopes n ON n.id = e.env WHERE e.id = ?1",
                [event],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    /// Returns false if the event was already stored.
    pub fn insert_event(
        &self,
        id: &[u8],
        chat: &[u8],
        lamport: u64,
        ts: u64,
        data: &[u8],
    ) -> Result<bool> {
        let n = self.db.execute(
            "INSERT OR IGNORE INTO events (id, chat, lamport, ts, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, chat, lamport as i64, ts as i64, data],
        )?;
        Ok(n == 1)
    }

    /// Moves every event of chat `from` to chat `to` (a partner's device turned out to be one
    /// device of an account, §4.4).
    pub fn move_chat(&self, from: &[u8], to: &[u8]) -> Result<()> {
        self.db.execute(
            "UPDATE events SET chat = ?1 WHERE chat = ?2",
            params![to, from],
        )?;
        Ok(())
    }

    /// (chat, data) of an event.
    pub fn event(&self, id: &[u8]) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        Ok(self
            .db
            .query_row("SELECT chat, data FROM events WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?)
    }

    /// Removes an event; returns its data if it was here.
    pub fn take_event(&self, id: &[u8]) -> Result<Option<Vec<u8>>> {
        let data = self
            .db
            .query_row("SELECT data FROM events WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        self.db.execute("DELETE FROM events WHERE id = ?1", [id])?;
        Ok(data)
    }

    /// Events of one chat, oldest first.
    pub fn events(&self, chat: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut st = self
            .db
            .prepare("SELECT data FROM events WHERE chat = ?1 ORDER BY lamport, ts, id")?;
        let rows = st.query_map([chat], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// (chat, data) of every event, oldest first.
    pub fn all_events(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut st = self
            .db
            .prepare("SELECT chat, data FROM events ORDER BY lamport, ts, id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Chats that have events.
    pub fn chats(&self) -> Result<Vec<Vec<u8>>> {
        let mut st = self.db.prepare("SELECT DISTINCT chat FROM events")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// (id, lamport) of the latest event of a chat.
    pub fn head(&self, chat: &[u8]) -> Result<Option<(Vec<u8>, u64)>> {
        Ok(self
            .db
            .query_row(
                "SELECT id, lamport FROM events WHERE chat = ?1 ORDER BY lamport DESC, ts DESC LIMIT 1",
                [chat],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)),
            )
            .optional()?)
    }

    /// Deletes envelopes received and events written before `before_ms` (anchor retention).
    pub fn prune(&self, before_ms: i64) -> Result<usize> {
        Ok(self
            .db
            .execute("DELETE FROM envelopes WHERE ts < ?1", [before_ms])?
            + self
                .db
                .execute("DELETE FROM dropped WHERE ts < ?1", [before_ms])?
            + self
                .db
                .execute("DELETE FROM events WHERE ts < ?1", [before_ms])?)
    }

    pub fn upsert_peer(&self, id: &[u8], addr: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO peers (id, addr) VALUES (?1, ?2)",
            params![id, addr],
        )?;
        Ok(())
    }

    pub fn has_peer(&self, id: &[u8]) -> Result<bool> {
        Ok(self
            .db
            .query_row("SELECT 1 FROM peers WHERE id = ?1", [id], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn peer(&self, id: &[u8]) -> Result<Vec<u8>> {
        Ok(self
            .db
            .query_row("SELECT addr FROM peers WHERE id = ?1", [id], |r| r.get(0))?)
    }

    pub fn peers(&self) -> Result<Vec<Vec<u8>>> {
        let mut st = self.db.prepare("SELECT addr FROM peers")?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Hex SQLCipher key: Argon2id(password, `dir/salt`), the salt made on first use.
fn derive(dir: &Path, password: &str) -> Result<String> {
    let salt_path = dir.join("salt");
    let salt = match std::fs::read(&salt_path) {
        Ok(s) => s,
        Err(_) => {
            let mut s = vec![0u8; 16];
            getrandom::fill(&mut s).map_err(|e| anyhow::anyhow!("rng: {e}"))?;
            std::fs::write(&salt_path, &s)?;
            s
        }
    };
    let mut key = [0u8; 32];
    argon2::Argon2::default()
        .hash_password_into(password.as_bytes(), &salt, &mut key)
        .map_err(|e| anyhow::anyhow!("argon2: {e}"))?;
    Ok(key.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_and_rejects_wrong_password() {
        let dir = std::env::temp_dir().join(format!("mycel-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let s = Store::open(&dir, "pw").unwrap();
            assert!(s.insert_event(b"a", b"", 1, 1, b"x").unwrap());
            assert!(!s.insert_event(b"a", b"", 1, 1, b"x").unwrap());
            assert!(s.insert_event(b"b", b"dm", 2, 1, b"y").unwrap());
        }
        let s = Store::open(&dir, "pw").unwrap();
        assert_eq!(s.events(b"").unwrap(), vec![b"x".to_vec()]);
        assert_eq!(
            s.event(b"b").unwrap(),
            Some((b"dm".to_vec(), b"y".to_vec()))
        );
        drop(s);
        assert!(Store::open(&dir, "bad").is_err());
        let s = Store::open(&dir, "pw").unwrap();
        s.insert_envelope(b"e", b"y").unwrap();
        assert_eq!(s.prune(2).unwrap(), 2); // old events ts=1 go, fresh envelope stays
        assert_eq!(s.prune(now_ms() + 1).unwrap(), 1);
        assert!(s.envelopes().unwrap().is_empty());
        s.set_meta("k", b"v").unwrap();
        s.rekey(&dir, "new").unwrap();
        drop(s);
        assert!(Store::open(&dir, "pw").is_err());
        let s = Store::open(&dir, "new").unwrap();
        assert_eq!(s.meta("k").unwrap(), Some(b"v".to_vec()));
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mls_rows_and_legacy_dump() {
        let dir = std::env::temp_dir().join(format!("mycel-mls-{}", now_ms()));
        let s = Store::open(&dir, "pw").unwrap();
        // An older version's dump moves into rows once; its decoder runs only then.
        s.set_meta("mls", b"ab").unwrap();
        let legacy = |d: &[u8]| Ok(vec![(d[..1].to_vec(), d[1..].to_vec())]);
        assert_eq!(
            s.mls_rows(legacy).unwrap(),
            vec![(b"a".to_vec(), b"b".to_vec())]
        );
        assert!(s.meta("mls").unwrap().is_none());
        let rows = s.mls_rows(|_| unreachable!()).unwrap();
        assert_eq!(rows, vec![(b"a".to_vec(), b"b".to_vec())]);
        // A broken dump fails without losing it.
        s.mls_write(&[], &[b"a"]).unwrap();
        s.set_meta("mls", b"x").unwrap();
        assert!(s.mls_rows(|_| anyhow::bail!("bad")).is_err());
        assert!(s.meta("mls").unwrap().is_some());
        s.take_meta("mls").unwrap();
        // Rows change one by one.
        s.mls_write(&[(b"a", b"c"), (b"d", b"e")], &[]).unwrap();
        s.mls_write(&[], &[b"d"]).unwrap();
        drop(s);
        let s = Store::open(&dir, "pw").unwrap();
        assert_eq!(
            s.mls_rows(|_| unreachable!()).unwrap(),
            vec![(b"a".to_vec(), b"c".to_vec())]
        );
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
