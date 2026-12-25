//! The copy of what the user entered, kept in the space: `.skrynia/saved/<device>.sqlite`.
//!
//! The database is on the device, so the space's folder alone would no longer carry which label is on which
//! file, the answers, the names of people and the dates. Each device therefore keeps an ordinary database
//! of the same schema there, without what a device can work out again ([`AGAIN`]). It is written whole and
//! put in place, by one device only, so any sync tool may copy it. A folder that comes to a device with no
//! database for it gets one from the newest copy ([`restore`]); its files are then read again.
//!
//! The journal of changes (docs/journal.md) stands for it: once everything is written down there and read back
//! as it is, this device's copy goes ([`forget`]). A copy left by a device that was not updated yet is still
//! read, when no journal in the space is whole.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};

use crate::{dbmove, err, files, Home, Layout, Res, DB, SERVICE};

/// Tables whose rows are worked out again from the files.
const AGAIN: [&str; 4] = ["results", "embeddings", "tasks", "label_suggestions"];
/// `meta` rows worked out again (large, and changed by the background work alone).
const META_AGAIN: &str = "key NOT IN ('face_groups','label_suggestion_reasons','label_checks','dups_weights')";
/// Tables of the journal on the device: they are made from the journal's own files.
const JOURNAL: &str = "log_";
/// The `meta` row that says when and where a copy was made.
const KEY: &str = "saved_copy";

/// The folder of the copies in a space.
pub fn dir(space: &Path) -> PathBuf {
    space.join(SERVICE).join("saved")
}

/// This device's copy in a space.
fn own(space: &Path, home: &Home) -> Res<PathBuf> {
    let name: String = skrynia_device::probe::machine_name()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .take(40)
        .collect();
    let id = home.device_id()?;
    Ok(dir(space).join(format!("{name}-{}.sqlite", id.get(..8).unwrap_or(&id))))
}

fn read_only(db: &Path) -> Res<Connection> {
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(err)?;
    con.busy_timeout(Duration::from_secs(30)).map_err(err)?;
    Ok(con)
}

/// A number that changes when something the user entered may have changed, cheap to work out.
pub fn mark(db: &Path) -> Res<u64> {
    let con = read_only(db)?;
    let mut h = DefaultHasher::new();
    for sql in [
        "SELECT coalesce(max(id),0) || ':' || count(*) FROM journal",
        "SELECT coalesce(max(id),0) || ':' || count(*) FROM decisions",
        "SELECT count(*) || ':' || coalesce(max(at),'') || ':' || coalesce(sum(yes),0) FROM user_labels",
        "SELECT count(*) || ':' || coalesce(max(at),'') FROM user_carried",
        "SELECT count(*) || ':' || coalesce(max(at),'') FROM user_faces",
        "SELECT count(*) || ':' || coalesce(max(at),'') FROM user_facts",
        "SELECT count(*) || ':' || coalesce(max(at),'') FROM user_label_facts",
        "SELECT count(*) || ':' || coalesce(max(at),'') || ':' || coalesce(max(rowid),0) FROM user_answers",
        "SELECT count(*) || ':' || coalesce(max(updated_at),'') FROM labels",
        "SELECT count(*) || ':' || coalesce(group_concat(alias),'') FROM label_aliases",
        "SELECT count(*) || ':' || coalesce(group_concat(name),'') FROM personal_label_names",
        "SELECT count(*) || ':' || count(trashed_at) || ':' || count(gone_at) || ':' || coalesce(sum(sensitive),0) FROM files",
        "SELECT count(*) || ':' || coalesce(sum(length(rel_path)),0) FROM locations",
    ] {
        con.query_row(sql, [], |r| r.get::<_, String>(0)).map_err(err)?.hash(&mut h);
    }
    let sql = format!("SELECT key, coalesce(value,'') FROM meta WHERE {META_AGAIN} AND key NOT LIKE 'fusion%' ORDER BY key");
    let mut st = con.prepare(&sql).map_err(err)?;
    let mut rows = st.query([]).map_err(err)?;
    while let Some(r) = rows.next().map_err(err)? {
        (r.get::<_, String>(0).map_err(err)?, r.get::<_, String>(1).map_err(err)?).hash(&mut h);
    }
    Ok(h.finish())
}

