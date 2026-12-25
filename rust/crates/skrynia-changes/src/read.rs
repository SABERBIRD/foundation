//! What the database says of each kind of thing, in the journal's words (docs/journal.md, section 4). Only
//! what people did: whatever the archive works out by itself is left out.

use std::collections::BTreeMap;

use indexmap::IndexMap;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_store::said::{self, Facts};
use skrynia_store::{answers, Result};

use crate::line::{hash, Fields};
pub use skrynia_store::answers::{element, Shape};

/// The roles of labels a person makes.
const HIS_ROLES: [&str; 4] = ["tag", "entity", "collection", "smart"];
/// Properties the archive works out, never written down.
const WORKED_OUT: [&str; 8] = ["start", "end", "size", "confidence", "last_batch", "quality", "aliases", "learn"];
/// What a person can say about a label the archive made.
const SAID: [&str; 6] = ["renamed", "nsfw", "hidden", "sensitive", "kind", "title"];
/// What a label the archive made is called: written once, so that the label can be found again, then left.
pub const NAMED_ONCE: [&str; 6] = ["name", "role", "parent", "level", "own", "made"];

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn object(text: Option<&str>) -> Map<String, Value> {
    match text.map(serde_json::from_str::<Value>) {
        Some(Ok(Value::Object(m))) => m,
        _ => Map::new(),
    }
}

/// JSON text of a column as JSON when it comes back the same, else as text.
pub fn json_column(text: String) -> Value {
    match serde_json::from_str::<Value>(&text) {
        Ok(v) if (v.is_array() || v.is_object()) && skrynia_store::dumps(&v) == text => v,
        _ => Value::String(text),
    }
}

/// The text of a column written by [`json_column`].
pub fn column_text(v: Option<&Value>, empty: &str) -> String {
    match v {
        None | Some(Value::Null) => empty.to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => skrynia_store::dumps(v),
    }
}

/// Whether a property of a label goes into the journal.
pub fn said_property(key: &str, his: bool, project: bool) -> bool {
    if his {
        !WORKED_OUT.contains(&key) && (key != "sure" || project)
    } else {
        SAID.contains(&key) || (project && (key == "sure" || key == "project_root"))
    }
}

/// A label as the database has it.
pub struct Label {
    pub fields: Fields,
    /// Made or named by a person (else the archive made it).
    pub his: bool,
}

pub fn label(con: &Connection, id: &str) -> Result<Option<Label>> {
    type Row = (String, Option<String>, Sql, String, Option<i64>, String, String);
    let row: Option<Row> = con
        .prepare_cached(
            "SELECT name,role,context_parent,level,author,properties,created_at FROM labels WHERE id=?",
        )?
        .query_row([id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
        })
        .optional()?;
    let Some((name, role, parent, level, author, properties, made)) = row else { return Ok(None) };
    let props = object(Some(&properties));
    let project = truthy(props.get("project_root"));
    let mut f = Fields::new();
    f.insert("name".into(), json!(name));
    if let Some(r) = &role {
        f.insert("role".into(), json!(r));
    }
    if let Sql::Text(p) = parent {
        if p != "0" {
            f.insert("parent".into(), json!(p));
        }
    }
    f.insert("level".into(), json!(level));
    if author.is_some() {
        f.insert("own".into(), json!(true));
    }
    f.insert("made".into(), json!(made));
    let mut his = (role.as_deref().is_some_and(|r| HIS_ROLES.contains(&r)) && !project) || truthy(props.get("renamed"));
    let part: Option<String> = con
        .prepare_cached("SELECT to_id FROM label_links WHERE from_id=? AND legacy=2")?
        .query_row([id], |r| r.get(0))
        .optional()?;
    if let Some(p) = part {
        f.insert("part_of".into(), json!(p));
        his = true;
    }
    let mine: Option<String> = con
        .prepare_cached("SELECT name FROM personal_label_names WHERE label_id=? AND user_id=1")?
        .query_row([id], |r| r.get(0))
        .optional()?;
    if let Some(n) = mine {
        f.insert("my_name".into(), json!(n));
        his = true;
    }
    let words: Vec<(String, String)> = con
        .prepare_cached("SELECT folded,alias FROM label_aliases WHERE label_id=? AND user_id=1 ORDER BY folded")?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (folded, alias) in words {
        f.insert(format!("a.{folded}"), json!(alias));
        his = true;
    }
    for (k, v) in props {
        if !v.is_null() && said_property(&k, his, project) {
            f.insert(format!("p.{k}"), v);
        }
    }
    if !his {
        f.insert("auto".into(), json!(true));
    }
    Ok(Some(Label { fields: f, his }))
}

