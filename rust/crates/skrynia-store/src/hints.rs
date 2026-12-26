//! What the database alone does not show, told to whoever keeps the journal of changes (`skrynia-changes`):
//! which label another one went into, which files in the space Скриня itself wrote, and which changes it made with
//! nobody asking. Without a journal these do nothing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};

use crate::Result;

/// The table of a writing connection that lists what a transaction touched (made by the journal).
pub const TOUCHED: &str = "log_dirty";

/// The user merged label `gone` into `kept`: everything said about `gone`, also on another device, is about
/// `kept` from now on.
pub fn merged(con: &Connection, gone: &str, kept: &str) -> Result<()> {
    say(con, "into", &format!("{gone}|{kept}"))
}

/// Скриня makes the changes of this transaction by itself (it empties the bin): nobody is their author.
pub fn by_itself(con: &Connection) -> Result<()> {
    say(con, "itself", "")
}

fn say(con: &Connection, kind: &str, id: &str) -> Result<()> {
    let on = con
        .prepare_cached("SELECT 1 FROM sqlite_temp_master WHERE type='table' AND name=?")?
        .query_row([TOUCHED], |_| Ok(()))
        .optional()?
        .is_some();
    if on {
        con.execute("INSERT INTO temp.log_dirty(kind,id) VALUES(?,?)", params![kind, id])?;
    }
    Ok(())
}

static WROTE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Скриня wrote this file of the space (a note, a recording) for the user: the change is his.
pub fn wrote(path: &Path) {
    let mut w = WROTE.lock().unwrap_or_else(|e| e.into_inner());
    w.get_or_insert_with(HashSet::new).insert(path.to_path_buf());
}

/// Whether Скриня wrote this file since it was asked last.
pub fn take_wrote(path: &Path) -> bool {
    let mut w = WROTE.lock().unwrap_or_else(|e| e.into_inner());
    w.as_mut().is_some_and(|s| s.remove(path))
}
