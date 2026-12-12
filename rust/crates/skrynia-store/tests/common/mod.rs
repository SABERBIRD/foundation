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
    let id: String = std::iter::repeat(c).take(64).collect();
    con.execute(
        "INSERT INTO files(id,size,added_at) VALUES(?,1,'2020-01-01')",
        params![id],
    )
    .unwrap();
    id
}
