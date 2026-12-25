//! The places of files: how the database keeps them, and as items of the journal (docs/journal.md,
//! section 4). A place has a lasting id; its path, its content and whether it is in the bin are its fields.
//!
//! What this device last saw of its places is in `log_items`: the journal may say something newer of a place
//! than this device's folder has, until its files are carried.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::trash::TRASH;
use skrynia_store::Result;

use crate::line::{hash, Fields, Seen};
use crate::pen::{Op, Pen};
use crate::state::State;

/// One place of a file as this device has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub id: String,
    /// The path in the space, with `/`. A file in the bin keeps the path it had.
    pub path: String,
    pub file: String,
    /// `''`: the file's main place; `copy`, `link`: one more place; `loose`: a file of the space that is not in
    /// the archive (a note, a recording).
    pub how: String,
    /// When it went to the bin.
    pub bin: Option<String>,
    /// Where it lies while it is in the bin.
    pub lies: Option<String>,
    /// When it was found missing from the folder, or erased from the bin.
    pub gone: Option<String>,
}

/// The folders of originals: (id, folder, how paths in it begin in the journal).
pub fn volumes(con: &Connection) -> Result<Vec<(i64, PathBuf, String)>> {
    let space: Option<String> = State::new(con).meta("space")?;
    Ok(con
        .prepare_cached("SELECT id,path,name FROM volumes ORDER BY id")?
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|(id, path, name)| {
            let path = PathBuf::from(path);
            let inside = space.as_ref().and_then(|s| path.strip_prefix(s).ok()).map(slashed);
            (id, path, inside.filter(|p| !p.is_empty()).unwrap_or(name))
        })
        .collect())
}

/// A path with `/` between its parts.
pub fn slashed(p: &Path) -> String {
    p.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// The volume a path of the journal is in, and the path inside it.
pub fn in_volume<'p>(volumes: &[(i64, PathBuf, String)], path: &'p str) -> Option<(i64, PathBuf, &'p str)> {
    volumes.iter().find_map(|(id, root, head)| {
        let rel = path.strip_prefix(head.as_str())?.strip_prefix('/')?;
        Some((*id, root.clone(), rel))
    })
}

/// Where a place of the journal is on this disk.
pub fn on_disk(space: &Path, volumes: &[(i64, PathBuf, String)], path: &str) -> PathBuf {
    match in_volume(volumes, path) {
        Some((_, root, rel)) => root.join(rel),
        None => space.join(path),
    }
}

/// The id of a new place: the same on every device that finds the same file at the same path.
pub fn new_id(path: &str, file: &str) -> String {
    hash(&[path, file])
}

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Item> {
    Ok(Item {
        id: r.get(0)?,
        path: r.get(1)?,
        file: r.get(2)?,
        how: r.get(3)?,
        bin: r.get(4)?,
        lies: r.get(5)?,
        gone: r.get(6)?,
    })
}

const COLUMNS: &str = "id,path,file,how,bin,lies,gone";

pub fn get(con: &Connection, id: &str) -> Result<Option<Item>> {
    Ok(con
        .prepare_cached(&format!("SELECT {COLUMNS} FROM log_items WHERE id=?"))?
        .query_row([id], from_row)
        .optional()?)
}

