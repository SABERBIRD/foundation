//! His answers to what the archive asked, one row an answer (`user_answers`, docs/layers.md): "these two
//! labels are different", "not duplicates", "an ordinary folder, not a project"… The archive reads them as
//! the base of what it works out and never writes here.
//!
//! An answer has a key (what was asked), what it is about, its value and when he gave it. [`value`] puts all
//! answers of one key together in the shape the archive's parts read them in.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{now, require_write, Result};

/// How the answers of one key are told apart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// Each is a set of ids (their order means nothing).
    Sets,
    /// `[a, b, yes]`: one answer for each two.
    Pairs,
    /// Each is anything.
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
    /// The last decision the archive does not learn from any more: written in the journal as its time.
    After,
}

/// Labels he called different.
pub const DISTINCT: &str = "labels_distinct";
/// Sets of files that are not one event.
pub const NOT_EVENTS: &str = "dismissed_events";
/// Sets of files that are not copies of each other.
pub const NOT_COPIES: &str = "dups_different";
/// Sets of copies he keeps on purpose.
pub const KEEP_ALL: &str = "dups_keep_all";
/// Two files belong together, or do not.
pub const PAIRS: &str = "pair_answers";
/// Faces that are not a person, faces of two people.
pub const FACES: &str = "face_decisions";
/// Folders that are no projects.
pub const NOT_PROJECTS: &str = "not_projects";
/// Files a label stays on.
pub const LABEL_KEPT: &str = "label_checks_kept";
/// Labels not to be split, with the size they had.
pub const LABEL_WHOLE: &str = "label_checks_split_no";
/// How many times he said yes and no to each kind of question about labels.
pub const LABEL_COUNTS: &str = "label_checks_answers";
/// The last decision the archive does not learn from.
pub const LEARN_AFTER: &str = "label_learning_after";
/// A name he gave to a found series, by the key of the series.
pub const NAMED_SERIES: &str = "named_series";
/// A finding he put away, by its key.
pub const NOT_FINDING: &str = "dismissed_finding";
/// What the archive learns copies from: two files, whether they are copies, and what set them apart.
pub const COPY_EXAMPLES: &str = "dups_example";

/// Every key whose answers are put together, and their shape.
pub const KEYS: [(&str, Shape); 11] = [
    (DISTINCT, Shape::Sets),
    (NOT_EVENTS, Shape::Sets),
    (NOT_COPIES, Shape::Sets),
    (KEEP_ALL, Shape::Sets),
    (PAIRS, Shape::Pairs),
    (FACES, Shape::Parts),
    (NOT_PROJECTS, Shape::List),
    (LABEL_KEPT, Shape::PerLabel),
    (LABEL_WHOLE, Shape::Map),
    (LABEL_COUNTS, Shape::Counts),
    (LEARN_AFTER, Shape::After),
];

pub fn shape(key: &str) -> Option<Shape> {
    KEYS.iter().find(|k| k.0 == key).map(|k| k.1)
}

