use crate::protocol::DevicePermissions;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    pub pubkey_spki_b64: String,
    pub permissions: DevicePermissions,
    pub paired_at_ms: i64,
    pub last_seen_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub id: i64,
    pub ts_ms: i64,
    pub device_id: Option<String>,
    pub cmd_id: Option<String>,
    pub action: String,
    pub transport: String,
    pub ok: bool,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllowlistedApp {
    pub app_id: String,
    pub title: String,
    pub executable_path: String,
    pub sha256: Option<String>,
    pub approved_at_ms: i64,
}

/// Persistent SQLite store owned strictly by `vertex-remote`.
/// Holds PC settings, paired device keys, persisted replay cache, audit log, and Rust-owned app allowlist.
pub struct RemoteStore {
    conn: Connection,
}

impl RemoteStore {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let conn = Connection::open(path)?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.init_schema()?;
        Ok(store)
    }

    fn init_schema(&self) -> Result<(), StoreError> {
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;

            CREATE TABLE IF NOT EXISTS kv (
                key TEXT PRIMARY KEY,
                value BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS paired_devices (
                device_id TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                pubkey_spki_b64 TEXT NOT NULL,
                permissions_json TEXT NOT NULL,
                paired_at_ms INTEGER NOT NULL,
                last_seen_ms INTEGER,
                revoked_at_ms INTEGER
            );

            CREATE TABLE IF NOT EXISTS seen_commands (
                cmd_id TEXT PRIMARY KEY,
                expires_at_ms INTEGER NOT NULL,
                seen_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_seen_commands_expires ON seen_commands(expires_at_ms);

            CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                device_id TEXT,
                cmd_id TEXT,
                action TEXT NOT NULL,
                transport TEXT NOT NULL,
                ok INTEGER NOT NULL,
                detail TEXT
            );

            CREATE TABLE IF NOT EXISTS app_allowlist (
                app_id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                executable_path TEXT NOT NULL,
                sha256 TEXT,
                approved_at_ms INTEGER NOT NULL
            );
            ",
        )?;
        Ok(())
    }

    // --- KV (identity key, TLS cert, enabled flag, pc_id) ---

    pub fn get_kv(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let val = self
            .conn
            .query_row("SELECT value FROM kv WHERE key = ?1", params![key], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(val)
    }

    pub fn set_kv(&self, key: &str, value: &[u8]) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO kv (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
    }

    // --- Paired Devices ---

    pub fn upsert_device(&self, dev: &PairedDevice) -> Result<(), StoreError> {
        let perm_json = serde_json::to_string(&dev.permissions)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO paired_devices
             (device_id, device_name, pubkey_spki_b64, permissions_json, paired_at_ms, last_seen_ms, revoked_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                dev.device_id,
                dev.device_name,
                dev.pubkey_spki_b64,
                perm_json,
                dev.paired_at_ms,
                dev.last_seen_ms,
                dev.revoked_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn get_device(&self, device_id: &str) -> Result<Option<PairedDevice>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT device_id, device_name, pubkey_spki_b64, permissions_json, paired_at_ms, last_seen_ms, revoked_at_ms
                 FROM paired_devices WHERE device_id = ?1",
                params![device_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((id, name, pk, pj, paired_at, last_seen, revoked_at)) => Ok(Some(PairedDevice {
                device_id: id,
                device_name: name,
                pubkey_spki_b64: pk,
                permissions: serde_json::from_str(&pj)?,
                paired_at_ms: paired_at,
                last_seen_ms: last_seen,
                revoked_at_ms: revoked_at,
            })),
            None => Ok(None),
        }
    }

    pub fn list_devices(&self) -> Result<Vec<PairedDevice>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT device_id, device_name, pubkey_spki_b64, permissions_json, paired_at_ms, last_seen_ms, revoked_at_ms
             FROM paired_devices ORDER BY paired_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (id, name, pk, pj, paired_at, last_seen, revoked_at) = item?;
            out.push(PairedDevice {
                device_id: id,
                device_name: name,
                pubkey_spki_b64: pk,
                permissions: serde_json::from_str(&pj)?,
                paired_at_ms: paired_at,
                last_seen_ms: last_seen,
                revoked_at_ms: revoked_at,
            });
        }
        Ok(out)
    }

    pub fn revoke_device(&self, device_id: &str, now_ms: i64) -> Result<bool, StoreError> {
        let changed = self.conn.execute(
            "UPDATE paired_devices SET revoked_at_ms = ?1 WHERE device_id = ?2 AND revoked_at_ms IS NULL",
            params![now_ms, device_id],
        )?;
        Ok(changed > 0)
    }

    pub fn touch_device(&self, device_id: &str, now_ms: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE paired_devices SET last_seen_ms = ?1 WHERE device_id = ?2",
            params![now_ms, device_id],
        )?;
        Ok(())
    }

    // --- Persisted Replay Cache ---

    /// Atomically checks & records a `cmd_id`. Returns `true` if fresh, `false` if replayed/duplicate.
    pub fn record_command_id(
        &self,
        cmd_id: &str,
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<bool, StoreError> {
        let inserted = self.conn.execute(
            "INSERT OR IGNORE INTO seen_commands (cmd_id, expires_at_ms, seen_at_ms) VALUES (?1, ?2, ?3)",
            params![cmd_id, expires_at_ms, now_ms],
        )?;
        Ok(inserted > 0)
    }

    pub fn prune_expired_commands(&self, cutoff_ms: i64) -> Result<usize, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM seen_commands WHERE expires_at_ms < ?1",
            params![cutoff_ms],
        )?;
        Ok(deleted)
    }

    // --- Audit Log ---

    pub fn append_audit(
        &self,
        ts_ms: i64,
        device_id: Option<&str>,
        cmd_id: Option<&str>,
        action: &str,
        transport: &str,
        ok: bool,
        detail: Option<&str>,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO audit_log (ts_ms, device_id, cmd_id, action, transport, ok, detail)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![ts_ms, device_id, cmd_id, action, transport, ok as i32, detail],
        )?;
        Ok(())
    }

    pub fn list_audit(&self, limit: u32) -> Result<Vec<AuditLogEntry>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, ts_ms, device_id, cmd_id, action, transport, ok, detail
             FROM audit_log ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(AuditLogEntry {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                device_id: r.get(2)?,
                cmd_id: r.get(3)?,
                action: r.get(4)?,
                transport: r.get(5)?,
                ok: r.get::<_, i32>(6)? != 0,
                detail: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    // --- Rust-owned App Allowlist ---

    pub fn approve_app(&self, app: &AllowlistedApp) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT OR REPLACE INTO app_allowlist (app_id, title, executable_path, sha256, approved_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![app.app_id, app.title, app.executable_path, app.sha256, app.approved_at_ms],
        )?;
        Ok(())
    }

    pub fn remove_allowlisted_app(&self, app_id: &str) -> Result<bool, StoreError> {
        let changed = self
            .conn
            .execute("DELETE FROM app_allowlist WHERE app_id = ?1", params![app_id])?;
        Ok(changed > 0)
    }

    pub fn get_allowlisted_app(&self, app_id: &str) -> Result<Option<AllowlistedApp>, StoreError> {
        let app = self
            .conn
            .query_row(
                "SELECT app_id, title, executable_path, sha256, approved_at_ms
                 FROM app_allowlist WHERE app_id = ?1",
                params![app_id],
                |r| {
                    Ok(AllowlistedApp {
                        app_id: r.get(0)?,
                        title: r.get(1)?,
                        executable_path: r.get(2)?,
                        sha256: r.get(3)?,
                        approved_at_ms: r.get(4)?,
                    })
                },
            )
            .optional()?;
        Ok(app)
    }

    pub fn list_allowlisted_apps(&self) -> Result<Vec<AllowlistedApp>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT app_id, title, executable_path, sha256, approved_at_ms
             FROM app_allowlist ORDER BY title COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AllowlistedApp {
                app_id: r.get(0)?,
                title: r.get(1)?,
                executable_path: r.get(2)?,
                sha256: r.get(3)?,
                approved_at_ms: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }
}
