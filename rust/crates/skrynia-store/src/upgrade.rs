//! Bringing an archive of schema 8, 9 or 10 up to schema 11.
//!
//! Step 9 (Python: `db.migrate`, step 9, `event_review.install` and `label_links_text.install`, commit
//! af272c2):
//!
//! Schema 9 keeps the event engine's evidence apart from the memberships shown as applied: an open
//! proposal of the archive (`source='proposal'`, not a service label) is a candidate on «Знахідки», not a
//! label on the file, until the user accepts it. Events the user already renamed keep the members he saw
//! when he named them. It also adds the user's label aliases.
//!
//! Step 10 (2026-12-14, «мітки користувача на першому місці»): the user's own statements move into a store
//! of their own, `user_labels` (plain «так» / «точно ні»), copied from his rows of `file_labels` one for
//! one; nothing of his is dropped or changed. The rows stay where they were as the copy the pages read,
//! and from then on only `user_labels` may write them (schema/v10.sql).
//!
//! Step 11 (2026-12-25, docs/layers.md): the rest of what he says moves to places of its own: the facts of a
//! file and of a label, the faces he named, memberships a merge carried over, his answers; "not in the
//! folder" gets a column apart from the bin. Nothing of his is dropped, and nothing changes in what he sees.
//!
//! Unlike the Python code, this never runs on its own: the caller asks for it, and a full copy of the
//! database is written next to it first.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use skrynia_labels::name_key;

use crate::archive::{in_transaction, prepare, schema_version};
use crate::{answers, dumps, now, said, Error, Result, SCHEMA_10_SQL, SCHEMA_11_SQL, SCHEMA_VERSION};

/// The schema one step before the current one.
pub const PREVIOUS_VERSION: i64 = 10;

/// The oldest schema this module brings up (older archives stay with the Python code).
pub const OLDEST_VERSION: i64 = 8;

/// Whether an archive of schema `found` can be brought up with [`upgrade`].
pub fn upgradable(found: i64) -> bool {
    (OLDEST_VERSION..SCHEMA_VERSION).contains(&found)
}

/// What an upgrade did.
#[derive(Debug, Clone, PartialEq)]
pub struct Upgraded {
    /// The schema version found.
    pub from: i64,
    /// The copy written before the upgrade; `None` when the archive was already current.
    pub backup: Option<PathBuf>,
}

/// Event members proposed by the engine that the user already accepted by naming the event: an explicit
/// rename keeps the members in its snapshot; an older rename keeps the members present at its time.
const RETAIN_RENAMED_EVENTS: &str = "WITH renames AS (
    SELECT coalesce(i.id, json_extract(s.value,'$.id')) AS lid,
           json_extract(s.value,'$.members') AS members
    FROM decisions d,json_each(d.evidence,'$.labels') s
    LEFT JOIN label_identifiers i ON i.legacy_id=json_extract(s.value,'$.id')
    WHERE d.action='rename' AND d.user_id=1 AND json_type(s.value,'$.members')='array'
), approved AS (
    SELECT lid,json_extract(m.value,'$.file_id') AS fid FROM renames,json_each(members) m
    WHERE json_extract(m.value,'$.sign')=1
)
UPDATE file_labels AS f SET model='retained-event:'||model,source='derived'
WHERE source='proposal' AND provenance='model' AND label_id IN
    (SELECT id FROM labels WHERE role='event' AND (json_extract(properties,'$.renamed')=1 OR id IN (SELECT lid FROM renames)))
AND ((NOT EXISTS (SELECT 1 FROM renames WHERE lid=f.label_id) AND EXISTS (
        SELECT 1 FROM journal j WHERE j.action='rename' AND j.user_id=1 AND j.at>=f.created_at
        AND (j.entity_id=f.label_id OR EXISTS (SELECT 1 FROM json_each(j.label_refs) ref WHERE ref.value=f.label_id))))
     OR EXISTS (SELECT 1 FROM approved WHERE lid=f.label_id AND fid=f.file_id))";

