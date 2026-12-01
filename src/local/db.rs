use anyhow::{Context, Result};
use chrono::Utc;
use parking_lot::Mutex;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Card {
    pub tag_uid: String,
    pub member_id: String,
    pub member_name: String,
    pub member_photo_url: Option<String>,
    pub subscription_expires_at: Option<i64>, // Unix timestamp
    pub access_allowed: bool,
    pub synced_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccessLogEntry {
    pub id: Option<i64>,
    pub tag_uid: String,
    pub member_id: Option<String>,
    pub member_name: Option<String>,
    pub scanned_at: i64,
    pub result: String, // 'GRANTED' | 'DENIED'
    pub reason: Option<String>,
    pub source: String, // 'VPS' | 'LOCAL_FALLBACK'
    pub door_opened: bool,
    pub synced: bool,
}

#[derive(Clone)]
pub struct LocalDatabase {
    conn: Arc<Mutex<Connection>>,
}

impl LocalDatabase {
    pub fn open(path: &str) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("Impossibile aprire il database SQLite: {}", path))?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init_tables()?;
        Ok(db)
    }

    fn init_tables(&self) -> Result<()> {
        let conn = self.conn.lock();

        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS cards (
                tag_uid                 TEXT PRIMARY KEY,
                member_id               TEXT NOT NULL,
                member_name             TEXT NOT NULL,
                member_photo_url        TEXT,
                subscription_expires_at INTEGER,
                access_allowed          BOOLEAN NOT NULL DEFAULT 1,
                synced_at               INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS access_log (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                tag_uid     TEXT NOT NULL,
                member_id   TEXT,
                member_name TEXT,
                scanned_at  INTEGER NOT NULL,
                result      TEXT NOT NULL,
                reason      TEXT,
                source      TEXT NOT NULL,
                door_opened BOOLEAN NOT NULL DEFAULT 0,
                synced      BOOLEAN NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS scan_dedup (
                tag_uid    TEXT NOT NULL,
                scanned_at INTEGER NOT NULL,
                PRIMARY KEY (tag_uid, scanned_at)
            );

            CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;

        tracing::info!("Database SQLite inizializzato con successo.");
        Ok(())
    }

    pub fn is_duplicate_scan(&self, tag_uid: &str, dedup_window_seconds: u64) -> Result<bool> {
        let conn = self.conn.lock();
        let now = Utc::now().timestamp();
        let threshold = now - (dedup_window_seconds as i64);

        // Pulizia vecchi scan_dedup
        let _ = conn.execute("DELETE FROM scan_dedup WHERE scanned_at < ?1", params![threshold - 3600]);

        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM scan_dedup WHERE tag_uid = ?1 AND scanned_at >= ?2",
            params![tag_uid, threshold],
            |row| row.get(0),
        )?;

        if count > 0 {
            return Ok(true);
        }

        conn.execute(
            "INSERT INTO scan_dedup (tag_uid, scanned_at) VALUES (?1, ?2)",
            params![tag_uid, now],
        )?;

        Ok(false)
    }

    pub fn lookup_card(&self, tag_uid: &str) -> Result<Option<Card>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT tag_uid, member_id, member_name, member_photo_url, subscription_expires_at, access_allowed, synced_at 
             FROM cards WHERE tag_uid = ?1",
        )?;

        let mut rows = stmt.query(params![tag_uid])?;
        if let Some(row) = rows.next()? {
            Ok(Some(Card {
                tag_uid: row.get(0)?,
                member_id: row.get(1)?,
                member_name: row.get(2)?,
                member_photo_url: row.get(3)?,
                subscription_expires_at: row.get(4)?,
                access_allowed: row.get(5)?,
                synced_at: row.get(6)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn upsert_card(&self, card: &Card) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO cards (tag_uid, member_id, member_name, member_photo_url, subscription_expires_at, access_allowed, synced_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(tag_uid) DO UPDATE SET
                member_id = excluded.member_id,
                member_name = excluded.member_name,
                member_photo_url = excluded.member_photo_url,
                subscription_expires_at = excluded.subscription_expires_at,
                access_allowed = excluded.access_allowed,
                synced_at = excluded.synced_at
            "#,
            params![
                card.tag_uid,
                card.member_id,
                card.member_name,
                card.member_photo_url,
                card.subscription_expires_at,
                card.access_allowed,
                card.synced_at
            ],
        )?;
        Ok(())
    }

    pub fn upsert_cards_batch(&self, cards: &[Card]) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut count = 0;
        {
            let mut stmt = tx.prepare_cached(
                r#"
                INSERT INTO cards (tag_uid, member_id, member_name, member_photo_url, subscription_expires_at, access_allowed, synced_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(tag_uid) DO UPDATE SET
                    member_id = excluded.member_id,
                    member_name = excluded.member_name,
                    member_photo_url = excluded.member_photo_url,
                    subscription_expires_at = excluded.subscription_expires_at,
                    access_allowed = excluded.access_allowed,
                    synced_at = excluded.synced_at
                "#,
            )?;

            for card in cards {
                stmt.execute(params![
                    card.tag_uid,
                    card.member_id,
                    card.member_name,
                    card.member_photo_url,
                    card.subscription_expires_at,
                    card.access_allowed,
                    card.synced_at
                ])?;
                count += 1;
            }
        }
        tx.commit()?;
        Ok(count)
    }

    pub fn count_cards(&self) -> Result<i64> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM cards", [], |row| row.get(0))?;
        Ok(count)
    }

    pub fn log_access(&self, entry: &AccessLogEntry) -> Result<i64> {
        let conn = self.conn.lock();
        conn.execute(
            r#"
            INSERT INTO access_log (tag_uid, member_id, member_name, scanned_at, result, reason, source, door_opened, synced)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
            "#,
            params![
                entry.tag_uid,
                entry.member_id,
                entry.member_name,
                entry.scanned_at,
                entry.result,
                entry.reason,
                entry.source,
                entry.door_opened,
                entry.synced
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_last_scans(&self, limit: u32) -> Result<Vec<AccessLogEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            r#"
            SELECT id, tag_uid, member_id, member_name, scanned_at, result, reason, source, door_opened, synced
            FROM access_log ORDER BY id DESC LIMIT ?1
            "#,
        )?;

        let rows = stmt.query_map(params![limit], |row| {
            Ok(AccessLogEntry {
                id: Some(row.get(0)?),
                tag_uid: row.get(1)?,
                member_id: row.get(2)?,
                member_name: row.get(3)?,
                scanned_at: row.get(4)?,
                result: row.get(5)?,
                reason: row.get(6)?,
                source: row.get(7)?,
                door_opened: row.get(8)?,
                synced: row.get(9)?,
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn get_unsynced_scans(&self, limit: u32) -> Result<Vec<AccessLogEntry>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            r#"
            SELECT id, tag_uid, member_id, member_name, scanned_at, result, reason, source, door_opened, synced
            FROM access_log WHERE synced = 0 ORDER BY id ASC LIMIT ?1
            "#,
        )?;

        let rows = stmt.query_map(params![limit], |row| {
            Ok(AccessLogEntry {
                id: Some(row.get(0)?),
                tag_uid: row.get(1)?,
                member_id: row.get(2)?,
                member_name: row.get(3)?,
                scanned_at: row.get(4)?,
                result: row.get(5)?,
                reason: row.get(6)?,
                source: row.get(7)?,
                door_opened: row.get(8)?,
                synced: row.get(9)?,
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    pub fn count_unsynced_scans(&self) -> Result<i64> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM access_log WHERE synced = 0",
            [],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    pub fn mark_scans_synced(&self, ids: &[i64]) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut count = 0;
        {
            let mut stmt = tx.prepare_cached("UPDATE access_log SET synced = 1 WHERE id = ?1")?;
            for id in ids {
                count += stmt.execute(params![id])?;
            }
        }
        tx.commit()?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_db_flow() {
        let db = LocalDatabase::open(":memory:").expect("Open in-memory db");

        // 1. Inserimento carta
        let card = Card {
            tag_uid: "ABCD1234".to_string(),
            member_id: "uuid-123".to_string(),
            member_name: "Mario Rossi".to_string(),
            member_photo_url: None,
            subscription_expires_at: Some(Utc::now().timestamp() + 3600),
            access_allowed: true,
            synced_at: Utc::now().timestamp(),
        };
        db.upsert_card(&card).expect("Upsert card");

        // 2. Lookup carta
        let found = db.lookup_card("ABCD1234").expect("Lookup card");
        assert!(found.is_some());
        let c = found.unwrap();
        assert_eq!(c.member_name, "Mario Rossi");

        // 3. Test dedup
        let is_dup1 = db.is_duplicate_scan("ABCD1234", 5).expect("Dedup check 1");
        assert!(!is_dup1);
        let is_dup2 = db.is_duplicate_scan("ABCD1234", 5).expect("Dedup check 2");
        assert!(is_dup2);

        // 4. Log access
        let log_id = db.log_access(&AccessLogEntry {
            id: None,
            tag_uid: "ABCD1234".to_string(),
            member_id: Some("uuid-123".to_string()),
            member_name: Some("Mario Rossi".to_string()),
            scanned_at: Utc::now().timestamp(),
            result: "GRANTED".to_string(),
            reason: None,
            source: "VPS".to_string(),
            door_opened: true,
            synced: true,
        }).expect("Log access");
        assert!(log_id > 0);

        let scans = db.get_last_scans(10).expect("Get last scans");
        assert_eq!(scans.len(), 1);
        assert_eq!(scans[0].member_name.as_deref(), Some("Mario Rossi"));
    }
}
