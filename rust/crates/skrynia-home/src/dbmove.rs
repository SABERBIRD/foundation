//! Moving a space's database out of its folder, safe to cut off at any point.
//!
//! The order: the copy is written and checked under a temporary name on the device; the old database is
//! set aside in the space's service folder ([`ASIDE`]); the copy takes its name. So:
//!
//! - only the old database is there → the move has not happened (a part of a copy is thrown away);
//! - it is set aside and the new one is not in place → the checked copy is put in place, or, when it is
//!   not whole, the old one goes back and the move begins again;
//! - the new one is in place → done; the one set aside is deleted at the next start, after the new one
//!   has opened ([`forget_old`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};
use serde_json::json;

use crate::{err, files, read_json, write_json, Home, Res, Why, DB, RESERVE, SERVICE};

/// The old database, set aside in the service folder until the next start.
pub const ASIDE: &str = "moved.sqlite";

pub enum Moved {
    Yes,
    /// Not this program's schema: it stays where it is until the user brings it up to date.
    OtherSchema,
}

fn aside(space: &Path) -> PathBuf {
    space.join(SERVICE).join(ASIDE)
}

/// The note of a move under way, in the store it moves to.
const NOTE: &str = "move.json";

/// Whether the folder has a database of the older layout.
pub(crate) fn is_inside(space: &Path) -> bool {
    space.join(DB).is_file()
}

/// Whether the folder has one set aside by a move to `store` that was cut off. One that came with a copy
/// of the folder, or stayed after a whole move, is older than the kept copies: not this.
pub(crate) fn cut_off(space: &Path, store: Option<&Path>) -> bool {
    aside(space).is_file() && store.is_some_and(|s| s.join(NOTE).is_file())
}

/// The last resort: a database set aside and nothing newer anywhere.
pub(crate) fn has_aside(space: &Path) -> bool {
    aside(space).is_file()
}

fn open_ro(db: &Path) -> rusqlite::Result<Connection> {
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    con.busy_timeout(Duration::from_secs(5))?;
    Ok(con)
}

/// Close the database into one file (its `-wal` written in and gone). Fails while another program has it.
fn quiet(db: &Path) -> Result<Option<i64>, Why> {
    let fail = |e: rusqlite::Error| match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => Why::Busy,
        _ => Why::Failed(e.to_string()),
    };
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(fail)?;
    con.busy_timeout(Duration::from_secs(2)).map_err(fail)?;
    let version = skrynia_store::schema_version(&con).map_err(|e| Why::Failed(e.to_string()))?;
    if version != skrynia_store::SCHEMA_VERSION {
        return Ok(None);
    }
    let mode: String = con
        .query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))
        .map_err(fail)?;
    if mode != "delete" {
        return Err(Why::Busy);
    }
    drop(con);
    Ok(Some(version))
}

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Move the database of `space` to `store`.
pub(crate) fn move_db(
    space: &Path,
    store: &Path,
    home: &Home,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<Moved, Why> {
    let (old, set_aside, new) = (space.join(DB), aside(space), store.join(DB));
    let copy = files::part(&new);
    // the hash of the checked copy, written before the old one is set aside
    let note = store.join(NOTE);
    if set_aside.is_file() && !old.exists() {
        let want = read_json(&note)["sha256"].as_str().map(str::to_string);
        if want.is_some() && files::sha(&copy).ok().map(|h| hex(&h)) == want {
            fs::rename(&copy, &new)?;
            let _ = fs::remove_file(&note);
            return Ok(Moved::Yes);
        }
        fs::rename(&set_aside, &old)?;
    }
    if quiet(&old)?.is_none() {
        return Ok(Moved::OtherSchema);
    }
    if set_aside.exists() {
        // one set aside earlier, whose database on the device is gone: never written over
        let name = format!("moved-{}.sqlite", uuid::Uuid::new_v4().simple());
        fs::rename(&set_aside, set_aside.with_file_name(name))?;
    }
    let _ = fs::remove_file(&copy);
    let before = fs::metadata(&old)?;
    let size = before.len();
    home.room(size, RESERVE).map_err(Why::NoRoom)?;
    let mut done = 0;
    progress(0, size);
    let mut run = || -> Result<(), Why> {
        let wrote = files::copy(&old, &copy, &mut |n| {
            done += n;
            progress(done, size);
            true
        })?
        .ok_or(Why::Stopped)?;
        if files::sha(&copy)? != wrote {
            return Err(Why::Failed("копія бази не збіглася з базою".into()));
        }
        // nobody wrote to it meanwhile
        let after = fs::metadata(&old)?;
        let wal = PathBuf::from(format!("{}-wal", old.display()));
        if after.len() != size || after.modified().ok() != before.modified().ok() || fs::metadata(wal).is_ok_and(|m| m.len() > 0) {
            return Err(Why::Busy);
        }
        write_json(&note, &json!({ "sha256": hex(&wrote) })).map_err(Why::Failed)?;
        if let Some(d) = set_aside.parent() {
            fs::create_dir_all(d)?;
        }
        // on Windows this is refused while a program holds the file
        fs::rename(&old, &set_aside).map_err(|_| Why::Busy)
    };
    if let Err(why) = run() {
        let _ = fs::remove_file(&copy);
        let _ = fs::remove_file(&note);
        return Err(why);
    }
    if let Err(e) = fs::rename(&copy, &new) {
        fs::rename(&set_aside, &old)?;
        return Err(e.into());
    }
    let _ = fs::remove_file(&note);
    Ok(Moved::Yes)
}

/// The new database has opened at a later start: the old one, set aside, is not needed any more.
pub fn forget_old(space: &Path, store: &Path) {
    let old = aside(space);
    if old.is_file() && store != space && store.join(DB).is_file() && !space.join(DB).exists() {
        let _ = fs::remove_file(old);
    }
}

/// The folder of the space moved: the volumes inside it follow.
pub(crate) fn follow(db: &Path, from: &Path, to: &Path) -> Res<()> {
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(err)?;
    con.busy_timeout(Duration::from_secs(30)).map_err(err)?;
    for (id, path) in volumes(&con).map_err(err)? {
        let old = Path::new(&path);
        let new = match old.strip_prefix(from) {
            Ok(rel) => to.join(rel),
            // the same folder written another way (a network name, another case of letters)
            Err(_) => {
                let name = |p: Option<&Path>| p.and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_lowercase());
                match old.file_name().map(|n| to.join(n)) {
                    Some(p) if !old.is_dir() && p.is_dir() && name(old.parent()) == name(Some(from)) => p,
                    _ => continue,
                }
            }
        };
        con.execute("UPDATE volumes SET path=? WHERE id=?", params![new.to_string_lossy(), id])
            .map_err(err)?;
    }
    Ok(())
}

pub(crate) fn volumes(con: &Connection) -> rusqlite::Result<Vec<(i64, String)>> {
    con.prepare("SELECT id, path FROM volumes")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// Whether the first files a database lists are where it says (and it lists some).
pub(crate) fn files_there(db: &Path) -> bool {
    let list = || -> rusqlite::Result<Vec<(String, String, i64)>> {
        open_ro(db)?
            .prepare(
                "SELECT v.path, replace(l.rel_path, '\\', '/'), f.size FROM locations l JOIN volumes v ON v.id=l.volume_id
                 JOIN files f ON f.id=l.file_id ORDER BY l.rowid LIMIT 8",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    };
    list().is_ok_and(|l| {
        !l.is_empty()
            && l.iter()
                .all(|(v, rel, size)| fs::metadata(Path::new(v).join(rel)).is_ok_and(|m| m.len() as i64 == *size))
    })
}
