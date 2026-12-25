//! What the database says of each kind of thing, in the journal's words (docs/journal.md, section 4). Only
//! what people did: whatever the archive works out by itself is left out.

use std::collections::{BTreeMap, BTreeSet};

use indexmap::IndexMap;
use rusqlite::types::Value as Sql;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_store::Result;

use crate::line::{hash, Fields};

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
    let his: Option<(bool, String, String)> = con
        .prepare_cached("SELECT yes,how,at FROM user_labels WHERE file_id=? AND label_id=? AND user_id=1")?
        .query_row([file, label], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    type Row = (f64, String, String, f64, Option<String>, String);
    let row: Option<Row> = con
        .prepare_cached(
            "SELECT value,source,attribution,confidence,properties,updated_at FROM file_labels
             WHERE file_id=? AND label_id=? AND provenance='user' AND model='' AND coalesce(user_id,1)=1
             ORDER BY attribution='user' DESC LIMIT 1",
        )?
        .query_row([file, label], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()?;
    let mut f = Fields::new();
    match (his, &row) {
        (Some((yes, how, at)), _) => {
            f.insert("yes".into(), json!(yes));
            if how != "set" {
                f.insert("how".into(), json!(how));
            }
            f.insert("at".into(), json!(at));
        }
        (None, Some((value, source, attribution, confidence, _, at))) if attribution != "user" => {
            f.insert("yes".into(), json!(*value > 0.0));
            if source != "set" {
                f.insert("how".into(), json!(source));
            }
            f.insert("at".into(), json!(at));
            f.insert("as".into(), json!(attribution));
            f.insert("conf".into(), json!(confidence));
        }
        _ => return Ok(None),
    }
    if let Some(p) = row.and_then(|r| r.4).filter(|p| p != "null") {
        f.insert("p".into(), json_column(p));
    }
    Ok(Some(f))
}

/// The labels something is said about on a file.
pub fn marked(con: &Connection, file: &str) -> Result<Vec<String>> {
    Ok(con
        .prepare_cached(
            "SELECT label_id FROM user_labels WHERE file_id=?1 AND user_id=1 UNION
             SELECT label_id FROM file_labels WHERE file_id=?1 AND provenance='user' AND model=''
             AND attribution<>'user' AND coalesce(user_id,1)=1",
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
    let extra: Option<Option<String>> = con
        .prepare_cached("SELECT extra FROM files WHERE id=?")?
        .query_row([file], |r| r.get(0))
        .optional()?;
    let Some(extra) = extra else { return Ok(None) };
    let ex = object(extra.as_deref());
    let mut f = Fields::new();
    for (field, key) in FACTS {
        if let Some(v) = ex.get(key).filter(|v| !v.is_null()) {
            f.insert(field.into(), v.clone());
        }
    }
    Ok(Some(f))
}

/// What he says of a file and where the database keeps it (`files.extra`).
pub const FACTS: [(&str, &str); 4] =
    [("date", "date_user"), ("sensitive", "sensitive_user"), ("keep", "keep"), ("chose", "dedupe")];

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

// ---------------------------------------------------------------- his answers kept in `meta`

/// How the answers of one `meta` row are told apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// A list whose elements are sets of ids (their order means nothing).
    Sets,
    /// A list of `[a, b, yes]`: one answer for each two.
    Pairs,
    /// A list of anything.
    List,
    /// `{part: list}`.
    Parts,
    /// `{label: [files]}`.
    PerLabel,
    /// `{key: value}`.
    Map,
    /// `{key: [yes, no]}`: how many times, each device its own.
    Counts,
    /// One value.
    One,
    /// The last decision the archive does not learn from any more: written as its time.
    After,
}

/// The answers kept in `meta`: the key, its shape, how many it keeps, and the key of a copy of it.
pub const ANSWERS: [(&str, Shape, usize, Option<&str>); 11] = [
    ("labels_distinct", Shape::Sets, 2000, Some("labels_distinct_uuid")),
    ("dismissed_events", Shape::Sets, 500, Some("dismissed_events_uuid")),
    ("dups_different", Shape::Sets, usize::MAX, None),
    ("dups_keep_all", Shape::Sets, 2000, None),
    ("pair_answers", Shape::Pairs, 5000, None),
    ("face_decisions", Shape::Parts, usize::MAX, None),
    ("not_projects", Shape::List, usize::MAX, None),
    ("label_checks_kept", Shape::PerLabel, usize::MAX, None),
    ("label_checks_split_no", Shape::Map, usize::MAX, None),
    ("label_checks_answers", Shape::Counts, usize::MAX, None),
    ("label_learning_after", Shape::After, 1, None),
];
/// Keys that begin so hold one answer each.
pub const ANSWER_PREFIXES: [&str; 2] = ["named_series:", "dismissed_finding:"];

/// The shape of a `meta` row that holds answers of his; `None` for any other row. The copy of a row
/// answers for the row itself.
pub fn answer_key(key: &str) -> Option<(&str, Shape, usize)> {
    if let Some(p) = ANSWER_PREFIXES.iter().find(|p| key.starts_with(**p)) {
        return Some((key, Shape::One, p.len()));
    }
    ANSWERS
        .iter()
        .find(|a| a.0 == key || a.3 == Some(key))
        .map(|a| (a.0, a.1, a.2))
}

fn meta_json(con: &Connection, key: &str) -> Result<Option<Value>> {
    let text: Option<Option<String>> = con
        .prepare_cached("SELECT value FROM meta WHERE key=?")?
        .query_row([key], |r| r.get(0))
        .optional()?;
    Ok(text.flatten().map(|t| serde_json::from_str(&t).unwrap_or(Value::String(t))))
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

/// The answers of a `meta` row: `key/one of them` → its value, with `canon` applied to every label in it.
/// In the order the row keeps them.
pub fn answers(
    con: &Connection,
    key: &str,
    shape: Shape,
    canon: &dyn Fn(&Value) -> Result<Value>,
) -> Result<Vec<(String, Value)>> {
    if shape == Shape::One {
        let text: Option<Option<String>> = con
            .prepare_cached("SELECT value FROM meta WHERE key=?")?
            .query_row([key], |r| r.get(0))
            .optional()?;
        return Ok(text.flatten().map(|t| (format!("{key}/"), json!(t))).into_iter().collect());
    }
    let copy = ANSWERS.iter().find(|a| a.0 == key).and_then(|a| a.3);
    // the copy with the labels' lasting ids says it better, when it is there
    let mut v = meta_json(con, key)?;
    if let Some(c) = copy {
        let c = meta_json(con, c)?;
        let len = |v: &Option<Value>| v.as_ref().and_then(Value::as_array).map(Vec::len);
        if c.is_some() && len(&c) == len(&v) {
            v = c;
        }
    }
    let Some(v) = v else { return Ok(Vec::new()) };
    let mut out: IndexMap<String, Value> = IndexMap::new();
    // the later of two answers to the same question counts
    let mut put = |id: String, v: Value| {
        out.insert(id, v);
    };
    match shape {
        Shape::One => {}
        Shape::After => {
            let id = v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
            if let Some(at) = decision_time(con, id)? {
                put(format!("{key}/"), json!(at));
            }
        }
        Shape::Sets | Shape::Pairs | Shape::List => {
            for e in v.as_array().into_iter().flatten() {
                let (id, now) = element(shape, &canon(e)?);
                if !empty_now(shape, e, &now) {
                    put(format!("{key}/{id}"), now);
                }
            }
        }
        Shape::Parts => {
            for (part, list) in v.as_object().into_iter().flatten() {
                for e in list.as_array().into_iter().flatten() {
                    let (id, e) = element(Shape::List, &canon(e)?);
                    put(format!("{key}/{part}/{id}"), e);
                }
            }
        }
        Shape::PerLabel => {
            for (label, files) in v.as_object().into_iter().flatten() {
                let label = canon(&json!(label))?;
                for f in files.as_array().into_iter().flatten().filter_map(Value::as_str) {
                    put(format!("{key}/{}|{f}", label.as_str().unwrap_or("")), json!(true));
                }
            }
        }
        Shape::Map | Shape::Counts => {
            for (k, v) in v.as_object().into_iter().flatten() {
                let k = canon(&json!(k))?;
                put(format!("{key}/{}", k.as_str().unwrap_or("")), v.clone());
            }
        }
    }
    Ok(out.into_iter().collect())
}

/// An answer about two labels that are one label now says nothing any more.
pub fn empty_now(shape: Shape, before: &Value, now: &Value) -> bool {
    let len = |v: &Value| v.as_array().map_or(0, Vec::len);
    shape == Shape::Sets && len(before) > 1 && len(now) < 2
}

/// What one element of a list is called, and the element with its ids in a fixed order.
pub fn element(shape: Shape, e: &Value) -> (String, Value) {
    let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    match (shape, e.as_array()) {
        (Shape::Pairs, Some(p)) if p.len() == 3 => {
            let mut two = [text(&p[0]), text(&p[1])];
            two.sort();
            (hash(&[&two[0], &two[1]]), json!([two[0], two[1], p[2]]))
        }
        (Shape::Sets, Some(s)) => {
            let set: BTreeSet<String> = s.iter().map(text).collect();
            let words: Vec<&str> = set.iter().map(String::as_str).collect();
            (hash(&words), json!(set))
        }
        _ => (hash(&[&sorted(e).to_string()]), e.clone()),
    }
}

/// The same JSON with the keys of every object in order.
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let m: BTreeMap<&String, Value> = m.iter().map(|(k, v)| (k, sorted(v))).collect();
            Value::Object(m.into_iter().map(|(k, v)| (k.clone(), v)).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        v => v.clone(),
    }
}

/// A row of `meta` put together from its answers, oldest first.
pub fn answers_row(con: &Connection, key: &str, shape: Shape, cap: usize, all: &[(String, Value)]) -> Result<Option<String>> {
    if all.is_empty() {
        return Ok(None);
    }
    let rest = |id: &str| id.strip_prefix(key).and_then(|r| r.strip_prefix('/')).unwrap_or(id).to_owned();
    let v = match shape {
        Shape::One => match &all[0].1 {
            Value::String(s) => return Ok(Some(s.clone())),
            v => v.clone(),
        },
        Shape::After => json!(decision_before(con, all[0].1.as_str().unwrap_or(""))?),
        Shape::Sets | Shape::Pairs | Shape::List => {
            let from = all.len().saturating_sub(cap);
            Value::Array(all[from..].iter().map(|(_, v)| v.clone()).collect())
        }
        Shape::Parts => {
            let mut m: BTreeMap<String, Vec<Value>> = BTreeMap::new();
            for (id, v) in all {
                let part = rest(id).split('/').next().unwrap_or("").to_owned();
                m.entry(part).or_default().push(v.clone());
            }
            json!(m)
        }
        Shape::PerLabel => {
            let mut m: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (id, _) in all {
                let id = rest(id);
                let (l, f) = crate::state::halves(&id);
                m.entry(l.to_owned()).or_default().insert(f.to_owned());
            }
            json!(m)
        }
        Shape::Map | Shape::Counts => {
            let m: BTreeMap<String, Value> = all.iter().map(|(id, v)| (rest(id), v.clone())).collect();
            json!(m)
        }
    };
    Ok(Some(skrynia_store::dumps(&v)))
}

/// Whether a row of `meta` (and its copy) says this already, in whatever order.
pub fn has_answers(con: &Connection, key: &str, text: Option<&str>) -> Result<bool> {
    fn any_order(v: &Value) -> String {
        match v {
            Value::Array(a) => {
                let mut a: Vec<String> = a.iter().map(any_order).collect();
                a.sort();
                format!("[{}]", a.join(","))
            }
            Value::Object(m) => {
                let mut m: Vec<String> = m.iter().map(|(k, v)| format!("{k}:{}", any_order(v))).collect();
                m.sort();
                format!("{{{}}}", m.join(","))
            }
            v => v.to_string(),
        }
    }
    let want = text.map(|t| any_order(&serde_json::from_str(t).unwrap_or_else(|_| json!(t))));
    let copy = ANSWERS.iter().find(|a| a.0 == key).and_then(|a| a.3);
    for k in [Some(key), copy].into_iter().flatten() {
        if meta_json(con, k)?.map(|v| any_order(&v)) != want {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Write a row of `meta` (and its copy); `None` takes it away.
pub fn write_answers(con: &Connection, key: &str, text: Option<String>) -> Result<()> {
    let copy = ANSWERS.iter().find(|a| a.0 == key).and_then(|a| a.3);
    for k in [Some(key), copy].into_iter().flatten() {
        match &text {
            Some(t) => con.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2 WHERE value IS NOT ?2",
                params![k, t],
            )?,
            None => con.execute("DELETE FROM meta WHERE key=?", [k])?,
        };
    }
    Ok(())
}
