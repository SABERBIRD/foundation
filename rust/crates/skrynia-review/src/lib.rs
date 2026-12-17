//! What the user decides about labels and files, what the archive shows him to decide, and the events the
//! archive proposes (Python: the actions of `web.py`, `labelops`, `folders`, `decisions`, `discoveries`,
//! `checks.derive`, `checks.questions`, `events`).
//!
//! The rules of 2026-12-12 hold throughout: nothing about labels changes on its own. Every function that
//! writes is the user's own action (run it through the writer at user priority) or, for [`events`] and
//! [`derive`], the archive's proposals and their bookkeeping (background priority). A proposal never
//! becomes a label until the user confirms it.
//!
//! - [`decisions`]: what the user decided and what the archive had shown him, kept for learning;
//! - [`actions`]: marks, the «Точно ні», the bin, dates, renaming, hiding, undo;
//! - [`labelops`]: merging labels, «це різні», «частина», the kind of a label, event ↔ label;
//! - [`folders`]: folders as places files came from, and «забути папку»;
//! - [`derive`]: memberships that follow the user's directed label links;
//! - [`findings`]: the «Знахідки» page: labels, proposals, the same thing, series;
//! - [`events`]: outings from the fused graphs as proposed events (never applied without the user).

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};

pub mod actions;
pub mod background;
pub mod decisions;
pub mod derive;
pub mod events;
pub mod findings;
pub mod folders;
pub mod labelops;
pub mod matching;
pub mod tree;
pub mod unsure;

pub use skrynia_labels::{SENSITIVE, UNCERTAIN};