/// The mark of the last copy this device made of the space.
fn last_mark(store: &Path) -> Option<u64> {
    crate::read_json(&store.join("saved.json"))["mark"].as_str()?.parse().ok()
}

/// Whether the space's copy is behind what the user entered (or is not there).
pub fn behind(layout: &Layout, home: &Home) -> Res<bool> {
    if !own(&layout.space, home)?.is_file() {
        return Ok(true);
    }
    Ok(last_mark(&layout.store) != Some(mark(&layout.db())?))
}

/// This device's copy is not needed any more: the journal has all of it. The copies of other devices are
/// theirs to take away.
pub fn forget(layout: &Layout, home: &Home) -> Res<()> {
    let own = own(&layout.space, home)?;
    if own.is_file() {
        fs::remove_file(&own).map_err(err)?;
    }
    let _ = fs::remove_file(layout.store.join("saved.json"));
    // the folder goes when nothing is left in it
    let _ = fs::remove_dir(dir(&layout.space));
    Ok(())
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Write the copy anew.
pub fn write(layout: &Layout, home: &Home) -> Res<()> {
    // taken before the copy: a change made meanwhile only makes the next copy come sooner
    let mark = mark(&layout.db())?;
    let to = own(&layout.space, home)?;
    let made = layout.store.join("saved.sqlite.part");
    let _ = fs::remove_file(&made);
    let r = build(&layout.db(), &layout.space, &made).and_then(|()| {
        let tmp = files::part(&to);
        files::copy(&made, &tmp, &mut |_| true).map_err(err)?;
        fs::rename(&tmp, &to).map_err(err)
    });
    let _ = fs::remove_file(&made);
    r?;
    crate::write_json(&layout.store.join("saved.json"), &json!({ "mark": mark.to_string() }))
}

/// The database of `db` without what is worked out again, as a new database at `made`. Rows keep their
/// row numbers (the name indexes point at them).
fn build(db: &Path, space: &Path, made: &Path) -> Res<()> {
    let con = Connection::open(made).map_err(err)?;
    skrynia_store::functions::register(&con).map_err(err)?;
    con.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA foreign_keys=OFF;").map_err(err)?;
    con.busy_timeout(Duration::from_secs(30)).map_err(err)?;
    con.execute("ATTACH ? AS src", [db.to_string_lossy()]).map_err(err)?;
    let copy = || -> rusqlite::Result<()> {
        con.execute_batch("BEGIN")?;
        let all: Vec<(String, String, String)> = con
            .prepare("SELECT type, name, sql FROM src.sqlite_master WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let virt: Vec<&String> = all
            .iter()
            .filter(|(_, _, sql)| sql.to_ascii_uppercase().starts_with("CREATE VIRTUAL TABLE"))
            .map(|(_, n, _)| n)
            .collect();
        // the tables an index of names keeps its own data in are made with it
        let part_of_index = |n: &str| {
            virt.iter().any(|v| {
                n.strip_prefix(v.as_str())
                    .is_some_and(|r| matches!(r, "_data" | "_idx" | "_content" | "_docsize" | "_config"))
            })
        };
        for (kind, name, sql) in &all {
            if kind != "table" || part_of_index(name) || name.starts_with(JOURNAL) {
                continue;
            }
            con.execute_batch(sql)?;
            if virt.contains(&name) || AGAIN.contains(&name.as_str()) {
                continue;
            }
            copy_rows(&con, name)?;
        }
        con.execute_batch(
            "INSERT INTO label_names(rowid,name_key) SELECT rowid,name_key FROM labels;
             INSERT INTO personal_names_fts(rowid,name_key) SELECT rowid,name_key FROM personal_label_names;",
        )?;
        for (kind, name, sql) in &all {
            if kind != "table" && !name.starts_with(JOURNAL) {
                con.execute_batch(sql)?;
            }
        }
        // no path of this device goes into the space: its own folder is written as «.»
        for (id, path) in dbmove::volumes(&con)? {
            if let Ok(rel) = Path::new(&path).strip_prefix(space) {
                let rel = rel.to_string_lossy().replace('\\', "/");
                con.execute("UPDATE volumes SET path=? WHERE id=?", params![format!("./{rel}"), id])?;
            }
        }
        let at = chrono::Utc::now().timestamp_millis();
        con.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)",
            params![KEY, json!({"at": at, "device": skrynia_device::probe::machine_name()}).to_string()],
        )?;
        con.execute_batch("COMMIT")
    };
    copy().map_err(err)?;
    con.execute_batch("DETACH src").map_err(err)?;
    let ok: String = con.query_row("PRAGMA quick_check(1)", [], |r| r.get(0)).map_err(err)?;
    if ok != "ok" {
        return Err(format!("копія міток не пройшла перевірку: {ok}"));
    }
    Ok(())
}

