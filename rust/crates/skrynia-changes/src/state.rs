//! What the journals say, put together: one row for each thing (docs/journal.md, section 5).
//!
//! For each field a thing keeps the last value of every device that wrote it, and how much of each journal
//! the deletions of the thing had seen. Both only grow, so the order in which journals arrive, and how often
//! the same one is read, change nothing.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_store::Result;

use crate::line::{seen_of, Entry, Fields, Seen, What};

/// The journal's tables on the device, beside the archive's schema.
pub const TABLES: &str = "
CREATE TABLE IF NOT EXISTS log_meta(key TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID;
-- how far each part of each journal is read; for this device's own: written
CREATE TABLE IF NOT EXISTS log_lanes(
    w TEXT NOT NULL, lane TEXT NOT NULL, n INTEGER NOT NULL DEFAULT 0, x TEXT NOT NULL DEFAULT '',
    seen TEXT NOT NULL DEFAULT '{}', part INTEGER NOT NULL DEFAULT 0, at INTEGER NOT NULL DEFAULT 0,
    writer TEXT, user TEXT, name TEXT, PRIMARY KEY(w, lane)) WITHOUT ROWID;
-- this device's own lines, whole
CREATE TABLE IF NOT EXISTS log_own(lane TEXT NOT NULL, n INTEGER NOT NULL, line TEXT NOT NULL, PRIMARY KEY(lane, n));
CREATE TABLE IF NOT EXISTS log_state(
    kind TEXT NOT NULL, id TEXT NOT NULL, about TEXT, here INTEGER NOT NULL DEFAULT 0, data TEXT NOT NULL,
    PRIMARY KEY(kind, id)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS log_state_about ON log_state(about) WHERE about IS NOT NULL;
CREATE INDEX IF NOT EXISTS log_state_away ON log_state(kind) WHERE here=0;
-- labels that went into others
CREATE TABLE IF NOT EXISTS log_into(id TEXT PRIMARY KEY, kept TEXT NOT NULL) WITHOUT ROWID;
-- the files of the space as this device has them
CREATE TABLE IF NOT EXISTS log_items(
    id TEXT PRIMARY KEY, path TEXT NOT NULL, file TEXT NOT NULL, how TEXT NOT NULL DEFAULT '',
    bin TEXT, lies TEXT, gone TEXT);
CREATE INDEX IF NOT EXISTS log_items_file ON log_items(file);
CREATE INDEX IF NOT EXISTS log_items_path ON log_items(path);
-- what the last look saw on the disk
CREATE TABLE IF NOT EXISTS log_disk(path TEXT PRIMARY KEY, size INTEGER NOT NULL, at INTEGER NOT NULL, file TEXT NOT NULL)
    WITHOUT ROWID;
-- rows of append-only tables and what they are called in the journal
CREATE TABLE IF NOT EXISTS log_rows(kind TEXT NOT NULL, here INTEGER NOT NULL, id TEXT NOT NULL, PRIMARY KEY(kind, here))
    WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS log_rows_id ON log_rows(kind, id);
";

/// One value of a field with the entry that wrote it.
#[derive(Debug, Clone, PartialEq)]
pub struct Stamp {
    /// The writer's short id.
    pub w: String,
    pub n: i64,
    pub c: i64,
    pub value: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Thing {
    /// Each field: the last value of every device that wrote it, by the device's id.
    pub v: BTreeMap<String, Vec<Stamp>>,
    /// What the deletions of the thing had seen.
    pub x: Seen,
    /// Whether this device's database has it.
    pub here: bool,
}

fn covered(s: &Stamp, x: &Seen, also: &Seen) -> bool {
    let of = |m: &Seen| m.get(&s.w).copied().unwrap_or(0);
    s.n <= of(x).max(of(also))
}

impl Thing {
    fn from_text(data: &str, here: bool) -> Result<Thing> {
        let v: Value = serde_json::from_str(data)?;
        let mut t = Thing { x: seen_of(&v["x"]), here, ..Thing::default() };
        for (field, list) in v["v"].as_object().into_iter().flatten() {
            let stamps = list
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| {
                    Some(Stamp {
                        w: s[0].as_str()?.to_owned(),
                        n: s[1].as_i64()?,
                        c: s[2].as_i64()?,
                        value: s[3].clone(),
                    })
                })
                .collect();
            t.v.insert(field.clone(), stamps);
        }
        Ok(t)
    }

    pub(crate) fn text(&self) -> String {
        let v: Map<String, Value> = self
            .v
            .iter()
            .map(|(k, l)| (k.clone(), Value::Array(l.iter().map(|s| json!([s.w, s.n, s.c, s.value])).collect())))
            .collect();
        let mut out = Map::new();
        out.insert("v".into(), Value::Object(v));
        if !self.x.is_empty() {
            out.insert("x".into(), json!(self.x));
        }
        skrynia_store::dumps(&Value::Object(out))
    }

    pub fn set(&mut self, w: &str, n: i64, c: i64, field: &str, value: Value) {
        let list = self.v.entry(field.to_owned()).or_default();
        let new = Stamp { w: w.to_owned(), n, c, value };
        match list.binary_search_by(|s| s.w.as_str().cmp(w)) {
            Ok(i) if list[i].n < n => list[i] = new,
            Ok(_) => {}
            Err(i) => list.insert(i, new),
        }
    }

    pub fn cover(&mut self, seen: &Seen) {
        for (w, n) in seen {
            let e = self.x.entry(w.clone()).or_insert(0);
            *e = (*e).max(*n);
        }
    }

    /// The value that counts: the newest in the order of the journals.
    pub fn newest(&self, field: &str) -> Option<&Stamp> {
        self.v.get(field)?.iter().max_by(|a, b| (a.c, &a.w).cmp(&(b.c, &b.w)))
    }

    pub fn get(&self, field: &str) -> Option<&Value> {
        self.newest(field).map(|s| &s.value).filter(|v| !v.is_null())
    }

    /// Whether anything said about it was not known to its deletions (nor to `also`).
    pub fn alive(&self, also: &Seen) -> bool {
        self.v.values().flatten().any(|s| !s.value.is_null() && !covered(s, &self.x, also))
    }

    pub fn fields(&self) -> Fields {
        self.v.keys().filter_map(|k| Some((k.clone(), self.get(k)?.clone()))).collect()
    }

    /// The place of its last word in the order of the journals.
    pub fn last(&self) -> (i64, String) {
        self.v.values().flatten().map(|s| (s.c, s.w.clone())).max().unwrap_or_default()
    }
}

/// What the picture keeps of a value: of a row of an append-only table only a mark of what it says (the
/// row itself is in its table, and in the journal).
fn kept(kind: &str, field: &str, v: &Value) -> Value {
    if field == "row" && matches!(kind, "decision" | "act") {
        json!(crate::line::hash(&[&skrynia_store::dumps(v)]))
    } else {
        v.clone()
    }
}

/// `label|file` → (label, file).
pub fn halves(id: &str) -> (&str, &str) {
    id.split_once('|').unwrap_or((id, ""))
}

/// The file a thing is about: it waits for that file, and comes with it.
fn about(kind: &str, id: &str, t: &Thing) -> Option<String> {
    match kind {
        "mark" | "adopted" => Some(halves(id).1.to_owned()),
        "fact" => Some(id.to_owned()),
        "origin" => Some(halves(id).0.to_owned()),
        "item" => t.get("file").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

/// The picture on one connection. What it remembers of labels holds for one transaction, or one pass over
/// a reader's snapshot.
pub struct State<'c> {
    pub con: &'c Connection,
    into: RefCell<Option<HashMap<String, String>>>,
    covers: RefCell<HashMap<String, Seen>>,
}

impl<'c> State<'c> {
    pub fn new(con: &'c Connection) -> State<'c> {
        State { con, into: RefCell::new(None), covers: RefCell::new(HashMap::new()) }
    }

    /// Whether this connection's database has the journal's tables.
    pub fn there(con: &Connection) -> Result<bool> {
        Ok(con
            .query_row("SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='log_state'", [], |_| Ok(()))
            .optional()?
            .is_some())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .con
            .prepare_cached("SELECT value FROM log_meta WHERE key=?")?
            .query_row([key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.con
            .prepare_cached("INSERT OR REPLACE INTO log_meta(key,value) VALUES(?,?)")?
            .execute([key, value])?;
        Ok(())
    }

    pub fn thing(&self, kind: &str, id: &str) -> Result<Option<Thing>> {
        let row: Option<(String, bool)> = self
            .con
            .prepare_cached("SELECT data,here FROM log_state WHERE kind=? AND id=?")?
            .query_row([kind, id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.map(|(data, here)| Thing::from_text(&data, here)).transpose()
    }

    pub fn save(&self, kind: &str, id: &str, t: &Thing) -> Result<()> {
        self.con
            .prepare_cached("INSERT OR REPLACE INTO log_state(kind,id,about,here,data) VALUES(?,?,?,?,?)")?
            .execute(params![kind, id, about(kind, id, t), t.here, t.text()])?;
        if kind == "label" {
            match t.get("into").and_then(Value::as_str) {
                Some(kept) if kept != id => {
                    self.con
                        .prepare_cached("INSERT OR REPLACE INTO log_into(id,kept) VALUES(?,?)")?
                        .execute([id, kept])?;
                }
                _ => {
                    self.con.prepare_cached("DELETE FROM log_into WHERE id=?")?.execute([id])?;
                }
            }
            *self.into.borrow_mut() = None;
            self.covers.borrow_mut().remove(id);
        }
        Ok(())
    }

    /// Note whether this device's database has the thing now.
    pub fn here(&self, kind: &str, id: &str, here: bool) -> Result<()> {
        self.con
            .prepare_cached("UPDATE log_state SET here=?3 WHERE kind=?1 AND id=?2 AND here<>?3")?
            .execute(params![kind, id, here])?;
        Ok(())
    }

    /// Every thing of a kind whose id begins with `prefix`: (id, thing).
    pub fn under(&self, kind: &str, prefix: &str) -> Result<Vec<(String, Thing)>> {
        // the first text after every one that begins with the prefix
        let mut end = prefix.to_owned();
        let last = end.pop().map_or('\u{1}', |c| char::from_u32(c as u32 + 1).unwrap_or(char::MAX));
        end.push(last);
        let rows: Vec<(String, String, bool)> = self
            .con
            .prepare_cached("SELECT id,data,here FROM log_state WHERE kind=? AND id>=? AND id<? ORDER BY id")?
            .query_map([kind, prefix, &end], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(id, d, here)| Ok((id, Thing::from_text(&d, here)?))).collect()
    }

    /// Every thing of a kind about a file.
    pub fn about(&self, kind: &str, file: &str) -> Result<Vec<(String, Thing)>> {
        let rows: Vec<(String, String, bool)> = self
            .con
            .prepare_cached("SELECT id,data,here FROM log_state WHERE about=? AND kind=? ORDER BY id")?
            .query_map([file, kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows.into_iter().map(|(id, d, here)| Ok((id, Thing::from_text(&d, here)?))).collect()
    }

    // ------------------------------------------------------------ labels that went into others

    /// The label that stands for `id` now: itself, or the one it was merged into. Merges made both ways
    /// apart leave the label with the smaller id, on every device.
    pub fn canon(&self, id: &str) -> Result<String> {
        if self.into.borrow().is_none() {
            let map = self
                .con
                .prepare_cached("SELECT id,kept FROM log_into")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            *self.into.borrow_mut() = Some(map);
        }
        let into = self.into.borrow();
        let into = into.as_ref().expect("just read");
        let mut way: Vec<&str> = vec![id];
        while let Some(next) = into.get(way[way.len() - 1]) {
            if let Some(i) = way.iter().position(|w| w == next) {
                return Ok(way[i..].iter().min().expect("a circle has labels").to_string());
            }
            way.push(next);
        }
        Ok(way[way.len() - 1].to_owned())
    }

    fn label_cover(&self, id: &str) -> Result<Seen> {
        if let Some(x) = self.covers.borrow().get(id) {
            return Ok(x.clone());
        }
        let x = self.thing("label", id)?.map(|t| t.x).unwrap_or_default();
        self.covers.borrow_mut().insert(id.to_owned(), x.clone());
        Ok(x)
    }

    /// Whether a label is still a label: something said about it, or a file it was put on, was not known
    /// to its deletion.
    pub fn label_alive(&self, id: &str) -> Result<bool> {
        let Some(t) = self.thing("label", id)? else { return Ok(false) };
        if t.alive(&Seen::new()) {
            return Ok(true);
        }
        if t.v.is_empty() {
            return Ok(false);
        }
        for own in self.group(id)? {
            let also = self.both_covers(&own, id)?;
            if self.under("mark", &format!("{own}|"))?.iter().any(|(_, m)| m.alive(&also)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// A label and every one that went into it.
    pub fn group(&self, id: &str) -> Result<Vec<String>> {
        self.canon(id)?;
        let gone: Vec<String> = self.into.borrow().as_ref().expect("just read").keys().cloned().collect();
        let mut out = vec![id.to_owned()];
        for g in gone {
            if g != id && self.canon(&g)? == id {
                out.push(g);
            }
        }
        out.sort();
        Ok(out)
    }

    /// What is said of a label as it stands: its own fields, and the words (aliases) of every label that went
    /// into it; of two sayings about one word the newer counts.
    pub fn label_fields(&self, id: &str, t: &Thing) -> Result<Fields> {
        let mut f = t.fields();
        let group = self.group(id)?;
        if group.len() < 2 {
            return Ok(f);
        }
        let mut newest: BTreeMap<String, Stamp> = BTreeMap::new();
        for g in &group {
            let Some(t) = self.thing("label", g)? else { continue };
            for k in t.v.keys().filter(|k| k.starts_with("a.")) {
                let Some(s) = t.newest(k) else { continue };
                if newest.get(k).is_none_or(|n| (n.c, &n.w) < (s.c, &s.w)) {
                    newest.insert(k.clone(), s.clone());
                }
            }
        }
        for (k, s) in newest {
            if s.value.is_null() {
                f.shift_remove(&k);
            } else {
                f.insert(k, s.value);
            }
        }
        Ok(f)
    }

    fn both_covers(&self, own: &str, label: &str) -> Result<Seen> {
        let mut x = self.label_cover(own)?;
        if own != label {
            for (w, n) in self.label_cover(label)? {
                let e = x.entry(w).or_insert(0);
                *e = (*e).max(n);
            }
        }
        Ok(x)
    }

    /// What is said about a label (as it stands now) on a file: the fields, and every thing that says it
    /// (also the marks of labels that went into this one).
    pub fn mark(&self, label: &str, file: &str) -> Result<Option<(Fields, Vec<String>)>> {
        let mut said: Option<((i64, String), Fields)> = None;
        let mut ids = Vec::new();
        for (id, t) in self.about("mark", file)? {
            let own = halves(&id).0;
            if self.canon(own)? != label || !t.alive(&self.both_covers(own, label)?) {
                continue;
            }
            let last = t.last();
            if said.as_ref().is_none_or(|(l, _)| last > *l) {
                said = Some((last, t.fields()));
            }
            ids.push(id);
        }
        Ok(said.map(|(_, f)| (f, ids)))
    }

    // ------------------------------------------------------------ taking an entry in

    /// Put an entry of the writer `w` into the picture; `seen` is all that its journal had said it had seen.
    /// Labels that had another one in them and have it no more come back: what they got from it goes.
    pub fn take(&self, w: &str, e: &Entry, seen: &Seen) -> Result<Vec<String>> {
        let mut left = Vec::new();
        for id in &e.ids {
            let mut t = self.thing(&e.on, id)?.unwrap_or_default();
            let into = |t: &Thing| t.get("into").and_then(Value::as_str).map(str::to_owned);
            let was = if e.on == "label" { into(&t) } else { None };
            match &e.what {
                What::Set(fields) => {
                    for (k, v) in fields {
                        t.set(w, e.n, e.c, k, kept(&e.on, k, v));
                    }
                }
                What::Del => {
                    t.cover(seen);
                    t.cover(&[(w.to_owned(), e.n)].into());
                }
            }
            left.extend(was.filter(|w| into(&t).as_ref() != Some(w)));
            self.save(&e.on, id, &t)?;
        }
        Ok(left)
    }

    /// How far the journals of the others are read, for one part of the journal.
    pub fn read_so_far(&self, me: &str, lane: &str) -> Result<Seen> {
        Ok(self
            .con
            .prepare_cached("SELECT w,n FROM log_lanes WHERE lane=? AND w<>? AND n>0")?
            .query_map([lane, me], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// All ids of a kind.
    pub fn ids(&self, kind: &str) -> Result<BTreeSet<String>> {
        Ok(self
            .con
            .prepare_cached("SELECT id FROM log_state WHERE kind=?")?
            .query_map([kind], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(n: i64, c: i64, on: &str, id: &str, v: Value) -> Entry {
        Entry {
            n,
            c,
            t: String::new(),
            by: None,
            auto: false,
            seen: Seen::new(),
            on: on.into(),
            ids: vec![id.into()],
            what: What::Set(v.as_object().unwrap().clone()),
        }
    }

    fn del(n: i64, c: i64, on: &str, id: &str) -> Entry {
        Entry { what: What::Del, ..set(n, c, on, id, json!({})) }
    }

    fn db() -> Connection {
        let con = Connection::open_in_memory().unwrap();
        con.execute_batch(TABLES).unwrap();
        con
    }

    /// Every order of reading the same entries gives the same rows.
    fn any_order(entries: &[(&str, Entry, Seen)], check: impl Fn(&State)) {
        let mut orders = vec![vec![]];
        for i in 0..entries.len() {
            orders = orders
                .into_iter()
                .flat_map(|o: Vec<usize>| {
                    (0..=o.len()).map(move |at| {
                        let mut o = o.clone();
                        o.insert(at, i);
                        o
                    })
                })
                .collect();
        }
        let mut first: Option<Vec<(String, String)>> = None;
        for o in orders {
            let con = db();
            let s = State::new(&con);
            for i in o {
                let (w, e, seen) = &entries[i];
                s.take(w, e, seen).unwrap();
                s.take(w, e, seen).unwrap();
            }
            check(&s);
            let rows: Vec<(String, String)> = con
                .prepare("SELECT kind||id, data FROM log_state ORDER BY 1")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(first.get_or_insert(rows.clone()), &rows);
        }
    }

    #[test]
    fn different_fields_stay_and_the_newer_value_of_one_field_wins() {
        any_order(
            &[
                ("a", set(1, 1, "label", "l", json!({"name": "Море", "p.nsfw": 1})), Seen::new()),
                ("b", set(1, 2, "label", "l", json!({"name": "Озеро"})), Seen::new()),
                ("a", set(2, 2, "label", "l", json!({"p.nsfw": null, "p.kind": "місце"})), Seen::new()),
            ],
            |s| {
                let f = s.thing("label", "l").unwrap().unwrap().fields();
                assert_eq!(Value::Object(f), json!({"name": "Озеро", "p.kind": "місце"}));
            },
        );
    }

    #[test]
    fn a_deletion_covers_only_what_it_had_seen() {
        // b deletes the label having seen a's first entry; meanwhile a put it on one more file
        any_order(
            &[
                ("a", set(1, 1, "label", "l", json!({"name": "Море"})), Seen::new()),
                ("a", set(2, 2, "mark", "l|f", json!({"yes": true})), Seen::new()),
                ("b", del(1, 3, "label", "l"), [("a".to_owned(), 2)].into()),
                ("a", set(3, 3, "mark", "l|g", json!({"yes": true})), Seen::new()),
            ],
            |s| {
                assert!(s.label_alive("l").unwrap(), "the new use brings the label back");
                assert!(s.mark("l", "f").unwrap().is_none());
                assert!(s.mark("l", "g").unwrap().is_some());
            },
        );
        any_order(
            &[
                ("a", set(1, 1, "label", "l", json!({"name": "Море"})), Seen::new()),
                ("b", del(1, 2, "label", "l"), [("a".to_owned(), 1)].into()),
            ],
            |s| assert!(!s.label_alive("l").unwrap()),
        );
    }

    #[test]
    fn a_merged_label_takes_later_marks_along() {
        any_order(
            &[
                ("a", set(1, 1, "label", "x", json!({"name": "Море"})), Seen::new()),
                ("a", set(2, 2, "label", "y", json!({"name": "Морe"})), Seen::new()),
                ("a", set(3, 3, "label", "y", json!({"into": "x"})), Seen::new()),
                ("b", set(1, 3, "mark", "y|f", json!({"yes": true})), Seen::new()),
            ],
            |s| {
                assert_eq!(s.canon("y").unwrap(), "x");
                assert_eq!(s.mark("x", "f").unwrap().unwrap().1, ["y|f"]);
            },
        );
        // merged both ways on two devices
        any_order(
            &[
                ("a", set(1, 5, "label", "y", json!({"into": "x"})), Seen::new()),
                ("b", set(1, 5, "label", "x", json!({"into": "y"})), Seen::new()),
            ],
            |s| {
                assert_eq!(s.canon("y").unwrap(), "x");
                assert_eq!(s.canon("x").unwrap(), "x");
            },
        );
    }
}