/// What can go wrong: the store, or a refusal for the user (in his language).
#[derive(Debug)]
pub enum Error {
    Store(skrynia_store::Error),
    /// Nothing was written: the request does not fit (a stale group, a missing label, a bad name).
    Refused(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Store(e) => write!(f, "{e}"),
            Error::Refused(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<skrynia_store::Error> for Error {
    fn from(e: skrynia_store::Error) -> Self {
        Error::Store(e)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Store(e.into())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Store(e.into())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn refuse<T>(message: &str) -> Result<T> {
    Err(Error::Refused(message.to_owned()))
}

/// For a writer job: a refusal commits nothing (refusals come before any write) and is handed back as
/// the inner error; a store error rolls the whole job back.
pub fn job<T>(r: Result<T>) -> skrynia_store::Result<std::result::Result<T, String>> {
    match r {
        Ok(v) => Ok(Ok(v)),
        Err(Error::Refused(m)) => Ok(Err(m)),
        Err(Error::Store(e)) => Err(e),
    }
}

/// A file id: the SHA-256 of its content, in lower-case hex.
pub fn is_file_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The ids that are file ids, each once, in their order.
pub(crate) fn file_ids(ids: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.iter()
        .filter(|f| is_file_id(f) && seen.insert((*f).clone()))
        .cloned()
        .collect()
}

pub(crate) fn object(text: Option<String>) -> Map<String, Value> {
    match text.as_deref().map(serde_json::from_str::<Value>) {
        Some(Ok(Value::Object(m))) => m,
        _ => Map::new(),
    }
}

/// The properties of a label (`label_details.extra`, with `part_of`).
pub(crate) fn label_extra(con: &Connection, lid: &str) -> Result<Map<String, Value>> {
    let raw: Option<Option<String>> = con
        .query_row("SELECT extra FROM label_details WHERE id=?", [lid], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(object(raw.flatten()))
}

pub(crate) fn set_label_extra(
    con: &Connection,
    lid: &str,
    extra: &Map<String, Value>,
) -> Result<()> {
    con.execute(
        "UPDATE label_details SET extra=? WHERE id=?",
        rusqlite::params![skrynia_store::dumps(&Value::Object(extra.clone())), lid],
    )?;
    Ok(())
}

pub(crate) fn file_extra(con: &Connection, fid: &str) -> Result<Map<String, Value>> {
    let raw: Option<Option<String>> = con
        .query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?;
    Ok(object(raw.flatten()))
}

pub(crate) fn meta(con: &Connection, key: &str) -> Result<Option<Value>> {
    let raw: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str(&s).ok()))
}

pub(crate) fn set_meta(con: &Connection, key: &str, value: &Value) -> Result<()> {
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)",
        rusqlite::params![key, skrynia_store::dumps(value)],
    )?;
    Ok(())
}

/// The service label «Невпевнено».
pub(crate) fn uncertain(con: &Connection) -> Result<String> {
    use skrynia_store::labels::{label_id, Scope};
    Ok(label_id(
        con,
        "service",
        UNCERTAIN,
        None,
        None,
        None,
        Scope::Own,
    )?)
}

/// How much one explicit statement on a label is trusted.
pub(crate) fn weight(con: &Connection, lid: &str) -> Result<f64> {
    Ok(skrynia_graphs::suggest::statement_weight(con, lid)?)
}

/// A label the user can see: (type, name, parent, level, extra).
pub(crate) struct Label {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub parent: String,
    pub level: String,
    pub extra: Map<String, Value>,
}

pub(crate) fn visible_label(con: &Connection, lid: &str) -> Result<Option<Label>> {
    Ok(con
        .query_row(
            "SELECT id,type,name,CAST(parent_id AS TEXT),level,extra FROM label_details WHERE id=?
             AND (level='shared' OR author IS NULL OR author=1)",
            [lid],
            |r| {
                Ok(Label {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    name: r.get(2)?,
                    parent: r.get::<_, Option<String>>(3)?.unwrap_or_else(|| "0".into()),
                    level: r.get(4)?,
                    extra: object(r.get(5)?),
                })
            },
        )
        .optional()?)
}

/// Queue the background regrouping of events (`db.enqueue(con, "regroup", "", 0, priority=40)`).
pub(crate) fn regroup_later(con: &Connection) -> Result<()> {
    skrynia_store::queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

/// Queue the background recheck of a label's suggestions.
pub(crate) fn recheck_later(con: &Connection, lid: Option<&str>) -> Result<()> {
    skrynia_store::queue::enqueue(con, "recheck", "", lid, 90)?;
    Ok(())
}

pub(crate) fn log(
    con: &Connection,
    action: &str,
    entity: &str,
    id: &str,
    data: Value,
) -> Result<()> {
    let data = match data {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    skrynia_store::journal::log(
        con,
        action,
        entity,
        &Value::String(id.to_owned()),
        Some(&data),
        None,
        Some(1),
    )?;
    Ok(())
}

pub(crate) fn reindex(con: &Connection, fid: &str) -> Result<()> {
    skrynia_store::upgrade::reindex_labels(con, fid)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    use rusqlite::{params, Connection};
    use skrynia_store::Archive;

    /// A new archive with `n` pictures a minute apart (ids `1…`, `2…`).
    /// His answers so far as the graphs keep them: enough of both kinds for the archive to be taught.
    pub fn teach(con: &Connection) {
        let rows: Vec<(String, String, bool)> = (0..skrynia_graphs::weigh::MIN_ANSWERS + 2)
            .map(|i| (format!("a{i}"), format!("b{i}"), i % 2 == 0))
            .collect();
        con.execute(
            "INSERT OR REPLACE INTO meta VALUES('pair_answers', ?)",
            [serde_json::to_string(&rows).unwrap()],
        )
        .unwrap();
    }

    pub fn archive(n: usize) -> (tempfile::TempDir, Archive, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let mut a = Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
        a.ensure_defaults(&dir.path().join("Оригінали")).unwrap();
        let ids = a
            .write(|con| {
                let mut ids = Vec::new();
                for k in 1..=n {
                    let id = format!("{k:064x}");
                    con.execute(
                        "INSERT INTO files(id,size,ext,kind,taken_at,date_source,added_at,extra)
                         VALUES(?,1,'.jpg','image',?,'exif','2026-01-01','{\"date_reliability\": 0.9}')",
                        params![id, format!("2024-05-01T10:{:02}:00", k % 60)],
                    )?;
                    con.execute(
                        "INSERT INTO origins(file_id,path,rel,seen_at) VALUES(?,?,?,'2026-01-01')",
                        params![id, format!("C:/x/{k}.jpg"), format!("Фото/Похід/{k}.jpg")],
                    )?;
                    ids.push(id);
                }
                Ok(ids)
            })
            .unwrap();
        (dir, a, ids)
    }

    pub fn count(con: &Connection, sql: &str) -> i64 {
        con.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}
