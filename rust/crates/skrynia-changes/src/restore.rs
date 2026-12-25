//! A database made again from the journals in the space (docs/journal.md, section 6): on another computer,
//! after a loss, or for a folder that came from a backup.
//!
//! His words are there at once; the files are then read again in the background. A file is known by its path
//! and size (hashing a whole archive takes hours); one that is not where the journal says is found by the
//! first look at the folder, by its content.

use std::path::Path;

use rusqlite::{params, Connection};
use serde_json::json;
use skrynia_home::Home;
use skrynia_store::{Archive, Result};

use crate::apply::{self, Work};
use crate::items::{self, Item};
use crate::pen::Pen;
use crate::{everything, notes, prepare, read_all, user_of};

/// Make the database at `db` from the journals of `space`.
pub fn from_journals(space: &Path, db: &Path, home: &Home) -> std::result::Result<(), String> {
    let user = user_of(space, home)?;
    let err = |e: skrynia_store::Error| e.to_string();
    let made = db.with_extension("sqlite.part");
    let clean = || {
        for end in ["", "-wal", "-shm"] {
            let mut p = made.clone().into_os_string();
            p.push(end);
            let _ = std::fs::remove_file(p);
        }
    };
    clean();
    if let Some(d) = db.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let r = (|| -> Result<()> {
        let mut a = Archive::create(&made)?;
        a.ensure_defaults(&space.join("Оригінали"))?;
        a.write(|con| fill(con, space, &user))?;
        let ok: String = a.connection().query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if ok != "ok" {
            return Err(std::io::Error::other(ok).into());
        }
        // one file, with nothing left beside it
        a.connection().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    })();
    let r = r.and_then(|()| Ok(std::fs::rename(&made, db)?));
    clean();
    r.map_err(err)
}

