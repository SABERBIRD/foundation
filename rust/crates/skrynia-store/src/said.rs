//! What the user says, apart from what the archive works out (docs/layers.md; schema/v11.sql).
//!
//! Everything here is written only when a person did it, or when the journal brings his word from another
//! device. The archive's own tables carry copies of it for the pages; the database keeps them equal.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::{dumps, now, require_write, Result};

// ---------------------------------------------------------------- facts of a file

/// What he said of a file itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    /// When it was made, above EXIF and the name.
    pub date: Option<String>,
    /// «Чутливе»: yes or no.
    pub sensitive: Option<bool>,
    /// «Лишити»: not offered for removal as a copy.
    pub keep: Option<bool>,
    /// He chose another copy instead of this file: why, and which.
    pub chose: Option<Value>,
}

impl Facts {
    pub fn is_empty(&self) -> bool {
        *self == Facts::default()
    }
}

/// What he said of a file; nothing when he said nothing.
pub fn facts(con: &Connection, file: &str) -> Result<Facts> {
    Ok(con
        .prepare_cached("SELECT date,sensitive,keep,chose FROM user_facts WHERE file_id=?")?
        .query_row([file], |r| {
            Ok(Facts {
                date: r.get(0)?,
                sensitive: r.get(1)?,
                keep: r.get(2)?,
                chose: r.get::<_, Option<String>>(3)?.map(|t| serde_json::from_str(&t).unwrap_or(Value::String(t))),
            })
        })
        .optional()?
        .unwrap_or_default())
}

/// Write what he says of a file, all of it.
pub fn set_facts(con: &Connection, file: &str, f: &Facts) -> Result<()> {
    require_write(con)?;
    if facts(con, file)? == *f {
        return Ok(());
    }
    if f.is_empty() {
        con.prepare_cached("DELETE FROM user_facts WHERE file_id=?")?.execute([file])?;
        return Ok(());
    }
    con.prepare_cached(
        "INSERT INTO user_facts(file_id,date,sensitive,keep,chose,at) VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(file_id) DO UPDATE SET date=?2,sensitive=?3,keep=?4,chose=?5,at=?6",
    )?
    .execute(params![file, f.date, f.sensitive, f.keep, f.chose.as_ref().map(dumps), now()])?;
    Ok(())
}

/// Change some of what he says of a file.
pub fn change_facts(con: &Connection, file: &str, change: impl FnOnce(&mut Facts)) -> Result<Facts> {
    let mut f = facts(con, file)?;
    change(&mut f);
    set_facts(con, file, &f)?;
    Ok(f)
}

// ---------------------------------------------------------------- facts of a label

/// What he can say a label is.
pub const LABEL_FACTS: [&str; 7] = ["name", "hidden", "nsfw", "sensitive", "kind", "sure", "title"];

/// He says what a label is; `None` takes his word back, and the archive's own is there again.
pub fn say_label(con: &Connection, label: &str, what: &str, value: Option<&Value>) -> Result<()> {
    require_write(con)?;
    match value.filter(|v| !v.is_null()) {
        Some(v) => con
            .prepare_cached(
                "INSERT INTO user_label_facts(label_id,what,value,at) SELECT id,?2,?3,?4 FROM labels WHERE id=?1
                 ON CONFLICT(label_id,what) DO UPDATE SET value=excluded.value,at=excluded.at
                 WHERE value<>excluded.value",
            )?
            .execute(params![label, what, v.to_string(), now()])?,
        None => con
            .prepare_cached("DELETE FROM user_label_facts WHERE label_id=? AND what=?")?
            .execute([label, what])?,
    };
    Ok(())
}

/// What he said a label is.
pub fn label_facts(con: &Connection, label: &str) -> Result<Map<String, Value>> {
    Ok(con
        .prepare_cached("SELECT what,value FROM user_label_facts WHERE label_id=? ORDER BY what")?
        .query_map([label], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|(k, v)| (k, serde_json::from_str(&v).unwrap_or(Value::Null)))
        .collect())
}

/// His own name for a label.
pub fn name_label(con: &Connection, label: &str, name: &str) -> Result<()> {
    say_label(con, label, "name", Some(&json!(name)))
}

// ---------------------------------------------------------------- faces

/// The faces he named with a label on a file, in the order he named them.
pub fn faces(con: &Connection, file: &str, label: &str) -> Result<Vec<Value>> {
    Ok(con
        .prepare_cached("SELECT face FROM user_faces WHERE file_id=? AND label_id=? AND user_id=1 ORDER BY rowid")?
        .query_map([file, label], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|t| serde_json::from_str(&t).ok())
        .collect())
}

/// The faces a label is said about on a file, all of them. His statement about the label is there already.
pub fn set_faces(con: &Connection, file: &str, label: &str, faces: &[Value]) -> Result<()> {
    require_write(con)?;
    if self::faces(con, file, label)? == faces {
        return Ok(());
    }
    con.prepare_cached("DELETE FROM user_faces WHERE file_id=? AND label_id=? AND user_id=1")?.execute([file, label])?;
    let t = now();
    for f in faces {
        con.prepare_cached("INSERT OR IGNORE INTO user_faces(file_id,label_id,user_id,face,at) VALUES(?,?,1,?,?)")?
            .execute(params![file, label, dumps(f), t])?;
    }
    Ok(())
}

/// What he said with a label on a file, in one: `said` of his statement and the faces it names.
pub fn with_faces(said: Option<&str>, faces: Vec<Value>) -> Option<Value> {
    let said = said.map(|t| serde_json::from_str::<Value>(t).unwrap_or_else(|_| json!(t)));
    if faces.is_empty() {
        return said.filter(|v| !v.is_null());
    }
    let mut m = match said {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    m.insert("faces".into(), Value::Array(faces));
    Some(Value::Object(m))
}

/// The other way: the faces out of it, and the rest as `said`.
pub fn without_faces(all: Option<&Value>) -> (Option<String>, Vec<Value>) {
    match all {
        Some(Value::Object(m)) => {
            let mut m = m.clone();
            match m.shift_remove("faces") {
                Some(Value::Array(faces)) => ((!m.is_empty()).then(|| dumps(&Value::Object(m))), faces),
                Some(other) => {
                    m.insert("faces".into(), other);
                    (Some(dumps(&Value::Object(m))), Vec::new())
                }
                None => (Some(dumps(&Value::Object(m))), Vec::new()),
            }
        }
        None | Some(Value::Null) => (None, Vec::new()),
        Some(v) => (Some(dumps(v)), Vec::new()),
    }
}
