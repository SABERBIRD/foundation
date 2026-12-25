//! The bin on disk: a file the user puts in the bin moves into the hidden `.trash` folder at the top of
//! the space (like Obsidian's), and back to where it lay when he restores it. The tree at the left never shows
//! `.trash`. How files leave the bin for good is in [`crate::emptying`].
//!
//! These run inside the writer job of the action: the file moves first, then its path in the database
//! changes, and where it lay is kept in the file's `extra` (`trash_from`, per volume). Every move is
//! listed in a [`Moved`], so the caller can move the files back if the job fails after them. A file that
//! is not on disk (a drive that is not plugged in) is only marked, not moved.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde_json::{Map, Value};
use skrynia_store::{dumps, Result};

/// The hidden folder of the bin at the top of a space.
pub const TRASH: &str = ".trash";

/// Files moved by one action, to move back if the action fails after them.
#[derive(Debug, Default)]
pub struct Moved(pub(crate) Vec<(PathBuf, PathBuf)>);

impl Moved {
    pub fn new() -> Moved {
        Moved::default()
    }

    /// Move every file back, newest move first. Used when the action failed.
    pub fn undo(&mut self) {
        while let Some((from, to)) = self.0.pop() {
            let _ = fs::rename(&to, &from);
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `name (n).ext`
pub(crate) fn numbered(name: &str, n: usize) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// A path inside the volume that is free on disk and in the database (big and small letters count as
/// the same, as on Windows): `want`, else `want (2)`, `want (3)`…
fn free_rel(con: &Connection, vid: i64, root: &Path, want: &str) -> Result<String> {
    let (dir, name) = match want.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n.to_string()),
        None => (String::new(), want.to_string()),
    };
    let on_disk: HashSet<String> = fs::read_dir(root.join(&dir))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let mut n = 1;
    loop {
        let candidate = if n == 1 {
            name.clone()
        } else {
            numbered(&name, n)
        };
        let rel = format!("{dir}{candidate}");
        let in_db: i64 = con.query_row(
            "SELECT COUNT(*) FROM locations WHERE volume_id=? AND lower(rel_path)=lower(?)",
            params![vid, rel],
            |r| r.get(0),
        )?;
        if in_db == 0 && !on_disk.contains(&candidate.to_lowercase()) {
            return Ok(rel);
        }
        n += 1;
    }
}

fn extra(con: &Connection, fid: &str) -> Result<Map<String, Value>> {
    let raw: Option<String> =
        con.query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))?;
    Ok(
        match serde_json::from_str::<Value>(raw.as_deref().unwrap_or("{}"))? {
            Value::Object(m) => m,
            _ => Map::new(),
        },
    )
}

fn set_extra(con: &Connection, fid: &str, ex: Map<String, Value>) -> Result<()> {
    con.execute(
        "UPDATE files SET extra=? WHERE id=?",
        params![dumps(&Value::Object(ex)), fid],
    )?;
    Ok(())
}

fn places(con: &Connection, fid: &str) -> Result<Vec<(i64, PathBuf, String)>> {
    let mut st = con.prepare(
        "SELECT l.volume_id, v.path, l.rel_path FROM locations l JOIN volumes v ON v.id=l.volume_id
         WHERE l.file_id=? ORDER BY l.volume_id",
    )?;
    let rows = st
        .query_map([fid], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                PathBuf::from(r.get::<_, String>(1)?),
                r.get::<_, String>(2)?.replace('\\', "/"),
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn in_bin(rel: &str) -> bool {
    rel.starts_with(&format!("{TRASH}/"))
}

/// Move a file's copies on disk into `.trash` and remember where they lay.
pub fn put_in(con: &Connection, fid: &str, moved: &mut Moved) -> Result<()> {
    let mut from = Map::new();
    for (vid, root, rel) in places(con, fid)? {
        let src = root.join(&rel);
        if in_bin(&rel) || !src.is_file() {
            continue;
        }
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        fs::create_dir_all(root.join(TRASH))?;
        let to = free_rel(con, vid, &root, &format!("{TRASH}/{name}"))?;
        let dst = root.join(&to);
        fs::rename(&src, &dst)?;
        moved.0.push((src, dst));
        con.execute(
            "UPDATE locations SET rel_path=? WHERE file_id=? AND volume_id=?",
            params![to, fid, vid],
        )?;
        from.insert(vid.to_string(), Value::from(rel));
    }
    if !from.is_empty() {
        let mut ex = extra(con, fid)?;
        ex.insert("trash_from".into(), Value::Object(from));
        set_extra(con, fid, ex)?;
    }
    Ok(())
}

/// Move a file back from `.trash` to where it lay (`name (2)` if that name is taken now). A file the
/// bin never moved (trashed before the bin lay on disk) stays where it is.
pub fn take_out(con: &Connection, fid: &str, moved: &mut Moved) -> Result<()> {
    let mut ex = extra(con, fid)?;
    let Some(Value::Object(from)) = ex.shift_remove("trash_from") else {
        return Ok(());
    };
    for (vid, root, rel) in places(con, fid)? {
        let Some(back) = from.get(&vid.to_string()).and_then(Value::as_str) else {
            continue;
        };
        let src = root.join(&rel);
        if !in_bin(&rel) || !src.is_file() {
            continue;
        }
        let to = free_rel(con, vid, &root, back)?;
        let dst = root.join(&to);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&src, &dst)?;
        moved.0.push((src, dst));
        con.execute(
            "UPDATE locations SET rel_path=? WHERE file_id=? AND volume_id=?",
            params![to, fid, vid],
        )?;
    }
    set_extra(con, fid, ex)?;
    Ok(())
}

/// Where a file in the bin lies now (`.trash/name`) and where it lay before, if the bin moved it.
pub fn whereabouts(con: &Connection, fid: &str) -> Result<(Option<String>, Option<String>)> {
    let now = places(con, fid)?.into_iter().next().map(|p| p.2);
    let before = extra(con, fid)?
        .get("trash_from")
        .and_then(Value::as_object)
        .and_then(|m| m.values().next())
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok((now, before))
}
