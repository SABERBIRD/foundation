//! The SQLite archive database of Скриня.
//!
//! The Python code and this crate work on the same database file at the same time. They never call each
//! other: they meet only here, so every record this crate writes has the form the Python code writes.
//!
//! - The schema snapshot in `rust/schema/` is dumped from the Python code by `rust/tools/python_reference.py`
//!   (the Python side is no longer developed; its last schema, 9, is the base of this core). Schema 10
//!   adds `schema/v10.sql` on top: the user's own labels kept apart in `user_labels`. Schema 11
//!   (`schema/v11.sql`) keeps the rest of what he says apart too: [`said`], [`answers`], docs/layers.md.
//!   [`Archive::open`] accepts only [`SCHEMA_VERSION`] and never changes the schema of an existing archive on
//!   its own; [`upgrade::upgrade`] brings an archive of schema 8 to 10 up when the user asks, after copying it.
//!   [`Archive::create`] makes a new archive from the snapshot.
//! - The schema's triggers call SQL functions that both sides register ([`functions`]).
//! - Every write runs in one `BEGIN IMMEDIATE` transaction ([`Archive::write`]); the functions that write
//!   refuse to run outside a transaction, so a half-written change can never be committed.
//!
//! The rule of 2026-12-12 holds here too: nothing about labels changes on its own. This crate only stores
//! what the caller decides; merging or deleting labels proposed by the archive is the user's choice.

pub mod answers;
mod archive;
pub mod functions;
pub mod hints;
pub mod journal;
pub mod labels;
pub mod queue;
pub mod said;
mod time;
pub mod upgrade;
pub mod writer;

pub use archive::{schema_version, Archive, SCHEMA_10_SQL, SCHEMA_11_SQL, SCHEMA_SQL, SCHEMA_VERSION};
pub use time::{dumps, now};
pub use writer::{BeforeCommit, Pending, Priority, Writer};

use std::path::PathBuf;

/// Everything that can go wrong in the store.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(
        "the archive has schema version {found}; this core works only with version {expected}"
    )]
    SchemaVersion { found: i64, expected: i64 },
    #[error("{0} already exists and is not empty; a new archive needs a new file")]
    NotEmpty(PathBuf),
    #[error("a write must run inside Archive::write")]
    NotInTransaction,
    #[error("no label with id {0}")]
    MissingLabel(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the writer has stopped")]
    WriterStopped,
    #[error("a write job panicked; its transaction was rolled back")]
    JobPanicked,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Fail unless the connection is inside a transaction.
pub(crate) fn require_write(con: &rusqlite::Connection) -> Result<()> {
    if con.is_autocommit() {
        Err(Error::NotInTransaction)
    } else {
        Ok(())
    }
}
