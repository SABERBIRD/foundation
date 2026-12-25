//! Merging labels the user sees under one name, only when the user presses «Об'єднати».
//!
//! Labels have no types (decisions of 2026-12-09, and the user on 2026-12-12: «Всі мітки повинні
//! автоматично втратити тип і стати просто мітками»), so the old typed rows of an archive can leave two
//! labels with one name, such as «Я» under «Люди» and «Я» under «Події». Скриня proposes merging them and
//! never merges by itself.
//!
//! The merge follows the Python `labelops.merge`: the files the user and the archive applied move to the
//! label that stays without upgrading who said them, the label's learning and aliases go along, the other
//! label (and its automatic sub-events) is removed, an event's set is not proposed separately again, the
//! journal records it and the label that stays is checked again in the background. One difference: the
//! label that stays is the one with the most files (then the user's own, then the older), not the event,
//! because types no longer decide anything.

use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_labels::UNCERTAIN;
use skrynia_store::journal::{log, resolve_legacy};
use skrynia_store::labels::{assign, Assign};
use skrynia_store::queue::enqueue;
use skrynia_store::{dumps, Error, Result};

const USER_TYPES: [&str; 3] = ["tag", "entity", "collection"];

/// A pair of label ids in a fixed order.
pub fn pair(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

fn meta_list(con: &Connection, key: &str) -> Vec<Value> {
    con.query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|v| serde_json::from_str::<Value>(&v).ok())
    .and_then(|v| v.as_array().cloned())
    .unwrap_or_default()
}

/// The pairs of labels the user called different (`labels_distinct`, and its copy by UUID).
pub fn distinct(con: &Connection) -> HashSet<(String, String)> {
    let mut out = HashSet::new();
    for key in ["labels_distinct", "labels_distinct_uuid"] {
        for p in meta_list(con, key) {
            if let Some([a, b]) = p.as_array().map(Vec::as_slice) {
                let s = |v: &Value| {
                    v.as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string())
                };
                out.insert(pair(&s(a), &s(b)));
            }
        }
    }
    out
}

/// Remember that these labels are different (`labelops.mark_distinct`, every pair of them).
pub fn mark_distinct(con: &Connection, ids: &[String]) -> Result<()> {
    let mut pairs = meta_list(con, "labels_distinct");
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            let (x, y) = pair(a, b);
            pairs.push(json!([x, y]));
            let mut data = Map::new();
            data.insert("з".into(), json!(b));
            log(
                con,
                "distinct",
                "label",
                &json!(a),
                Some(&data),
                None,
                Some(1),
            )?;
        }
    }
    let keep = pairs.len().saturating_sub(2000);
    let pairs: Vec<Value> = pairs.split_off(keep);
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('labels_distinct',?)",
        [dumps(&Value::from(pairs.clone()))],
    )?;
    let mut by_uuid = Vec::new();
    for p in &pairs {
        by_uuid.push(Value::from(resolve_legacy(
            con,
            p.as_array().map(Vec::as_slice).unwrap_or(&[]),
        )?));
    }
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('labels_distinct_uuid',?)",
        [dumps(&Value::from(by_uuid))],
    )?;
    Ok(())
}

struct Row {
    id: String,
    kind: Option<String>,
    name: String,
    parent: Option<String>,
    extra: Map<String, Value>,
    created: String,
}

fn row(con: &Connection, id: &str) -> Result<Row> {
    con.query_row(
        "SELECT id,type,name,CAST(parent_id AS TEXT),extra,created_at FROM label_details WHERE id=?",
        [id],
        |r| {
            Ok(Row {
                id: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                parent: r.get(3)?,
                extra: r
                    .get::<_, Option<String>>(4)?
                    .and_then(|e| serde_json::from_str::<Value>(&e).ok())
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default(),
                created: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
            })
        },
    )
    .optional()?
    .ok_or_else(|| Error::MissingLabel(id.to_string()))
}

impl Row {
    fn mine(&self) -> bool {
        self.kind
            .as_deref()
            .is_some_and(|k| USER_TYPES.contains(&k))
            || self
                .extra
                .get("renamed")
                .and_then(Value::as_bool)
                .unwrap_or(false)
    }
    fn top_event(&self) -> bool {
        self.kind.as_deref() == Some("event") && matches!(self.parent.as_deref(), None | Some("0"))
    }
}