pub fn of_file(con: &Connection, file: &str) -> Result<Vec<Item>> {
    Ok(con
        .prepare_cached(&format!("SELECT {COLUMNS} FROM log_items WHERE file=? AND how<>'loose' ORDER BY id"))?
        .query_map([file], from_row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn loose(con: &Connection) -> Result<Vec<Item>> {
    Ok(con
        .prepare_cached(&format!("SELECT {COLUMNS} FROM log_items WHERE how='loose' ORDER BY path"))?
        .query_map([], from_row)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn put(con: &Connection, i: &Item) -> Result<()> {
    con.prepare_cached(&format!("INSERT OR REPLACE INTO log_items({COLUMNS}) VALUES(?,?,?,?,?,?,?)"))?
        .execute(params![i.id, i.path, i.file, i.how, i.bin, i.lies, i.gone])?;
    Ok(())
}

pub fn forget(con: &Connection, id: &str) -> Result<()> {
    con.prepare_cached("DELETE FROM log_items WHERE id=?")?.execute([id])?;
    Ok(())
}

/// The places of a file as the database has them now, without ids.
pub fn places(con: &Connection, file: &str) -> Result<Vec<Item>> {
    let row: Option<(Option<String>, Option<String>)> = con
        .prepare_cached("SELECT trashed_at,extra FROM files WHERE id=?")?
        .query_row([file], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((trashed, extra)) = row else { return Ok(Vec::new()) };
    let extra: Map<String, Value> =
        extra.and_then(|e| serde_json::from_str::<Value>(&e).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default();
    let gone = extra.get("gone").and_then(Value::as_str).map(str::to_owned);
    let volumes = volumes(con)?;
    let head = |vid: i64| volumes.iter().find(|v| v.0 == vid).map(|v| v.2.clone()).unwrap_or_default();
    let mut out = Vec::new();
    let main: Vec<(i64, String)> = con
        .prepare_cached("SELECT volume_id,replace(rel_path,'\\','/') FROM locations WHERE file_id=? ORDER BY volume_id")?
        .query_map([file], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (vid, rel) in main {
        let from = extra.get("trash_from").and_then(|m| m.get(vid.to_string())).and_then(Value::as_str);
        let lies = rel.starts_with(&format!("{TRASH}/"));
        out.push(Item {
            path: format!("{}/{}", head(vid), if lies { from.unwrap_or(&rel) } else { &rel }),
            file: file.to_owned(),
            bin: if gone.is_some() { None } else { trashed.clone() },
            // erased from the bin: it lies nowhere
            lies: (lies && gone.is_none()).then(|| format!("{}/{rel}", head(vid))),
            gone: gone.clone(),
            ..Item::default()
        });
    }
    let more: Vec<(i64, String, String)> = con
        .prepare_cached(
            "SELECT volume_id,replace(rel_path,'\\','/'),kind FROM extra_places WHERE file_id=? ORDER BY volume_id,rel_path",
        )?
        .query_map([file], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (vid, rel, kind) in more {
        out.push(Item { path: format!("{}/{rel}", head(vid)), file: file.to_owned(), how: kind, ..Item::default() });
    }
    Ok(out)
}

/// The fields of a place in the journal.
pub fn fields(i: &Item) -> Fields {
    let mut f = Fields::new();
    f.insert("path".into(), json!(i.path));
    f.insert("file".into(), json!(i.file));
    if !i.how.is_empty() {
        f.insert("as".into(), json!(i.how));
    }
    for (k, v) in [("bin", &i.bin), ("lies", &i.lies), ("gone", &i.gone)] {
        if let Some(v) = v {
            f.insert(k.into(), json!(v));
        }
    }
    f
}

/// A place as the journal says it is; `None` when it is not there any more.
pub fn said(st: &State, id: &str) -> Result<Option<Item>> {
    let Some(t) = st.thing("item", id)?.filter(|t| t.alive(&Seen::new())) else { return Ok(None) };
    let s = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
    let (Some(path), Some(file)) = (s("path"), s("file")) else { return Ok(None) };
    Ok(Some(Item {
        id: id.to_owned(),
        path,
        file,
        how: s("as").unwrap_or_default(),
        bin: s("bin"),
        lies: s("lies"),
        gone: s("gone"),
    }))
}

/// What to write about the places of a file that changed here: only what differs from what this device had
/// before, and only what the journal does not say already. Brings `log_items` up to date when it can write.
pub fn changed(pen: &Pen, file: &str) -> Result<Vec<Op>> {
    let con = pen.st.con;
    let read_only = pen.only_look;
    let mut had = of_file(con, file)?;
    let mut ops = Vec::new();
    let mut left = Vec::new();
    // the same place first, then a file's main place that moved
    for p in places(con, file)? {
        match had.iter().position(|h| h.how == p.how && h.path == p.path) {
            Some(i) => left.push((p, Some(had.remove(i)))),
            None => left.push((p, None)),
        }
    }
    for (p, h) in &mut left {
        if h.is_none() {
            if let Some(i) = had.iter().position(|h| h.how == p.how) {
                *h = Some(had.remove(i));
            }
        }
    }
    for (p, h) in left {
        let new = h.is_none();
        let id = match &h {
            Some(h) => h.id.clone(),
            None => fresh_id(&pen.st, &p)?,
        };
        let now = Item { id: id.clone(), ..p };
        if h.as_ref() == Some(&now) {
            continue;
        }
        let have = pen.st.thing("item", &id)?.filter(|t| t.alive(&Seen::new())).map(|t| t.fields());
        let was = h.map(|h| fields(&h)).or_else(|| have.clone()).unwrap_or_default();
        let want = fields(&now);
        let mut set = Fields::new();
        for k in ["path", "file", "as", "bin", "lies", "gone"] {
            let v = want.get(k);
            if was.get(k) != v && have.as_ref().and_then(|h| h.get(k)) != v {
                set.insert(k.into(), v.cloned().unwrap_or(Value::Null));
            }
        }
        if new {
            for (k, v) in about_file(con, file)? {
                if have.as_ref().is_none_or(|h| !h.contains_key(&k)) {
                    set.insert(k, v);
                }
            }
        }
        if set.is_empty() {
            if !read_only {
                put(con, &now)?;
                pen.st.here("item", &id, true)?;
            } else {
                // the journal says it, only this device's own note is behind
                ops.push(Op::Set("item", id, set));
            }
            continue;
        }
        if !read_only {
            put(con, &now)?;
        }
        ops.push(Op::Set("item", id, set));
    }
    for h in had {
        if !read_only {
            forget(con, &h.id)?;
        }
        if pen.st.thing("item", &h.id)?.is_some_and(|t| t.alive(&Seen::new())) {
            ops.push(if pen.by.is_none() {
                Op::Set("item", h.id, [("gone".to_owned(), json!(skrynia_store::now()))].into_iter().collect())
            } else {
                Op::Del("item", h.id)
            });
        }
    }
    Ok(ops)
}

/// An id for a place that is new here: the one the journal knows this file by at this path, or that waits
/// for this file, or one of its own.
fn fresh_id(st: &State, p: &Item) -> Result<String> {
    let mut waiting = None;
    for (id, t) in st.about("item", &p.file)? {
        if !t.alive(&Seen::new()) || get(st.con, &id)?.is_some() {
            continue;
        }
        let s = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        if s("as") != p.how {
            continue;
        }
        if s("path") == p.path {
            return Ok(id);
        }
        waiting.get_or_insert(id);
    }
    if let Some(id) = waiting {
        return Ok(id);
    }
    let base = new_id(&p.path, &p.file);
    let mut id = base.clone();
    let mut n = 2;
    while get(st.con, &id)?.is_some() || st.thing("item", &id)?.is_some_and(|t| t.alive(&Seen::new())) {
        id = format!("{base}-{n}");
        n += 1;
    }
    Ok(id)
}

/// What a new place says of its file: how big it is, when it was added and with which batch.
fn about_file(con: &Connection, file: &str) -> Result<Fields> {
    Ok(con
        .prepare_cached("SELECT size,added_at,batch_id FROM files WHERE id=?")?
        .query_row([file], |r| {
            let mut f = Fields::new();
            f.insert("size".into(), json!(r.get::<_, i64>(0)?));
            f.insert("added".into(), json!(r.get::<_, String>(1)?));
            if let Some(b) = r.get::<_, Option<i64>>(2)? {
                f.insert("batch".into(), json!(b));
            }
            Ok(f)
        })
        .optional()?
        .unwrap_or_default())
}
