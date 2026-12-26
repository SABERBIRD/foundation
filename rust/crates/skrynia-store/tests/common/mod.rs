#![allow(dead_code)]

use std::path::PathBuf;

use rusqlite::{params, Connection};
use skrynia_store::Archive;
use tempfile::TempDir;

/// A new archive with its default rows, in a temporary folder that lives as long as the returned guard.
pub fn new_archive() -> (TempDir, Archive) {
    let dir = tempfile::tempdir().unwrap();
    let mut archive = Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
    archive
        .ensure_defaults(&dir.path().join("Оригінали"))
        .unwrap();
    (dir, archive)
}

pub fn db_path(dir: &TempDir) -> PathBuf {
    dir.path().join("skrynia.sqlite")
}

/// A file row with a made-up SHA-256 built from one character.
pub fn add_file(con: &Connection, c: char) -> String {
    let id: String = std::iter::repeat_n(c, 64).collect();
    con.execute(
        "INSERT INTO files(id,size,added_at) VALUES(?,1,'2020-01-01')",
        params![id],
    )
    .unwrap();
    id
}

/// An archive as an older version of the program left it: schema 8, 9 or 10, with its default rows. The
/// connection is inside a transaction, as the store's functions ask.
pub fn old_archive(version: i64) -> (TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let con = Connection::open(db_path(&dir)).unwrap();
    skrynia_store::functions::register(&con).unwrap();
    con.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; BEGIN").unwrap();
    con.execute_batch(skrynia_store::SCHEMA_SQL).unwrap();
    if version == 10 {
        con.execute_batch(skrynia_store::SCHEMA_10_SQL).unwrap();
    }
    if version == 8 {
        con.execute_batch(
            "DROP VIEW applied_statements; DROP VIEW applied_file_labels; DROP VIEW event_candidates;
             DROP VIEW finding_candidates; DROP TABLE previously_adopted_events; DROP TABLE label_aliases;",
        )
        .unwrap();
    }
    con.execute_batch(
        "INSERT INTO nodes(name, is_main) VALUES('головний', 1);
         INSERT INTO users(name, role, created_at) VALUES('я', 'admin', '2026-01-01');",
    )
    .unwrap();
    con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('schema_version',?)", [version.to_string()]).unwrap();
    (dir, con)
}
