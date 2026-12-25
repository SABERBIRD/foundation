//! More than one place for the same content, made only on the user's answer (docs/decisions.md, «The same
//! file twice»): a real **copy** in another folder, or Скриня's own **link**, a small text file that Скриня
//! shows as the file itself.
//!
//! The archive keeps one record of the content (`files`, its main place in `locations`); every other place
//! is a row of `extra_places`, a table that lives beside schema 9 without changing it (made when first
//! needed, so an archive without it opens as before).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use skrynia_store::{journal, now, Result};

use crate::import::make_read_only;
use crate::trash::{numbered, Moved, TRASH};

/// The ending of a link file: `IMG_1.jpg.skrynia`.
pub const LINK_EXT: &str = ".skrynia";
const LINK_HEAD: &str = "Скриня: посилання на файл";

/// One more place of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The path on disk inside the volume (a link ends in [`LINK_EXT`]).
    pub rel_path: String,
    pub file_id: String,
    /// `copy` or `link`.
    pub kind: String,
}

impl Place {
    /// The name the user sees: a link without its ending.
    pub fn shown(&self) -> &str {
        if self.kind == "link" {
            self.rel_path
                .strip_suffix(LINK_EXT)
                .unwrap_or(&self.rel_path)
        } else {
            &self.rel_path
        }
    }
}

/// Make the table if it is not there yet (in a writing connection).
pub fn ensure(con: &Connection) -> Result<()> {
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS extra_places(
            volume_id INTEGER NOT NULL,
            rel_path TEXT NOT NULL,
            file_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('copy','link')),
            made_at TEXT,
            PRIMARY KEY(volume_id, rel_path)
        );
        CREATE INDEX IF NOT EXISTS extra_places_file ON extra_places(file_id);",
    )?;
    Ok(())
}

fn has_table(con: &Connection) -> Result<bool> {
    Ok(con
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='extra_places'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn rows(con: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<Place>> {
    if !has_table(con)? {
        return Ok(Vec::new());
    }
    let mut st = con.prepare(sql)?;
    let v = st
        .query_map(p, |r| {
            Ok(Place {
                rel_path: r.get::<_, String>(0)?.replace('\\', "/"),
                file_id: r.get(1)?,
                kind: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(v)
}

/// Every extra place of a volume.
pub fn of_volume(con: &Connection, vid: i64) -> Result<Vec<Place>> {
    rows(
        con,
        "SELECT rel_path, file_id, kind FROM extra_places WHERE volume_id=? ORDER BY rel_path",
        [vid],
    )
}

/// Every extra place of a file.
pub fn of_file(con: &Connection, fid: &str) -> Result<Vec<Place>> {
    rows(
        con,
        "SELECT rel_path, file_id, kind FROM extra_places WHERE file_id=? ORDER BY rel_path",
        [fid],
    )
}

/// What lies at a place the user would see (`Фото/IMG_1.jpg`), if anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// A file's main place.
    Main(String),
    /// A copy or link of a file.
    Extra(Place),
    /// A file on disk the archive does not know.
    Stray(PathBuf),
}

impl Taken {
    pub fn file_id(&self) -> Option<&str> {
        match self {
            Taken::Main(id) => Some(id),
            Taken::Extra(p) => Some(&p.file_id),
            Taken::Stray(_) => None,
        }
    }
}

/// [`Taken`] at `rel` (big and small letters count as the same, as on Windows).
pub fn taken(con: &Connection, vid: i64, root: &Path, rel: &str) -> Result<Option<Taken>> {
    // nothing on disk under that name, nor a link to it: free (and no reading of the whole table for
    // every file a large import adds)
    if !root.join(rel).exists() && !root.join(format!("{rel}{LINK_EXT}")).exists() {
        return Ok(None);
    }
    let main: Option<String> = con
        .query_row(
            "SELECT file_id FROM locations WHERE volume_id=? AND lower(replace(rel_path,'\\','/'))=lower(?)",
            params![vid, rel],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = main {
        return Ok(Some(Taken::Main(id)));
    }
    let link = format!("{rel}{LINK_EXT}");
    let extra = rows(
        con,
        "SELECT rel_path, file_id, kind FROM extra_places
         WHERE volume_id=?1 AND lower(rel_path) IN (lower(?2), lower(?3))",
        params![vid, rel, link],
    )?;
    if let Some(p) = extra.into_iter().next() {
        return Ok(Some(Taken::Extra(p)));
    }
    let disk = root.join(rel);
    if disk.is_file() {
        return Ok(Some(Taken::Stray(disk)));
    }
    Ok(None)
}

/// A place that is free for a file shown as `want`: `want`, else `want (2)`, `want (3)`… Free means free
/// on disk and in the archive, also as a link's name.
pub fn free(con: &Connection, vid: i64, root: &Path, want: &str) -> Result<String> {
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
    for n in 1..100_000 {
        let candidate = if n == 1 {
            name.clone()
        } else {
            numbered(&name, n)
        };
        let low = candidate.to_lowercase();
        if on_disk.contains(&low) || on_disk.contains(&format!("{low}{LINK_EXT}")) {
            continue;
        }
        let rel = format!("{dir}{candidate}");
        if taken(con, vid, root, &rel)?.is_none() {
            return Ok(rel);
        }
    }
    Err(skrynia_store::Error::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("no free name for {want}"),
    )))
}

fn main_place(con: &Connection, fid: &str) -> Result<Option<(i64, PathBuf, String)>> {
    Ok(con
        .query_row(
            "SELECT l.volume_id, v.path, replace(l.rel_path,'\\','/') FROM locations l
             JOIN volumes v ON v.id=l.volume_id WHERE l.file_id=? ORDER BY l.volume_id LIMIT 1",
            [fid],
            |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?)),
        )
        .optional()?)
}

fn log(con: &Connection, action: &str, fid: &str, rel: &str) -> Result<()> {
    let mut data = Map::new();
    data.insert("to".into(), Value::from(rel));
    journal::log(
        con,
        action,
        "file",
        &Value::from(fid),
        Some(&data),
        None,
        Some(1),
    )
}

fn missing(what: &str) -> skrynia_store::Error {
    skrynia_store::Error::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        what.to_string(),
    ))
}

/// A real copy of the file at a free place near `want` (`want (2)` if taken). Returns the place.
pub fn add_copy(con: &Connection, fid: &str, vid: i64, root: &Path, want: &str) -> Result<String> {
    ensure(con)?;
    let (_, mroot, mrel) = main_place(con, fid)?.ok_or_else(|| missing("файлу немає в архіві"))?;
    let src = mroot.join(&mrel);
    let rel = free(con, vid, root, want)?;
    let dst = root.join(&rel);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&src, &dst)?;
    make_read_only(&dst);
    con.execute(
        "INSERT INTO extra_places(volume_id, rel_path, file_id, kind, made_at) VALUES(?,?,?,'copy',?)",
        params![vid, rel, fid, now()],
    )?;
    log(con, "copy-made", fid, &rel)?;
    Ok(rel)
}