fn files(con: &Connection, id: &str) -> Result<Vec<String>> {
    let mut st =
        con.prepare("SELECT DISTINCT file_id FROM applied_statements WHERE label_id=? AND sign=1")?;
    let v = st
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(v)
}

/// Move memberships from one label to another without upgrading their attribution (`labelops._move`).
fn move_files(con: &Connection, from: &str, to: &str) -> Result<Vec<String>> {
    let mut fids = files(con, from)?;
    fids.sort();
    let mut prior = std::collections::HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT file_id,sign,confidence,statement_source,attribution FROM applied_statements
             WHERE label_id=? AND source='user' AND model=''",
        )?;
        for r in st.query_map([from], |r| {
            Ok((
                r.get::<_, String>(0)?,
                (
                    r.get::<_, i32>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ),
            ))
        })? {
            let (f, p) = r?;
            prior.insert(f, p);
        }
    }
    let verified: HashSet<String> = {
        let mut st =
            con.prepare("SELECT file_id FROM trusted_label_statements WHERE label_id=?")?;
        let v = st
            .query_map([to], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        v
    };
    let weight = skrynia_graphs::suggest::statement_weight(con, to)?;
    let mut all: Vec<String> = fids.iter().cloned().chain(prior.keys().cloned()).collect();
    all.sort();
    all.dedup();
    for fid in all {
        if verified.contains(&fid) {
            continue;
        }
        let p = prior.get(&fid);
        let source = p.and_then(|p| p.2.clone()).unwrap_or_else(|| "set".into());
        let attribution = p
            .and_then(|p| p.3.clone())
            .unwrap_or_else(|| "archive".into());
        let opt = Assign {
            sign: p.map_or(1, |p| p.0),
            confidence: p.map_or(weight, |p| p.1),
            statement_source: Some(&source),
            attribution: Some(&attribution),
            ..Default::default()
        };
        assign(con, &fid, to, "user", &opt)?;
    }
    skrynia_store::labels::carry_faces(con, from, to)?;
    Ok(fids)
}

/// An event's set of files is not proposed as its own event again (`labelops._dismiss`).
fn dismiss(con: &Connection, fids: &[String]) -> Result<()> {
    let mut sets = meta_list(con, "dismissed_events");
    let mut f = fids.to_vec();
    f.sort();
    sets.push(Value::from(f));
    let keep = sets.len().saturating_sub(500);
    let sets = Value::from(sets.split_off(keep));
    for key in ["dismissed_events", "dismissed_events_uuid"] {
        con.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)",
            params![key, dumps(&sets)],
        )?;
    }
    Ok(())
}

/// Remove a label, its automatic sub-events and the doubts about it (`labelops._drop`).
fn drop_label(con: &Connection, id: &str) -> Result<()> {
    let unsure: Option<String> = con
        .query_row(
            "SELECT id FROM labels WHERE role='service' AND name=?",
            [UNCERTAIN],
            |r| r.get(0),
        )
        .optional()?;
    let mut ids = vec![id.to_string()];
    {
        let mut st =
            con.prepare("SELECT id FROM label_details WHERE parent_id=? AND type='event'")?;
        for r in st.query_map([id], |r| r.get::<_, String>(0))? {
            ids.push(r?);
        }
    }
    for i in ids {
        con.execute("DELETE FROM label_statements WHERE label_id=?", [&i])?;
        if let Some(u) = &unsure {
            con.execute(
                "DELETE FROM label_statements WHERE label_id=? AND json_extract(value,'$.мітка')=?",
                params![u, i],
            )?;
        }
        con.execute("DELETE FROM label_details WHERE id=?", [&i])?;
    }
    Ok(())
}

fn free_name(con: &Connection, kind: Option<&str>, name: &str, id: &str) -> Result<String> {
    let (mut out, mut k) = (name.to_string(), 2);
    while con
        .query_row(
            "SELECT 1 FROM label_details WHERE type IS ? AND coalesce(parent_id,0)=0 AND name=? AND id<>?",
            params![kind, out, id],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        out = format!("{name} ({k})");
        k += 1;
    }
    Ok(out)
}