fn copy_rows(con: &Connection, table: &str) -> rusqlite::Result<()> {
    let t = quoted(table);
    // (name, type, place in the primary key)
    let cols: Vec<(String, String, i64)> = con
        .prepare(&format!("PRAGMA main.table_info({t})"))?
        .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(5)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let keys: Vec<_> = cols.iter().filter(|c| c.2 > 0).collect();
    let numbered = keys.len() == 1 && keys[0].1.eq_ignore_ascii_case("INTEGER");
    let mut names: Vec<String> = cols.iter().map(|c| quoted(&c.0)).collect();
    if !numbered {
        names.insert(0, "rowid".into());
    }
    let names = names.join(",");
    let only = if table == "meta" { format!(" WHERE {META_AGAIN}") } else { String::new() };
    con.execute(&format!("INSERT INTO main.{t}({names}) SELECT {names} FROM src.{t}{only}"), [])?;
    Ok(())
}

/// When a copy was made; `None` for a file that is not a whole copy.
fn made_at(file: &Path) -> Option<i64> {
    let con = read_only(file).ok()?;
    let text: String = con.query_row("SELECT value FROM meta WHERE key=?", [KEY], |r| r.get(0)).ok()?;
    serde_json::from_str::<Value>(&text).ok()?["at"].as_i64()
}

/// The newest copy kept in a space, by any device.
pub fn newest(space: &Path) -> Option<PathBuf> {
    fs::read_dir(dir(space))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "sqlite"))
        .filter_map(|p| Some((made_at(&p)?, p)))
        .max()
        .map(|(_, p)| p)
}

/// Make this device's database of a space from a copy kept in it. Its files wait to be read again.
pub(crate) fn restore(file: &Path, space: &Path, store: &Path) -> Res<()> {
    let db = store.join(DB);
    let tmp = files::part(&db);
    files::copy(file, &tmp, &mut |_| true).map_err(err)?;
    let set = || -> skrynia_store::Result<()> {
        let mut con = Connection::open(&tmp)?;
        skrynia_store::functions::register(&con)?;
        for (id, path) in dbmove::volumes(&con)? {
            if let Some(rel) = path.strip_prefix("./") {
                let here = if rel.is_empty() { space.to_path_buf() } else { space.join(rel) };
                con.execute("UPDATE volumes SET path=? WHERE id=?", params![here.to_string_lossy(), id])?;
            }
        }
        con.execute("DELETE FROM meta WHERE key=?", [KEY])?;
        let t = con.transaction()?;
        // a copy made by a version before schema 11 is brought up when the space opens
        let apart: bool =
            t.query_row("SELECT count(*)>0 FROM pragma_table_info('files') WHERE name='gone_at'", [], |r| r.get(0))?;
        let ids: Vec<String> = t
            .prepare(if apart { "SELECT id FROM files WHERE here" } else { "SELECT id FROM files WHERE trashed_at IS NULL" })?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in &ids {
            skrynia_store::queue::enqueue(&t, "parse", id, None, 50)?;
        }
        t.commit()?;
        Ok(())
    };
    if let Err(e) = set() {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    fs::rename(&tmp, &db).map_err(err)
}