/// The text of a link file: readable by a person, read back by [`read_link`].
pub fn link_text(fid: &str, size: u64, name: &str, kept: &str) -> String {
    format!(
        "{LINK_HEAD}\nЦей файл показує в Скрині файл з іншої папки архіву; сам файл лежить там.\n\
         name {name}\noid sha256:{fid}\nsize {size}\nwhere {kept}\n"
    )
}

/// The file a link file points to and the name it shows: `None` for any other text.
pub fn read_link(text: &str) -> Option<(String, String)> {
    let mut lines = text.lines();
    if lines.next()?.trim() != LINK_HEAD {
        return None;
    }
    let (mut fid, mut name) = (None, None);
    for l in lines {
        if let Some(v) = l.strip_prefix("oid sha256:") {
            fid = Some(v.trim().to_string());
        } else if let Some(v) = l.strip_prefix("name ") {
            name = Some(v.trim().to_string());
        }
    }
    Some((fid?, name?))
}

/// Скриня's link to the file at a free place near `want`. Returns the place as the user sees it.
pub fn add_link(con: &Connection, fid: &str, vid: i64, root: &Path, want: &str) -> Result<String> {
    ensure(con)?;
    let (_, _, mrel) = main_place(con, fid)?.ok_or_else(|| missing("файлу немає в архіві"))?;
    let size: i64 = con.query_row("SELECT size FROM files WHERE id=?", [fid], |r| r.get(0))?;
    let shown = free(con, vid, root, want)?;
    let rel = format!("{shown}{LINK_EXT}");
    let dst = root.join(&rel);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let name = shown.rsplit('/').next().unwrap_or(&shown);
    let kept = mrel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    fs::write(&dst, link_text(fid, size as u64, name, kept))?;
    con.execute(
        "INSERT INTO extra_places(volume_id, rel_path, file_id, kind, made_at) VALUES(?,?,?,'link',?)",
        params![vid, rel, fid, now()],
    )?;
    log(con, "link-made", fid, &shown)?;
    Ok(shown)
}