fn fill(con: &Connection, space: &Path, user: &str) -> Result<()> {
    con.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    prepare(con, space, user)?;
    read_all(con, space)?;
    in_time_order(con)?;
    let mut pen = match Pen::new(con)? {
        Some(p) => p,
        None => return Ok(()),
    };
    files(&pen, space)?;
    let mut w = Work::default();
    let touched = everything(&pen.st)?;
    apply::things(&mut pen, &mut w, &touched)?;
    // the notes on the disk came with the folder; those that did not are written by the first check
    w.read_again.clear();
    w.files.clear();
    apply::finish(con, &w)?;
    skrynia_store::queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

/// Rows of append-only tables in the order they were made, whatever order the journals were read in: the
/// archive learns from «the decisions after this one».
fn in_time_order(con: &Connection) -> Result<()> {
    for (kind, table, _) in crate::read::ROWS {
        con.execute_batch(&format!(
            "CREATE TEMP TABLE log_order AS SELECT id, row_number() OVER (ORDER BY at, id) AS k FROM {table};
             CREATE UNIQUE INDEX temp.log_order_id ON log_order(id);
             UPDATE {table} SET id=-(SELECT k FROM log_order o WHERE o.id={table}.id);
             UPDATE {table} SET id=-id;
             UPDATE log_rows SET here=-(SELECT k FROM log_order o WHERE o.id=log_rows.here) WHERE kind='{kind}';
             UPDATE log_rows SET here=-here WHERE kind='{kind}';
             DROP TABLE log_order;"
        ))?;
    }
    Ok(())
}

/// The files of the space that are where the journal says.
fn files(pen: &Pen, space: &Path) -> Result<()> {
    let con = pen.st.con;
    let volumes = items::volumes(con)?;
    let mut all: Vec<(Item, serde_json::Map<String, serde_json::Value>)> = Vec::new();
    for id in pen.st.ids("item")? {
        if let Some(i) = items::said(&pen.st, &id)? {
            let f = pen.st.thing("item", &id)?.map(|t| t.fields()).unwrap_or_default();
            all.push((i, f));
        }
    }
    // a file's main place before its copies and links
    all.sort_by(|a, b| (!a.0.how.is_empty(), &a.0.id).cmp(&(!b.0.how.is_empty(), &b.0.id)));
    for (i, f) in all {
        let size = f.get("size").and_then(|s| s.as_i64());
        // in the bin on another device, it can lie in this folder as it did
        let as_it_was = i.bin.as_ref().map(|_| Item { bin: None, lies: None, ..i.clone() });
        for i in [Some(i), as_it_was].into_iter().flatten() {
            let at = i.lies.as_ref().filter(|_| i.bin.is_some()).unwrap_or(&i.path);
            let Some((len, time)) = notes::stamp(&items::on_disk(space, &volumes, at)) else { continue };
            if i.gone.is_some() || (i.how != "link" && size != Some(len)) {
                continue;
            }
            adopt(pen, space, &i, &f)?;
            con.prepare_cached("INSERT OR REPLACE INTO log_disk(path,size,at,file) VALUES(?,?,?,?)")?
                .execute(params![at, len, time, i.file])?;
            break;
        }
    }
    Ok(())
}

/// Take a place the journal knows into the database as it is there: the file is on this disk.
pub(crate) fn adopt(
    pen: &Pen,
    space: &Path,
    i: &Item,
    f: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool> {
    let con = pen.st.con;
    let volumes = items::volumes(con)?;
    let done = |i: &Item| -> Result<bool> {
        items::put(con, i)?;
        pen.st.here("item", &i.id, true)?;
        Ok(true)
    };
    if i.how == "loose" {
        return done(i);
    }
    let at = i.lies.as_ref().filter(|_| i.bin.is_some()).unwrap_or(&i.path);
    let Some((vid, _, rel)) = items::in_volume(&volumes, at) else { return Ok(false) };
    let known = crate::read::exists(con, "files", &i.file)?;
    let placed: bool = con.prepare_cached("SELECT 1 FROM locations WHERE file_id=?")?.exists([&i.file])?;
    if i.how.is_empty() && placed {
        // the same file added on two devices at two places: this one is a copy
        add_place(con, vid, rel, &i.file, "copy", f)?;
        return done(&Item { how: "copy".into(), ..i.clone() });
    }
    if !known {
        if i.how == "link" {
            return Ok(false);
        }
        let disk = items::on_disk(space, &volumes, at);
        let s = |k: &str| f.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        skrynia_import::import::known_file(
            con,
            &i.file,
            &disk,
            f.get("size").and_then(|s| s.as_u64()).unwrap_or(0),
            f.get("batch").and_then(|b| b.as_i64()),
            &s("added").unwrap_or_else(skrynia_store::now),
        )?;
    }
    if !placed {
        con.prepare_cached("INSERT INTO locations(file_id,volume_id,rel_path,verified_at) VALUES(?,?,?,?)")?
            .execute(params![i.file, vid, rel, skrynia_store::now()])?;
        if let Some(bin) = &i.bin {
            let from = items::in_volume(&volumes, &i.path).map(|v| v.2).unwrap_or(rel);
            con.prepare_cached(
                "UPDATE files SET trashed_at=?2,extra=json_set(coalesce(extra,'{}'),'$.trash_from',json(?3)) WHERE id=?1",
            )?
            .execute(params![i.file, bin, json!({vid.to_string(): from}).to_string()])?;
            // a file in the bin is read when it is taken out of it
            con.prepare_cached("DELETE FROM tasks WHERE kind='parse' AND file_id=?")?.execute([&i.file])?;
        }
        return done(&Item { how: String::new(), ..i.clone() });
    }
    add_place(con, vid, rel, &i.file, &i.how, f)?;
    done(i)
}

fn add_place(
    con: &Connection,
    vid: i64,
    rel: &str,
    file: &str,
    how: &str,
    f: &serde_json::Map<String, serde_json::Value>,
) -> Result<()> {
    con.prepare_cached("INSERT OR IGNORE INTO extra_places(volume_id,rel_path,file_id,kind,made_at) VALUES(?,?,?,?,?)")?
        .execute(params![vid, rel, file, how, f.get("added").and_then(|a| a.as_str())])?;
    Ok(())
}