/// What is said about a label on a file: his own word, or a membership his merge carried over (`as`).
pub fn mark(con: &Connection, label: &str, file: &str) -> Result<Option<Fields>> {
    type His = (bool, String, String, Option<String>);
    let his: Option<His> = con
        .prepare_cached("SELECT yes,how,at,said FROM user_labels WHERE file_id=? AND label_id=? AND user_id=1")?
        .query_row([file, label], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    type Carried = (bool, String, String, Option<String>, String, f64);
    let mut f = Fields::new();
    let said = if let Some((yes, how, at, said)) = his {
        f.insert("yes".into(), json!(yes));
        if how != "set" {
            f.insert("how".into(), json!(how));
        }
        f.insert("at".into(), json!(at));
        said::with_faces(said.as_deref(), said::faces(con, file, label)?)
    } else {
        let row: Option<Carried> = con
            .prepare_cached(
                "SELECT yes,how,at,said,who,confidence FROM user_carried WHERE file_id=? AND label_id=? AND user_id=1",
            )?
            .query_row([file, label], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .optional()?;
        let Some((yes, how, at, said, who, confidence)) = row else { return Ok(None) };
        f.insert("yes".into(), json!(yes));
        if how != "set" {
            f.insert("how".into(), json!(how));
        }
        f.insert("at".into(), json!(at));
        f.insert("as".into(), json!(who));
        f.insert("conf".into(), json!(confidence));
        said::with_faces(said.as_deref(), Vec::new())
    };
    if let Some(p) = said {
        f.insert("p".into(), p);
    }
    Ok(Some(f))
}

/// The labels something is said about on a file.
pub fn marked(con: &Connection, file: &str) -> Result<Vec<String>> {
    Ok(con
        .prepare_cached(
            "SELECT label_id FROM user_labels WHERE file_id=?1 AND user_id=1 UNION
             SELECT label_id FROM user_carried WHERE file_id=?1 AND user_id=1",
        )?
        .query_map([file], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn exists(con: &Connection, table: &str, id: &str) -> Result<bool> {
    Ok(con
        .prepare_cached(&format!("SELECT 1 FROM {table} WHERE id=?"))?
        .query_row([id], |_| Ok(()))
        .optional()?
        .is_some())
}

/// What he said about a file; `None` when the file is not here.
pub fn fact(con: &Connection, file: &str) -> Result<Option<Fields>> {
    if !exists(con, "files", file)? {
        return Ok(None);
    }
    Ok(Some(said_of(&said::facts(con, file)?)))
}

fn said_of(f: &Facts) -> Fields {
    let mut out = Fields::new();
    let fields = [
        ("date", f.date.as_ref().map(|v| json!(v))),
        ("sensitive", f.sensitive.map(|v| json!(v))),
        ("keep", f.keep.map(|v| json!(v))),
        ("chose", f.chose.clone()),
    ];
    for (k, v) in fields {
        if let Some(v) = v {
            out.insert(k.into(), v);
        }
    }
    out
}

/// The facts of a file as the journal says them.
pub fn facts_of(f: &Fields) -> Facts {
    let yes = |k: &str| f.get(k).filter(|v| !v.is_null()).map(|v| truthy(Some(v)));
    Facts {
        date: f.get("date").and_then(Value::as_str).map(str::to_owned),
        sensitive: yes("sensitive"),
        keep: yes("keep"),
        chose: f.get("chose").filter(|v| !v.is_null()).cloned(),
    }
}

/// The same facts said in one way: an older version wrote a yes as 1.
pub fn in_one_way(f: &Fields) -> Fields {
    said_of(&facts_of(f))
}

/// Where a file came from: `file|hash of the path` → fields.
pub fn origins(con: &Connection, file: &str) -> Result<BTreeMap<String, Fields>> {
    let mut st = con.prepare_cached(
        "SELECT path,rel,mtime,ctime,batch_id,parent_file_id,seen_at FROM origins WHERE file_id=? ORDER BY id",
    )?;
    let mut rows = st.query([file])?;
    let mut out = BTreeMap::new();
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        let mut f = Fields::new();
        f.insert("path".into(), json!(path));
        f.insert("rel".into(), json!(r.get::<_, String>(1)?));
        for (i, k) in [(2, "mtime"), (3, "ctime"), (5, "parent"), (6, "at")] {
            if let Some(v) = r.get::<_, Option<String>>(i)? {
                f.insert(k.into(), json!(v));
            }
        }
        if let Some(b) = r.get::<_, Option<i64>>(4)? {
            f.insert("batch".into(), json!(b));
        }
        out.insert(format!("{file}|{}", hash(&[&path])), f);
    }
    Ok(out)
}

pub fn batch(con: &Connection, id: i64) -> Result<Option<Fields>> {
    Ok(con
        .prepare_cached("SELECT kind,root,started_at,finished_at,undone_at,stats FROM batches WHERE id=?")?
        .query_row([id], |r| {
            let mut f = Fields::new();
            for (i, k) in ["what", "root", "started", "finished", "undone"].iter().enumerate() {
                if let Some(v) = r.get::<_, Option<String>>(i)? {
                    f.insert((*k).into(), json!(v));
                }
            }
            f.insert("stats".into(), json_column(r.get::<_, String>(5)?));
            Ok(f)
        })
        .optional()?)
}

/// A link he drew between two labels: `from|to|direction`.
pub fn link(con: &Connection, id: &str) -> Result<Option<Fields>> {
    let mut p = id.split('|');
    let (from, to, dir) = (p.next().unwrap_or(""), p.next().unwrap_or(""), p.next().unwrap_or(""));
    Ok(con
        .prepare_cached(
            "SELECT strength FROM label_links WHERE from_id=? AND to_id=? AND direction=? AND source='user' AND legacy=0",
        )?
        .query_row([from, to, dir], |r| r.get::<_, f64>(0))
        .optional()?
        .map(|s| [("strength".to_owned(), json!(s))].into_iter().collect()))
}

// ---------------------------------------------------------------- append-only rows

/// Tables whose rows are only added: (kind, table, columns). JSON columns are written as JSON.
pub const ROWS: [(&str, &str, &[&str]); 2] = [
    (
        "decision",
        "decisions",
        &[
            "at", "user_id", "action", "files", "labels", "answered_proposal", "confidence", "evidence", "versions",
            "session", "unanswered", "details", "label_uuids",
        ],
    ),
    ("act", "journal", &["at", "user_id", "batch_id", "action", "entity", "entity_id", "data", "label_refs"]),
];

/// The longest text one column of a row goes into the journal with: only what lets a merge be taken back
/// on another device is ever longer.
const LONGEST: usize = 1 << 20;

/// One row as the journal has it; `None` when it is gone, or says what the journal has already in other
/// words (a file was added).
pub fn row(con: &Connection, kind: &str, id: i64) -> Result<Option<Fields>> {
    let Some((_, table, columns)) = ROWS.iter().find(|r| r.0 == kind) else { return Ok(None) };
    let found: Option<Fields> = con
        .prepare_cached(&format!("SELECT {} FROM {table} WHERE id=?", columns.join(",")))?
        .query_row([id], |r| {
            let mut f = Fields::new();
            for (i, c) in columns.iter().enumerate() {
                let v = match r.get::<_, Sql>(i)? {
                    Sql::Null | Sql::Blob(_) => continue,
                    Sql::Integer(x) => json!(x),
                    Sql::Real(x) => json!(x),
                    Sql::Text(t) if t.len() > LONGEST => json!("{}"),
                    Sql::Text(t) if t.starts_with(['[', '{']) => json_column(t),
                    Sql::Text(t) => json!(t),
                };
                f.insert((*c).to_owned(), v);
            }
            Ok(f)
        })
        .optional()?;
    Ok(found.filter(|f| kind != "act" || !matches!(f["action"].as_str(), Some("add" | "copy-seen"))))
}

// ---------------------------------------------------------------- his answers

/// Keys that begin so hold one answer each: `named_series:KEY`.
const ONES: [&str; 2] = [answers::NAMED_SERIES, answers::NOT_FINDING];

/// The key an answer of the journal belongs to: `key/what about` → key.
pub fn key_of(id: &str) -> &str {
    if one(id).is_some() {
        return id.strip_suffix('/').unwrap_or(id);
    }
    id.split_once('/').map_or(id, |k| k.0)
}

/// A key that holds one answer: what was asked and about what.
pub fn one(key: &str) -> Option<(&'static str, &str)> {
    ONES.iter().find_map(|o| Some((*o, key.strip_prefix(o)?.strip_prefix(':')?)))
}

/// The shape of the answers of a key; `None` for anything that is no answer of his.
pub fn shape_of(key: &str) -> Option<Shape> {
    if one(key).is_some() {
        return Some(Shape::One);
    }
    answers::shape(key)
}

/// The id of a decision by its time, and back.
pub fn decision_time(con: &Connection, id: i64) -> Result<Option<String>> {
    Ok(con
        .query_row("SELECT at FROM decisions WHERE id<=? ORDER BY id DESC LIMIT 1", [id], |r| r.get(0))
        .optional()?)
}

pub fn decision_before(con: &Connection, at: &str) -> Result<i64> {
    Ok(con.query_row("SELECT coalesce(max(id),0) FROM decisions WHERE at<=?", [at], |r| r.get(0))?)
}

/// The answers of a key: `key/one of them` → its value, with `canon` applied to every label in it. Oldest
/// first.
pub fn answers(
    con: &Connection,
    key: &str,
    shape: Shape,
    canon: &dyn Fn(&Value) -> Result<Value>,
) -> Result<Vec<(String, Value)>> {
    if let Some((what, about)) = one(key) {
        return Ok(answers::get(con, what, about)?.map(|v| (format!("{key}/"), v)).into_iter().collect());
    }
    let mut out: IndexMap<String, Value> = IndexMap::new();
    for (about, v) in answers::all(con, key)? {
        let named = |v: &str| -> Result<String> { Ok(canon(&json!(v))?.as_str().unwrap_or("").to_owned()) };
        let (id, v) = match shape {
            Shape::One => continue,
            Shape::After => {
                let id = v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                let Some(at) = decision_time(con, id)? else { continue };
                (String::new(), json!(at))
            }
            Shape::Sets | Shape::Pairs | Shape::List => {
                let (id, now) = element(shape, &canon(&v)?);
                if empty_now(shape, &v, &now) {
                    continue;
                }
                (id, now)
            }
            Shape::Parts => {
                let (id, v) = element(Shape::List, &canon(&v)?);
                (format!("{}/{id}", about.split('/').next().unwrap_or("")), v)
            }
            Shape::PerLabel => {
                let (l, f) = crate::state::halves(&about);
                (format!("{}|{f}", named(l)?), v)
            }
            Shape::Map | Shape::Counts => (named(&about)?, v),
        };
        // the later of two answers to the same question counts
        out.insert(format!("{key}/{id}"), v);
    }
    Ok(out.into_iter().collect())
}

/// An answer about two labels that are one label now says nothing any more.
pub fn empty_now(shape: Shape, before: &Value, now: &Value) -> bool {
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    shape == Shape::Sets && len(before) > 1 && len(now) < 2
}

/// Bring the answers of a key in the database to what the journal says; whether anything changed.
pub fn write_answers(con: &Connection, key: &str, shape: Shape, all: &[(String, Value)]) -> Result<bool> {
    if let Some((what, about)) = one(key) {
        let new = all.first().map(|a| &a.1);
        if answers::get(con, what, about)?.as_ref() == new {
            return Ok(false);
        }
        match new {
            Some(v) => answers::say(con, what, about, v)?,
            None => answers::take_back(con, what, about)?,
        }
        return Ok(true);
    }
    let rest = |id: &str| id.strip_prefix(key).and_then(|r| r.strip_prefix('/')).unwrap_or(id).to_owned();
    let mut new: Vec<(String, Value)> = all.iter().map(|(id, v)| (rest(id), v.clone())).collect();
    if shape == Shape::After {
        // decisions come with their own numbers here
        new.truncate(1);
        for a in &mut new {
            a.1 = json!(decision_before(con, a.1.as_str().unwrap_or(""))?);
        }
    }
    let had: BTreeMap<String, Value> = answers::all(con, key)?.into_iter().collect();
    if had == new.iter().cloned().collect() {
        return Ok(false);
    }
    answers::put(con, key, &new)?;
    Ok(true)
}

/// One answer of those the archive learns copies from, by the files it is about: its id in the journal and what it
/// says there. `me`: this device, whose answers are counted by themselves.
pub fn example(con: &Connection, about: &str, me: &str) -> Result<(String, Option<Fields>)> {
    let (a, b) = crate::state::halves(about);
    let id = hash(&[a, b]);
    let said = answers::get(con, answers::COPY_EXAMPLES, about)?.map(|v| {
        let mut f = Fields::new();
        for (k, v) in [("a", json!(a)), ("b", json!(b)), ("y", v["y"].clone()), ("x", v["x"].clone())] {
            f.insert(k.into(), v);
        }
        f.insert("answer".into(), json!(format!("{me}:{}", v["answer"])));
        f
    });
    Ok((id, said))
}