/// The tables and views schema 9 adds, exactly as the Python code creates them.
const SCHEMA_9_OBJECTS: &str = "
CREATE TABLE previously_adopted_events (
    label_id TEXT REFERENCES labels(id) ON DELETE CASCADE,
    file_id TEXT REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY(label_id,file_id)
);
INSERT OR IGNORE INTO previously_adopted_events(label_id,file_id)
 SELECT l.id,f.id FROM decisions d,json_each(d.files) member
 JOIN files f ON f.id=member.value
 LEFT JOIN label_identifiers i ON i.legacy_id=json_extract(d.details,'$.adopted_from')
 JOIN labels l ON l.id=coalesce(i.id,json_extract(d.details,'$.adopted_from'))
 WHERE d.user_id=1 AND d.action IN ('set','confirm') AND l.role='event';
CREATE VIEW finding_candidates AS
 SELECT f.rowid AS statement_row,f.label_id,f.file_id,f.updated_at,f.confidence
 FROM file_labels f JOIN labels l ON l.id=f.label_id
 WHERE l.service=0 AND f.source='proposal' AND f.value>0;
CREATE VIEW event_candidates AS
 SELECT c.* FROM finding_candidates c JOIN labels l ON l.id=c.label_id WHERE l.role='event';
CREATE VIEW applied_file_labels AS
 SELECT f.* FROM file_labels f WHERE NOT EXISTS
 (SELECT 1 FROM finding_candidates c WHERE c.statement_row=f.rowid);
CREATE VIEW applied_statements AS
 SELECT s.* FROM label_statements s WHERE NOT EXISTS
 (SELECT 1 FROM finding_candidates c WHERE c.statement_row=s.statement_row);
CREATE TABLE label_aliases(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id),
    alias TEXT NOT NULL, folded TEXT NOT NULL, name_key TEXT NOT NULL,
    PRIMARY KEY(label_id,user_id,folded)
);
CREATE INDEX aliases_exact ON label_aliases(user_id,folded);
CREATE INDEX aliases_prefix ON label_aliases(user_id,name_key COLLATE NOCASE);
";

/// Record an alias of a label for a user, as `label_links_text.add` does (an alias already there is kept).
pub fn add_alias(con: &Connection, label_id: &str, alias: &str, user: i64) -> Result<()> {
    con.execute(
        "INSERT OR IGNORE INTO label_aliases VALUES(?,?,?,?,?)",
        params![
            label_id,
            user,
            alias,
            caseless::default_case_fold_str(alias),
            name_key(alias)
        ],
    )?;
    Ok(())
}

/// Take a user's alias off a label (matched as Python's `casefold`).
pub fn remove_alias(con: &Connection, label_id: &str, alias: &str, user: i64) -> Result<usize> {
    Ok(con.execute(
        "DELETE FROM label_aliases WHERE label_id=? AND user_id=? AND folded=?",
        params![label_id, user, caseless::default_case_fold_str(alias)],
    )?)
}

