use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection};
use uuid::Uuid;

use crate::models::MemoryEntry;

/// SQLite-backed local conversation memory store.
pub struct MemoryStore {
    conn: Mutex<Connection>,
}

impl MemoryStore {
    /// Open (or create) the default memory database at `%LOCALAPPDATA%\WinDive\memory.db`.
    pub fn open_default() -> Result<Self> {
        let db_path = default_db_path()?;
        Self::open_at(&db_path)
    }

    /// Open (or create) a memory database at a specific filesystem path.
    pub fn open_at(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!(
                    "failed to create memory database directory {}",
                    parent.display()
                )
            })?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open memory database at {}", path.display()))?;
        Self::from_connection(conn)
    }

    /// Open an in-memory SQLite database, useful for unit tests.
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("failed to open in-memory sqlite db")?;
        Self::from_connection(conn)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS turns (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                prompt TEXT NOT NULL,
                response TEXT NOT NULL,
                provider TEXT NOT NULL
            );",
        )
        .context("failed to initialize turns schema")?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Persist a new conversation turn and return the stored [`MemoryEntry`].
    pub fn add_turn(&self, prompt: &str, response: &str, provider: &str) -> Result<MemoryEntry> {
        let entry = MemoryEntry {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now().to_rfc3339(),
            prompt: prompt.to_string(),
            response: response.to_string(),
            provider: provider.to_string(),
        };

        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("memory store mutex poisoned: {e}"))?;

        conn.execute(
            "INSERT INTO turns (id, timestamp, prompt, response, provider)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                entry.id,
                entry.timestamp,
                entry.prompt,
                entry.response,
                entry.provider
            ],
        )
        .context("failed to insert memory turn")?;

        Ok(entry)
    }

    /// Fetch up to `limit` most recent turns, ordered newest first.
    pub fn recent_turns(&self, limit: usize) -> Result<Vec<MemoryEntry>> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("memory store mutex poisoned: {e}"))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, prompt, response, provider
                 FROM turns
                 ORDER BY rowid DESC
                 LIMIT ?1",
            )
            .context("failed to prepare recent_turns query")?;

        let rows = stmt
            .query_map(params![limit as i64], row_to_entry)
            .context("failed to query recent_turns")?;

        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Search stored turns where `prompt` or `response` matches `query` (case-insensitive).
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<MemoryEntry>> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.recent_turns(limit);
        }

        let escaped = trimmed
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");

        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("memory store mutex poisoned: {e}"))?;

        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, prompt, response, provider
                 FROM turns
                 WHERE LOWER(prompt) LIKE LOWER(?1) ESCAPE '\\'
                    OR LOWER(response) LIKE LOWER(?1) ESCAPE '\\'
                 ORDER BY rowid DESC
                 LIMIT ?2",
            )
            .context("failed to prepare search query")?;

        let rows = stmt
            .query_map(params![pattern, limit as i64], row_to_entry)
            .context("failed to execute search query")?;

        let mut entries = Vec::new();
        for row in rows {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Delete all persisted conversation turns.
    pub fn clear(&self) -> Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|e| anyhow::anyhow!("memory store mutex poisoned: {e}"))?;
        conn.execute("DELETE FROM turns", [])
            .context("failed to clear memory turns")?;
        Ok(())
    }
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryEntry> {
    Ok(MemoryEntry {
        id: row.get(0)?,
        timestamp: row.get(1)?,
        prompt: row.get(2)?,
        response: row.get(3)?,
        provider: row.get(4)?,
    })
}

fn default_db_path() -> Result<PathBuf> {
    Ok(crate::config::windive_data_dir()?.join("memory.db"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_recent_search_and_clear_work() {
        let store = MemoryStore::open_in_memory().unwrap();
        let e1 = store
            .add_turn("open notepad", "Opening Notepad.", "local")
            .unwrap();
        let e2 = store
            .add_turn("summarize my inbox", "You have 3 unread emails.", "groq")
            .unwrap();

        assert!(!e1.id.is_empty());
        assert_eq!(e2.provider, "groq");

        let recent = store.recent_turns(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, e2.id);
        assert_eq!(recent[1].id, e1.id);

        let hits = store.search("INBOX", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, e2.id);

        store.clear().unwrap();
        assert!(store.recent_turns(10).unwrap().is_empty());
    }

    #[test]
    fn search_escapes_like_wildcards() {
        let store = MemoryStore::open_in_memory().unwrap();
        store
            .add_turn("discount 50% off", "Applied.", "groq")
            .unwrap();
        store
            .add_turn("discount 500", "Ignored.", "groq")
            .unwrap();

        let hits = store.search("50%", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].prompt.contains("50%"));
    }

    #[test]
    fn open_default_respects_windive_data_dir_and_preserves_existing_rows() {
        let _guard = crate::config::TEST_DATA_DIR_ENV_LOCK.lock().unwrap();
        let prev = std::env::var_os("WINDIVE_DATA_DIR");
        let temp_dir = std::env::temp_dir().join(format!("windive_mem_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let db_path = temp_dir.join("memory.db");
        {
            let seed = Connection::open(&db_path).unwrap();
            seed.execute_batch(
                "CREATE TABLE turns (
                    id TEXT PRIMARY KEY,
                    timestamp TEXT NOT NULL,
                    prompt TEXT NOT NULL,
                    response TEXT NOT NULL,
                    provider TEXT NOT NULL
                );
                INSERT INTO turns (id, timestamp, prompt, response, provider)
                VALUES ('row-1', '2026-01-01T00:00:00Z', 'What is on screen?', 'VS Code is open.', 'Groq');",
            )
            .unwrap();
        }

        std::env::set_var("WINDIVE_DATA_DIR", &temp_dir);
        let store = MemoryStore::open_default().unwrap();
        let recent = store.recent_turns(50).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].id, "row-1");
        assert_eq!(recent[0].response, "VS Code is open.");

        let added = store.add_turn("follow up", "Done", "Groq").unwrap();
        let recent_after = store.recent_turns(50).unwrap();
        assert_eq!(recent_after.len(), 2);
        assert_eq!(recent_after[0].id, added.id);
        assert_eq!(recent_after[1].id, "row-1");

        match prev {
            Some(v) => std::env::set_var("WINDIVE_DATA_DIR", v),
            None => std::env::remove_var("WINDIVE_DATA_DIR"),
        }
        drop(store);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