/// The start of the SHA-256 of some words.
pub fn hash(words: &[&str]) -> String {
    let mut h = Sha256::new();
    for w in words {
        h.update(w.as_bytes());
        h.update([0]);
    }
    h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

fn word(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

/// What one element of a list is called, and the element with its ids in a fixed order.
pub fn element(shape: Shape, e: &Value) -> (String, Value) {
    match (shape, e.as_array()) {
        (Shape::Pairs, Some(p)) if p.len() == 3 => {
            let mut two = [word(&p[0]), word(&p[1])];
            two.sort();
            (hash(&[&two[0], &two[1]]), json!([two[0], two[1], p[2]]))
        }
        (Shape::Sets, Some(s)) => {
            let set: BTreeSet<String> = s.iter().map(word).collect();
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

/// All answers of one key put together: (what each is about, its value), in the order given.
pub fn apart(shape: Shape, all: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    match shape {
        Shape::One | Shape::After => {
            if !all.is_null() {
                out.push((String::new(), all.clone()));
            }
        }
        Shape::Sets | Shape::Pairs | Shape::List => {
            out.extend(all.as_array().into_iter().flatten().map(|e| element(shape, e)));
        }
        Shape::Parts => {
            for (part, list) in all.as_object().into_iter().flatten() {
                for e in list.as_array().into_iter().flatten() {
                    let (id, e) = element(Shape::List, e);
                    out.push((format!("{part}/{id}"), e));
                }
            }
        }
        Shape::PerLabel => {
            for (label, files) in all.as_object().into_iter().flatten() {
                for f in files.as_array().into_iter().flatten().filter_map(Value::as_str) {
                    out.push((format!("{label}|{f}"), json!(true)));
                }
            }
        }
        Shape::Map | Shape::Counts => {
            out.extend(all.as_object().into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())));
        }
    }
    out
}

/// The other way: the answers of one key together; `Null` when there are none.
pub fn together(shape: Shape, all: &[(String, Value)]) -> Value {
    if all.is_empty() {
        return Value::Null;
    }
    match shape {
        Shape::One | Shape::After => all[0].1.clone(),
        Shape::Sets | Shape::Pairs | Shape::List => Value::Array(all.iter().map(|(_, v)| v.clone()).collect()),
        Shape::Parts => {
            let mut m: BTreeMap<&str, Vec<&Value>> = BTreeMap::new();
            for (id, v) in all {
                m.entry(id.split('/').next().unwrap_or("")).or_default().push(v);
            }
            json!(m)
        }
        Shape::PerLabel => {
            let mut m: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for (id, _) in all {
                let (l, f) = id.split_once('|').unwrap_or((id, ""));
                m.entry(l).or_default().insert(f);
            }
            json!(m)
        }
        Shape::Map | Shape::Counts => {
            Value::Object(all.iter().map(|(k, v)| (k.clone(), v.clone())).collect::<Map<_, _>>())
        }
    }
}

/// The answers of a key, oldest first: (what about, value).
pub fn all(con: &Connection, key: &str) -> Result<Vec<(String, Value)>> {
    Ok(con
        .prepare_cached("SELECT about,value FROM user_answers WHERE what=? ORDER BY rowid")?
        .query_map([key], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .map(|(a, v)| (a, serde_json::from_str(&v).unwrap_or(Value::String(v))))
        .collect())
}

/// The answers of one of [`KEYS`] put together; `Null` when there are none.
pub fn value(con: &Connection, key: &str) -> Result<Value> {
    Ok(together(shape(key).unwrap_or(Shape::List), &all(con, key)?))
}

/// One answer.
pub fn get(con: &Connection, key: &str, about: &str) -> Result<Option<Value>> {
    let v: Option<String> = con
        .prepare_cached("SELECT value FROM user_answers WHERE what=? AND about=?")?
        .query_row([key, about], |r| r.get(0))
        .optional()?;
    Ok(v.map(|v| serde_json::from_str(&v).unwrap_or(Value::String(v))))
}

/// He answers. An answer to the same question takes the place of the one before, as the newest.
pub fn say(con: &Connection, key: &str, about: &str, value: &Value) -> Result<()> {
    require_write(con)?;
    if get(con, key, about)?.as_ref() == Some(value) {
        return Ok(());
    }
    con.prepare_cached("DELETE FROM user_answers WHERE what=? AND about=?")?.execute([key, about])?;
    con.prepare_cached("INSERT INTO user_answers(what,about,value,at) VALUES(?,?,?,?)")?
        .execute(params![key, about, value.to_string(), now()])?;
    Ok(())
}

/// He answers about one element of a list: a set of labels or files, a pair, anything.
pub fn add(con: &Connection, key: &str, e: &Value) -> Result<()> {
    let (about, e) = element(shape(key).unwrap_or(Shape::List), e);
    say(con, key, &about, &e)
}

/// He takes an answer back.
pub fn take_back(con: &Connection, key: &str, about: &str) -> Result<()> {
    require_write(con)?;
    con.prepare_cached("DELETE FROM user_answers WHERE what=? AND about=?")?.execute([key, about])?;
    Ok(())
}

/// Make the answers of a key exactly these, in the shape of [`value`]; those that stay keep their time.
pub fn set(con: &Connection, key: &str, all: &Value) -> Result<()> {
    put(con, key, &apart(shape(key).unwrap_or(Shape::List), all))
}

/// Make the answers of a key exactly these.
pub fn put(con: &Connection, key: &str, all: &[(String, Value)]) -> Result<()> {
    require_write(con)?;
    let keep: BTreeSet<&str> = all.iter().map(|a| a.0.as_str()).collect();
    for (about, _) in self::all(con, key)? {
        if !keep.contains(about.as_str()) {
            take_back(con, key, &about)?;
        }
    }
    for (about, v) in all {
        say(con, key, about, v)?;
    }
    Ok(())
}

/// The keys of `meta` that held his answers before schema 11, and where each belongs now; `None` for a row
/// that is the archive's. The second is what it is about, for a key of one answer.
pub fn from_meta(key: &str) -> Option<(&str, Option<&str>)> {
    for one in [NAMED_SERIES, NOT_FINDING] {
        if let Some(about) = key.strip_prefix(one).and_then(|r| r.strip_prefix(':')) {
            return Some((one, Some(about)));
        }
    }
    KEYS.iter().find(|k| k.0 == key).map(|k| (k.0, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_apart_and_together_again() {
        for (key, v) in [
            (DISTINCT, json!([["a", "b"], ["b", "c"]])),
            (PAIRS, json!([["a", "b", true], ["a", "c", false]])),
            (FACES, json!({"apart": [[{"file": "x"}, {"file": "y"}]], "not": [{"face": {"file": "x"}, "label": "l"}]})),
            (NOT_PROJECTS, json!(["Робота", "Архів"])),
            (LABEL_KEPT, json!({"l": ["f1", "f2"], "m": ["f1"]})),
            (LABEL_WHOLE, json!({"l": 12})),
            (LABEL_COUNTS, json!({"merge": [1, 2]})),
            (LEARN_AFTER, json!(7)),
        ] {
            let s = shape(key).unwrap();
            assert_eq!(together(s, &apart(s, &v)), v, "{key}");
        }
    }

    #[test]
    fn rows_of_meta_know_whose_they_are() {
        assert_eq!(from_meta("named_series:abc"), Some((NAMED_SERIES, Some("abc"))));
        assert_eq!(from_meta("labels_distinct"), Some((DISTINCT, None)));
        assert_eq!(from_meta("fusion_events"), None);
        assert_eq!(from_meta("label_checks"), None);
    }
}