/// The labels named in the full-text index of a file, counting only applied memberships
/// (`process.reindex_labels`).
pub fn reindex_labels(con: &Connection, fid: &str) -> Result<()> {
    let row: Option<(String, String, String)> = {
        let mut st = con.prepare("SELECT name, path, body FROM search WHERE file_id=?")?;
        let mut rows = st.query([fid])?;
        match rows.next()? {
            Some(r) => Some((
                r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            )),
            None => None,
        }
    };
    let Some((name, path, body)) = row else {
        return Ok(());
    };
    let labels: Vec<String> = {
        let mut st = con.prepare(
            "SELECT DISTINCT COALESCE(p.name || ' ', '') || l.name FROM applied_statements fl
             JOIN label_details l ON l.id=fl.label_id LEFT JOIN label_details p ON p.id=l.parent_id
             WHERE fl.file_id=? AND fl.sign=1
             AND NOT EXISTS (SELECT 1 FROM applied_statements no WHERE no.file_id=fl.file_id
                  AND no.label_id=fl.label_id AND no.source='user' AND no.sign=-1)",
        )?;
        let rows = st
            .query_map([fid], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    con.execute("DELETE FROM search WHERE file_id=?", [fid])?;
    con.execute(
        "INSERT INTO search(file_id, name, path, body, labels) VALUES(?,?,?,?,?)",
        params![fid, name, path, body, labels.join(" ")],
    )?;
    Ok(())
}

/// Where the copy made before the upgrade goes: next to the database, named with the time.
fn backup_path(path: &Path) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "skrynia".into());
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut n = 1;
    loop {
        let name = if n == 1 {
            format!("{stem}-before-schema-{SCHEMA_VERSION}-{stamp}.sqlite")
        } else {
            format!("{stem}-before-schema-{SCHEMA_VERSION}-{stamp}-{n}.sqlite")
        };
        let candidate = path.with_file_name(name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// The step itself, in the caller's transaction.
fn to_9(con: &Connection) -> Result<()> {
    con.execute(RETAIN_RENAMED_EVENTS, [])?;
    con.execute_batch(SCHEMA_9_OBJECTS)?;
    let aliases: Vec<(String, i64, String)> = {
        let mut st = con.prepare(
            "SELECT labels.id,coalesce(labels.author,1),a.value FROM labels,json_each(properties,'$.aliases') a
             WHERE a.type='text'",
        )?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for (lid, user, alias) in aliases {
        if !alias.trim().is_empty() {
            add_alias(con, &lid, &alias, user)?;
        }
    }
    let files: Vec<String> = {
        let mut st = con.prepare("SELECT DISTINCT file_id FROM finding_candidates")?;
        let rows = st
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for fid in files {
        reindex_labels(con, &fid)?;
    }
    Ok(())
}

/// His statements as they stand in `file_labels` (provenance 'user', model '', attribution 'user'):
/// `(file, label, user, yes, how, at)`, the newest first when one file and label has more than one row.
const HIS_ROWS: &str = "SELECT file_id,label_id,coalesce(user_id,1),value>0,
        CASE source WHEN 'confirmed' THEN 'confirmed' ELSE 'set' END,updated_at
    FROM file_labels WHERE provenance='user' AND model='' AND attribution='user'
    ORDER BY updated_at DESC,rowid DESC";

/// Step 10: the user's own labels get their own store, filled from his rows, then the triggers that keep
/// the rows an echo of it.
fn to_10(con: &Connection) -> Result<()> {
    // the same text on every system, as in `Archive::create`
    let sql = SCHEMA_10_SQL.replace("\r\n", "\n");
    let (table, triggers) = sql
        .split_once("-- his statement written")
        .expect("schema/v10.sql: the table, then its triggers");
    con.execute_batch(table)?;
    con.execute(
        &format!(
            "INSERT OR IGNORE INTO user_labels(file_id,label_id,user_id,yes,how,at) {HIS_ROWS}"
        ),
        [],
    )?;
    con.execute_batch(&format!("-- his statement written{triggers}"))?;
    Ok(())
}

/// Step 11: what he says of files, of labels and of faces, and his answers, each in a table of its own.
fn to_11(con: &Connection) -> Result<()> {
    let sql = SCHEMA_11_SQL.replace("\r\n", "\n");
    let (tables, triggers) =
        sql.split_once("-- ================").expect("schema/v11.sql: the tables, then the copies");
    con.execute_batch(tables)?;
    places(con)?;
    file_facts(con)?;
    // the guards of schema 10 know nothing of what is carried: the rows are moved without them
    con.execute_batch("DROP TRIGGER user_labels_guard_insert; DROP TRIGGER user_labels_guard_update;")?;
    statements(con)?;
    con.execute_batch(&format!("-- {triggers}"))?;
    label_facts(con)?;
    his_answers(con)
}

/// "In the bin" and "not in the folder" part.
fn places(con: &Connection) -> Result<()> {
    // a file found missing got one time for both; one erased from the bin was put there earlier
    con.execute_batch(
        "UPDATE files SET gone_at=json_extract(extra,'$.gone'),became=json_extract(extra,'$.became'),
             trashed_at=CASE WHEN trashed_at IS json_extract(extra,'$.gone') THEN NULL ELSE trashed_at END
             WHERE json_extract(extra,'$.gone') IS NOT NULL;
         UPDATE files SET trash_from=json_extract(extra,'$.trash_from')
             WHERE json_extract(extra,'$.trash_from') IS NOT NULL;
         UPDATE files SET extra=json_remove(extra,'$.gone','$.became','$.trash_from')
             WHERE json_extract(extra,'$.gone') IS NOT NULL OR json_type(extra,'$.became') IS NOT NULL
             OR json_type(extra,'$.trash_from') IS NOT NULL;",
    )?;
    Ok(())
}

/// His words out of what was read from the files (`files.extra`).
fn file_facts(con: &Connection) -> Result<()> {
    const KEYS: [&str; 4] = ["date_user", "sensitive_user", "keep", "dedupe"];
    let rows: Vec<(String, String)> = {
        let any = KEYS.map(|k| format!("json_type(extra,'$.{k}') IS NOT NULL")).join(" OR ");
        let mut st = con.prepare(&format!("SELECT id,extra FROM files WHERE {any}"))?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        rows
    };
    for (id, extra) in rows {
        let Ok(Value::Object(mut ex)) = serde_json::from_str::<Value>(&extra) else { continue };
        let on = |v: Option<Value>| v.filter(|v| !v.is_null()).map(|v| crate::labels::truthy(Some(&v)));
        let f = said::Facts {
            date: ex.shift_remove("date_user").and_then(|d| d.as_str().filter(|d| !d.is_empty()).map(str::to_owned)),
            sensitive: on(ex.shift_remove("sensitive_user")),
            keep: on(ex.shift_remove("keep")),
            chose: ex.shift_remove("dedupe").filter(|v| !v.is_null()),
        };
        said::set_facts(con, &id, &f)?;
        con.execute("UPDATE files SET extra=? WHERE id=?", params![dumps(&Value::Object(ex)), id])?;
    }
    Ok(())
}

/// What he said with a label on a file, the faces it is about, and memberships nobody said one by one.
fn statements(con: &Connection) -> Result<()> {
    type Row = (i64, String, String, i64, String, bool, String, f64, Option<String>, String);
    let rows: Vec<Row> = {
        let mut st = con.prepare(
            "SELECT rowid,file_id,label_id,coalesce(user_id,1),attribution,value>0,source,confidence,
                 CASE WHEN json_valid(properties) AND properties<>'null' THEN properties END,updated_at
             FROM file_labels WHERE provenance='user' AND model=''
             AND (attribution<>'user' OR (properties IS NOT NULL AND properties<>'null')) ORDER BY rowid",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for (rowid, file, label, user, who, yes, how, confidence, properties, at) in rows {
        let all = properties.as_deref().and_then(|p| serde_json::from_str::<Value>(p).ok());
        let (said, faces) = said::without_faces(all.as_ref());
        if who == "user" {
            con.execute(
                "UPDATE user_labels SET said=? WHERE file_id=? AND label_id=? AND user_id=?",
                params![said, file, label, user],
            )?;
            for f in &faces {
                con.execute(
                    "INSERT OR IGNORE INTO user_faces(file_id,label_id,user_id,face,at)
                     SELECT file_id,label_id,user_id,?4,at FROM user_labels WHERE file_id=?1 AND label_id=?2 AND user_id=?3",
                    params![file, label, user, dumps(f)],
                )?;
            }
            con.execute("UPDATE file_labels SET properties=? WHERE rowid=?", params![said, rowid])?;
            continue;
        }
        let answered: bool = con.query_row(
            "SELECT EXISTS(SELECT 1 FROM user_labels WHERE file_id=? AND label_id=? AND user_id=?)",
            params![file, label, user],
            |r| r.get(0),
        )?;
        if answered {
            // he has said it himself since
            con.execute("DELETE FROM file_labels WHERE rowid=?", [rowid])?;
            continue;
        }
        let guess = who == "archive" && yes;
        con.execute(
            "INSERT OR IGNORE INTO user_carried(file_id,label_id,user_id,who,yes,how,confidence,said,at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                file,
                label,
                user,
                if guess { "archive" } else { "historical" },
                yes,
                if how == "confirmed" { "confirmed" } else { "set" },
                confidence,
                all.as_ref().map(dumps),
                at
            ],
        )?;
        if guess {
            con.execute(
                "UPDATE OR REPLACE file_labels SET provenance='merge',source='derived',user_id=NULL,solid=0 WHERE rowid=?",
                [rowid],
            )?;
        } else {
            con.execute("UPDATE file_labels SET attribution='historical',solid=1 WHERE rowid=?", [rowid])?;
        }
    }
    Ok(())
}

/// What he said labels are.
fn label_facts(con: &Connection) -> Result<()> {
    let rows: Vec<(String, Option<String>, String, String)> = {
        let mut st = con.prepare("SELECT id,role,name,properties FROM labels")?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    let t = now();
    for (id, _, name, properties) in rows {
        let Ok(Value::Object(p)) = serde_json::from_str::<Value>(&properties) else { continue };
        for (what, value) in label_said(&name, &p) {
            // straight in, with no guess of the archive's: what it called the label is not known any more
            con.execute(
                "INSERT INTO user_label_facts(label_id,what,value,at) VALUES(?,?,?,?)",
                params![id, what, value.to_string(), t],
            )?;
        }
    }
    con.execute("DELETE FROM label_guesses", [])?;
    Ok(())
}

/// Which properties of a label are his words: (what, value). The kind of a project the archive found is its own.
pub fn label_said(name: &str, properties: &Map<String, Value>) -> Vec<(&'static str, Value)> {
    let project = crate::labels::truthy(properties.get("project_root"));
    let mut out = Vec::new();
    if crate::labels::truthy(properties.get("renamed")) {
        out.push(("name", json!(name)));
    }
    for what in said::LABEL_FACTS.into_iter().filter(|w| *w != "name") {
        match properties.get(what) {
            None | Some(Value::Null) => {}
            Some(v) if what == "kind" && project && v == "проєкт" => {}
            Some(_) if what == "sure" && !project => {}
            Some(v) => out.push((what, v.clone())),
        }
    }
    out
}

/// His answers out of `meta`, one row each.
fn his_answers(con: &Connection) -> Result<()> {
    let rows: Vec<(String, Option<String>)> = {
        let mut st = con.prepare("SELECT key,value FROM meta ORDER BY rowid")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        rows
    };
    let text = |key: &str| rows.iter().find(|r| r.0 == key).and_then(|r| r.1.clone());
    let json_of = |t: Option<String>| t.and_then(|t| serde_json::from_str::<Value>(&t).ok());
    for (key, value) in &rows {
        let Some((what, about)) = answers::from_meta(key) else { continue };
        let all = match about {
            // the row holds the answer itself: a name, a time
            Some(about) => vec![(about.to_owned(), json!(value.clone().unwrap_or_default()))],
            None => {
                let mut v = json_of(value.clone()).unwrap_or(Value::Null);
                // a copy with the labels' lasting ids says it better, when it is there
                if let Some(c) = json_of(text(&format!("{key}_uuid"))) {
                    if c.as_array().map(Vec::len) == v.as_array().map(Vec::len) {
                        v = c;
                    }
                }
                answers::apart(answers::shape(what).expect("a key of answers"), &v)
            }
        };
        for (about, v) in all {
            // the later of two answers to one question is his
            con.execute("DELETE FROM user_answers WHERE what=? AND about=?", [what, about.as_str()])?;
            con.execute(
                "INSERT INTO user_answers(what,about,value,at) VALUES(?,?,?,NULL)",
                params![what, about, v.to_string()],
            )?;
        }
        con.execute("DELETE FROM meta WHERE key IN (?1,?1||'_uuid')", [key])?;
    }
    Ok(())
}

/// Bring the archive at `path` from schema 8, 9 or 10 to the current schema. A full copy of the database is
/// written next to it first (`<name>-before-schema-11-<time>.sqlite`), and the upgrade runs in one
/// transaction, so it either happens whole or not at all. An archive that is already current is left
/// alone; any other version is refused.
pub fn upgrade(path: &Path) -> Result<Upgraded> {
    let con = Connection::open(path)?;
    prepare(&con)?;
    let found = schema_version(&con)?;
    if found == SCHEMA_VERSION {
        return Ok(Upgraded {
            from: found,
            backup: None,
        });
    }
    if !upgradable(found) {
        return Err(Error::SchemaVersion {
            found,
            expected: SCHEMA_VERSION,
        });
    }
    let backup = backup_path(path);
    con.execute("VACUUM INTO ?", [backup.to_string_lossy()])?;
    in_transaction(&con, |con| {
        if found < 9 {
            to_9(con)?;
        }
        if found < 10 {
            to_10(con)?;
        }
        to_11(con)?;
        con.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES('schema_version', ?)",
            [SCHEMA_VERSION.to_string()],
        )?;
        Ok(())
    })?;
    Ok(Upgraded {
        from: found,
        backup: Some(backup),
    })
}