/// Take one extra place away; the file itself stays. A copy goes into the hidden bin folder on disk and leaves it
/// by the bin's rule ([`crate::emptying`]), a link file is only a pointer and is deleted.
pub fn remove(con: &Connection, vid: i64, root: &Path, rel: &str, moved: &mut Moved) -> Result<()> {
    let Some(Taken::Extra(p)) = taken(con, vid, root, rel)? else {
        return Ok(());
    };
    let disk = root.join(&p.rel_path);
    if disk.is_file() {
        if p.kind == "copy" {
            let name = p.rel_path.rsplit('/').next().unwrap_or(&p.rel_path);
            fs::create_dir_all(root.join(TRASH))?;
            let lies = free(con, vid, root, &format!("{TRASH}/{name}"))?;
            let to = root.join(&lies);
            fs::rename(&disk, &to)?;
            moved.0.push((disk, to));
            crate::emptying::remember(con, vid, root, &lies)?;
        } else {
            fs::remove_file(&disk)?;
        }
    }
    con.execute(
        "DELETE FROM extra_places WHERE volume_id=? AND rel_path=?",
        params![vid, p.rel_path],
    )?;
    log(
        con,
        if p.kind == "copy" {
            "copy-removed"
        } else {
            "link-removed"
        },
        &p.file_id,
        &p.rel_path,
    )
}

/// The file's main place is gone: a copy of it becomes its main place; `false` when it has none.
pub fn take_copy(con: &Connection, fid: &str) -> Result<bool> {
    let copy: Option<(i64, String)> = con
        .query_row(
            "SELECT volume_id,rel_path FROM extra_places WHERE file_id=? AND kind='copy' ORDER BY rel_path LIMIT 1",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((vid, rel)) = copy else { return Ok(false) };
    con.execute("DELETE FROM extra_places WHERE volume_id=? AND rel_path=?", params![vid, rel])?;
    con.execute("DELETE FROM locations WHERE file_id=?", [fid])?;
    con.execute(
        "INSERT INTO locations(file_id,volume_id,rel_path,verified_at) VALUES(?,?,?,?)",
        params![fid, vid, rel, now()],
    )?;
    Ok(true)
}

/// The links of a file (docs/decisions.md, «Links when the file itself goes to the bin»).
pub fn links_of(con: &Connection, fid: &str) -> Result<Vec<Place>> {
    Ok(of_file(con, fid)?
        .into_iter()
        .filter(|p| p.kind == "link")
        .collect())
}

/// The file goes to the bin together with its links: their link files leave the disk, their records stay,
/// so taking the file out of the bin puts them back ([`show_links`]). While the file is in the bin its
/// folders show no link to it. Returns how many links went.
pub fn hide_links(con: &Connection, root: &Path, fid: &str) -> Result<usize> {
    let mut n = 0;
    for p in links_of(con, fid)? {
        let disk = root.join(&p.rel_path);
        if disk.is_file() {
            fs::remove_file(&disk)?;
        }
        log(con, "link-hidden", fid, &p.rel_path)?;
        n += 1;
    }
    Ok(n)
}

/// The file came out of the bin: its links come back where they were (at a free name if something else
/// took the place meanwhile). Returns how many came back.
pub fn show_links(con: &Connection, vid: i64, root: &Path, fid: &str) -> Result<usize> {
    let links = links_of(con, fid)?;
    if links.is_empty() {
        return Ok(0);
    }
    let Some((_, _, mrel)) = main_place(con, fid)? else {
        return Ok(0);
    };
    let size: i64 = con.query_row("SELECT size FROM files WHERE id=?", [fid], |r| r.get(0))?;
    let kept = mrel.rsplit_once('/').map(|(d, _)| d).unwrap_or("").to_string();
    let mut n = 0;
    for p in links {
        let mut rel = p.rel_path.clone();
        let disk = root.join(&rel);
        let ours = fs::read_to_string(&disk)
            .ok()
            .and_then(|t| read_link(&t))
            .is_some_and(|(id, _)| id == fid);
        if disk.exists() && !ours {
            // something else lies there now: the link takes the next free name
            con.execute(
                "DELETE FROM extra_places WHERE volume_id=? AND rel_path=?",
                params![vid, p.rel_path],
            )?;
            let shown = free(con, vid, root, p.shown())?;
            rel = format!("{shown}{LINK_EXT}");
            con.execute(
                "INSERT INTO extra_places(volume_id, rel_path, file_id, kind, made_at) VALUES(?,?,?,'link',?)",
                params![vid, rel, fid, now()],
            )?;
        }
        let dst = root.join(&rel);
        if !ours || rel != p.rel_path {
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let shown = rel.strip_suffix(LINK_EXT).unwrap_or(&rel);
            let name = shown.rsplit('/').next().unwrap_or(shown);
            fs::write(&dst, link_text(fid, size as u64, name, &kept))?;
        }
        log(con, "link-shown", fid, &rel)?;
        n += 1;
    }
    Ok(n)
}
