use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

const SCHEMA_VERSION: i64 = 1;
const NOW_MS: &str = "CAST(unixepoch('subsec') * 1000 AS INTEGER)";

#[derive(Debug, thiserror::Error)]
pub enum CredentialDbError {
    #[error("saved passwords were written by a newer version of Sage")]
    NewerVersion,
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
}

type CredentialDbResult<T> = Result<T, CredentialDbError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRow {
    pub id: String,
    pub origin: String,
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialCounts {
    pub total: u32,
    pub matching: u32,
    pub entries: Vec<CredentialRow>,
}

pub struct CredentialDb(Connection);

impl CredentialDb {
    pub fn open(path: &Path) -> CredentialDbResult<Self> {
        Self::migrate(Connection::open(path)?)
    }

    pub fn in_memory() -> CredentialDbResult<Self> {
        Self::migrate(Connection::open_in_memory()?)
    }

    fn migrate(connection: Connection) -> CredentialDbResult<Self> {
        connection.pragma_update(None, "secure_delete", true)?;
        connection.pragma_update(None, "busy_timeout", 5_000)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(CredentialDbError::NewerVersion);
        }
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS credentials (
               id TEXT PRIMARY KEY,
               origin TEXT NOT NULL CHECK (length(CAST(origin AS BLOB)) BETWEEN 1 AND 4096),
               username TEXT NOT NULL CHECK (length(CAST(username AS BLOB)) <= 4096),
               password BLOB NOT NULL,
               source TEXT NOT NULL,
               created_at_ms INTEGER NOT NULL,
               updated_at_ms INTEGER NOT NULL,
               UNIQUE (origin, username)
             ) STRICT;
             PRAGMA user_version = 1;",
        )?;
        Ok(Self(connection))
    }

    pub fn is_empty(&self) -> CredentialDbResult<bool> {
        Ok(!self
            .0
            .query_row("SELECT EXISTS (SELECT 1 FROM credentials)", [], |row| {
                row.get::<_, bool>(0)
            })?)
    }

    pub fn page(&self, needle: &str, limit: u32) -> CredentialDbResult<CredentialCounts> {
        let filter = "instr(lower(origin), ?1) > 0 OR instr(lower(username), ?1) > 0";
        let total = self
            .0
            .query_row("SELECT count(*) FROM credentials", [], |row| row.get(0))?;
        let matching = self.0.query_row(
            &format!("SELECT count(*) FROM credentials WHERE {filter}"),
            [needle],
            |row| row.get(0),
        )?;
        let mut statement = self.0.prepare(&format!(
            "SELECT id, origin, username FROM credentials
             WHERE {filter} ORDER BY origin, username, id LIMIT ?2"
        ))?;
        let entries = statement
            .query_map(params![needle, limit], |row| {
                Ok(CredentialRow {
                    id: row.get(0)?,
                    origin: row.get(1)?,
                    username: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(CredentialCounts {
            total,
            matching,
            entries,
        })
    }

    pub fn contains(&self, id: &str) -> CredentialDbResult<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM credentials WHERE id = ?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )?)
    }

    pub fn sealed(&self, id: &str) -> CredentialDbResult<Option<(String, String, Vec<u8>)>> {
        Ok(self
            .0
            .query_row(
                "SELECT origin, username, password FROM credentials WHERE id = ?1",
                [id],
                |row| row.try_into(),
            )
            .optional()?)
    }

    pub fn origin(&self, id: &str) -> CredentialDbResult<String> {
        Ok(self.0.query_row(
            "SELECT origin FROM credentials WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?)
    }

    pub fn transaction(&mut self) -> CredentialDbResult<CredentialTransaction<'_>> {
        Ok(CredentialTransaction(self.0.transaction()?))
    }

    pub fn delete(&self, id: &str) -> CredentialDbResult<bool> {
        Ok(self
            .0
            .execute("DELETE FROM credentials WHERE id = ?1", [id])?
            > 0)
    }

    pub fn delete_all(&self) -> CredentialDbResult<()> {
        self.0.execute("DELETE FROM credentials", [])?;
        Ok(())
    }
}

pub struct CredentialTransaction<'a>(Transaction<'a>);

impl CredentialTransaction<'_> {
    pub fn find(
        &self,
        origin: &str,
        username: &str,
    ) -> CredentialDbResult<Option<(String, Vec<u8>)>> {
        Ok(self
            .0
            .query_row(
                "SELECT id, password FROM credentials WHERE origin = ?1 AND username = ?2",
                params![origin, username],
                |row| row.try_into(),
            )
            .optional()?)
    }

    pub fn insert(
        &self,
        id: &str,
        origin: &str,
        username: &str,
        sealed: &[u8],
        source: &str,
    ) -> CredentialDbResult<()> {
        self.0.execute(
            &format!(
                "INSERT INTO credentials
                   (id, origin, username, password, source, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, {NOW_MS}, {NOW_MS})"
            ),
            params![id, origin, username, sealed, source],
        )?;
        Ok(())
    }

    pub fn set_password(&self, id: &str, sealed: &[u8]) -> CredentialDbResult<()> {
        self.0.execute(
            &format!(
                "UPDATE credentials SET password = ?2, updated_at_ms = {NOW_MS} WHERE id = ?1"
            ),
            params![id, sealed],
        )?;
        Ok(())
    }

    pub fn username_taken(
        &self,
        origin: &str,
        username: &str,
        id: &str,
    ) -> CredentialDbResult<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM credentials
                WHERE origin = ?1 AND username = ?2 AND id <> ?3)",
            params![origin, username, id],
            |row| row.get::<_, bool>(0),
        )?)
    }

    pub fn set_username(&self, id: &str, username: &str) -> CredentialDbResult<()> {
        self.0.execute(
            "UPDATE credentials SET username = ?2 WHERE id = ?1",
            params![id, username],
        )?;
        Ok(())
    }

    pub fn count(&self) -> CredentialDbResult<u32> {
        Ok(self
            .0
            .query_row("SELECT count(*) FROM credentials", [], |row| row.get(0))?)
    }

    pub fn commit(self) -> CredentialDbResult<()> {
        Ok(self.0.commit()?)
    }
}