/// Merge the labels into one and return the id of the label that stayed. The label with the most files
/// stays (then the user's own, then the older). Its name is the one he wrote or picked (`wanted`; the
/// user, 2026-12-14: a merge proposal asks for the name), else the name as he sees it.
pub fn merge(con: &Connection, ids: &[String], wanted: Option<&str>) -> Result<String> {
    let mut rows = Vec::new();
    for id in ids {
        if rows.iter().any(|r: &(Row, usize)| r.0.id == *id) {
            continue;
        }
        let r = row(con, id)?;
        let n = files(con, id)?.len();
        rows.push((r, n));
    }
    rows.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.mine().cmp(&a.0.mine()))
            .then_with(|| a.0.created.cmp(&b.0.created))
    });
    let mut it = rows.into_iter();
    let (keep, _) = it
        .next()
        .ok_or_else(|| Error::MissingLabel(String::new()))?;
    let mut names = vec![keep.name.clone()];
    let mut name = keep
        .name
        .split(" · ")
        .next()
        .unwrap_or(&keep.name)
        .to_string();
    let mut learn = keep
        .extra
        .get("learn")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut moved = 0;
    for (gone, _) in it {
        names.push(gone.name.clone());
        if !keep.mine() && gone.mine() {
            name = gone
                .name
                .split(" · ")
                .next()
                .unwrap_or(&gone.name)
                .to_string();
        }
        let fids = move_files(con, &gone.id, &keep.id)?;
        moved += fids.len();
        if gone.top_event() {
            let left = files(con, &gone.id)?;
            dismiss(con, if left.is_empty() { &fids } else { &left })?;
        }
        if let Some(g) = gone.extra.get("learn").and_then(Value::as_object) {
            for (k, v) in g {
                let sum =
                    learn.get(k).and_then(Value::as_f64).unwrap_or(0.0) + v.as_f64().unwrap_or(0.0);
                learn.insert(k.clone(), json!(sum));
            }
        }
        con.execute(
            "INSERT OR IGNORE INTO label_aliases SELECT ?,user_id,alias,folded,name_key
             FROM label_aliases WHERE label_id=?",
            params![keep.id, gone.id],
        )?;
        drop_label(con, &gone.id)?;
        skrynia_store::hints::merged(con, &gone.id, &keep.id)?;
    }
    let mut extra = row(con, &keep.id)?.extra;
    if !learn.is_empty() {
        extra.insert("learn".into(), Value::Object(learn));
    }
    extra.insert("renamed".into(), json!(true));
    extra.remove("aliases");
    if let Some(w) = wanted.map(str::trim).filter(|w| !w.is_empty()) {
        name = w.to_owned();
    }
    let name = free_name(con, keep.kind.as_deref(), &name, &keep.id)?;
    con.execute(
        "UPDATE label_details SET name=?, extra=? WHERE id=?",
        params![name, dumps(&Value::Object(extra)), keep.id],
    )?;
    let mut data = Map::new();
    data.insert("from".into(), json!(names));
    data.insert("name".into(), json!(name));
    data.insert("files".into(), json!(moved));
    log(
        con,
        "merge",
        "label",
        &json!(keep.id),
        Some(&data),
        None,
        None,
    )?;
    enqueue(con, "recheck", "", Some(&keep.id), 90)?;
    Ok(keep.id)
}

/// A merged label's note is moved into `об'єднані` beside it: kept, never deleted, and no longer read
/// as a note of a label that is gone.
pub fn set_note_aside(path: &Path) {
    let Some(dir) = path.parent() else { return };
    let aside = dir.join("об'єднані");
    if std::fs::create_dir_all(&aside).is_err() {
        return;
    }
    let Some(name) = path.file_name() else { return };
    let mut target = aside.join(name);
    let mut k = 2;
    while target.exists() {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        target = aside.join(format!("{stem} ({k}).md"));
        k += 1;
    }
    let _ = std::fs::rename(path, target);
}
