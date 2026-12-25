//! Operations on whole labels, each the user's explicit choice (Python `labelops`, `web.merge`,
//! `web.delete_label`): merging two labels, «це різні», «частина іншої», the kind of a label, and
//! the pairs the archive asks about. Nothing here runs on its own.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_store::labels::{assign, label_id, Assign, Scope};
use skrynia_store::{answers, said};

use crate::decisions::Capture;
use crate::{
    label_extra, log, object, recheck_later, refuse, regroup_later, reindex, set_label_extra, uncertain,
    visible_label, weight, Result,
};

pub const USER_TYPES: [&str; 3] = ["tag", "entity", "collection"];
/// A part has at most this share of the whole's files.
pub const PART_MAX: f64 = 0.7;
pub const MIN_FILES: usize = 3;
pub const SAME_FILES: f64 = 0.8;

/// The words of a name, lower case (`labelops.norm`).
pub fn norm(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn head(name: &str) -> &str {
    name.split(" · ").next().unwrap_or(name).trim()
}

/// A common name: «Мій кіт» + «Вася» → «Мій кіт Вася»; «Ювілей» + «Ювілей 50 років» → the longer one.
pub fn combine(a: &str, b: &str) -> String {
    let (a, b) = (head(a), head(b));
    let (na, nb) = (norm(a), norm(b));
    if na == nb || na.contains(&nb) {
        return a.to_owned();
    }
    if nb.contains(&na) {
        return b.to_owned();
    }
    let have: HashSet<&str> = na.split(' ').collect();
    let extra: Vec<&str> = b
        .split_whitespace()
        .filter(|w| {
            let n = norm(w);
            !n.is_empty() && !have.contains(n.as_str())
        })
        .collect();
    format!("{a} {}", extra.join(" "))
        .trim()
        .chars()
        .take(80)
        .collect()
}

/// A label the user made or renamed.
pub fn is_mine(kind: &str, extra: &Map<String, Value>) -> bool {
    USER_TYPES.contains(&kind) || extra.get("renamed").is_some_and(crate::actions::truthy)
}

fn files_of(con: &Connection, lid: &str) -> Result<BTreeSet<String>> {
    Ok(con
        .prepare("SELECT file_id FROM applied_statements WHERE label_id=? AND sign=1")?
        .query_map([lid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// «Це не подія»: this set of files is not proposed as one event again.
pub fn dismiss(con: &Connection, fids: &BTreeSet<String>) -> Result<()> {
    Ok(answers::add(con, answers::NOT_EVENTS, &json!(fids))?)
}

fn undismiss(con: &Connection, fids: &BTreeSet<String>) -> Result<()> {
    for (about, d) in answers::all(con, answers::NOT_EVENTS)? {
        let set: BTreeSet<String> = serde_json::from_value(d).unwrap_or_default();
        if (set.intersection(fids).count() as f64) >= 0.5 * set.len().max(1) as f64 {
            answers::take_back(con, answers::NOT_EVENTS, &about)?;
        }
    }
    Ok(())
}

/// Move memberships to another label without upgrading their attribution.
fn move_files(con: &Connection, src: &str, tgt: &str) -> Result<Vec<String>> {
    let fids = files_of(con, src)?;
    let mut statements: HashMap<String, (i64, f64, Option<String>, String)> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT file_id,sign,confidence,statement_source,attribution FROM applied_statements
             WHERE label_id=? AND source IN ('user','merge') AND model='' ORDER BY source='user'",
        )?;
        let mut rows = st.query([src])?;
        while let Some(r) = rows.next()? {
            statements.insert(r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?));
        }
    }
    let verified: HashSet<String> = con
        .prepare("SELECT file_id FROM trusted_label_statements WHERE label_id=?")?
        .query_map([tgt], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let w = weight(con, tgt)?;
    let all: BTreeSet<String> = fids
        .iter()
        .cloned()
        .chain(statements.keys().cloned())
        .collect();
    for fid in &all {
        if verified.contains(fid) {
            continue;
        }
        let prior = statements.get(fid);
        let source = prior
            .and_then(|p| p.2.clone())
            .unwrap_or_else(|| "set".into());
        assign(
            con,
            fid,
            tgt,
            "user",
            &Assign {
                sign: prior.map_or(1, |p| p.0 as i32),
                confidence: prior.map_or(w, |p| p.1),
                statement_source: Some(&source),
                attribution: Some(prior.map_or("archive", |p| p.3.as_str())),
                ..Default::default()
            },
        )?;
    }
    skrynia_store::labels::carry_faces(con, src, tgt)?;
    Ok(fids.into_iter().collect())
}

/// Delete a label with its sub-events and the doubts about it.
fn drop_label(con: &Connection, lid: &str) -> Result<()> {
    let unsure = uncertain(con)?;
    let mut ids = vec![lid.to_owned()];
    ids.extend(
        con.prepare("SELECT id FROM label_details WHERE parent_id=? AND type='event'")?
            .query_map([lid], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    for i in &ids {
        con.execute("DELETE FROM label_statements WHERE label_id=?", [i])?;
        con.execute(
            "DELETE FROM label_statements WHERE label_id=? AND json_extract(value,'$.мітка')=?",
            params![unsure, i],
        )?;
        con.execute("DELETE FROM label_details WHERE id=?", [i])?;
    }
    Ok(())
}

/// A free name for a top label of this type: «Назва (2)» when taken.
fn free(con: &Connection, kind: &str, name: &str, lid: &str) -> Result<String> {
    let mut candidate = name.to_owned();
    let mut k = 2;
    while con
        .query_row(
            "SELECT 1 FROM label_details WHERE type=? AND parent_id=0 AND name=? AND id<>?",
            params![kind, candidate, lid],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        candidate = format!("{name} ({k})");
        k += 1;
    }
    Ok(candidate)
}

fn set_name(con: &Connection, lid: &str, name: &str, kind: &str) -> Result<()> {
    let mut ex = label_extra(con, lid)?;
    if ex.shift_remove("aliases").is_some() {
        set_label_extra(con, lid, &ex)?;
    }
    said::name_label(con, lid, &free(con, kind, name, lid)?)?;
    Ok(())
}

fn is_top_event(l: &crate::Label) -> bool {
    l.kind == "event" && l.parent == "0"
}

/// Merge two labels into one with a common name (`labelops.merge`). An event stays an event; a folder
/// facet only gives its files. Returns (the label kept, files moved).
/// The rows that hold two labels, as they are before a merge: the labels themselves, which files carry
/// them, their other names, links and use. «Повернути» after a merge puts exactly these rows back
/// (`undo_merge`), so the dropped label comes back with its id, name, aliases, settings and its files.
const LABEL_ROWS: [(&str, &str); 11] = [
    // his own words first: putting them back makes their copies in file_labels and labels
    ("user_labels", "label_id"),
    ("user_carried", "label_id"),
    ("user_faces", "label_id"),
    ("user_label_facts", "label_id"),
    ("label_guesses", "label_id"),
    ("file_labels", "label_id"),
    ("label_aliases", "label_id"),
    ("label_use", "label_id"),
    ("personal_label_names", "label_id"),
    ("previously_adopted_events", "label_id"),
    ("label_links", "from_id"),
];

fn has_table(con: &Connection, table: &str) -> Result<bool> {
    Ok(con
        .query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", [table], |_| Ok(()))
        .optional()?
        .is_some())
}

fn rows_of(con: &Connection, table: &str, cond: &str, ids: &[&str]) -> Result<Vec<Value>> {
    let marks = vec!["?"; ids.len()].join(",");
    let sql = format!("SELECT * FROM {table} WHERE {}", cond.replace("{ids}", &marks));
    let mut st = con.prepare(&sql)?;
    let names: Vec<String> = st.column_names().iter().map(|c| (*c).to_owned()).collect();
    let mut rows = st.query(rusqlite::params_from_iter(ids.iter()))?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut m = Map::new();
        for (i, n) in names.iter().enumerate() {
            use rusqlite::types::ValueRef;
            let v = match r.get_ref(i)? {
                ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                ValueRef::Integer(x) => json!(x),
                ValueRef::Real(x) => json!(x),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
            };
            m.insert(n.clone(), v);
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

fn snapshot(con: &Connection, a: &str, b: &str) -> Result<Value> {
    let ids = [a, b];
    let mut snap = Map::new();
    snap.insert("labels".into(), json!(rows_of(con, "labels", "id IN ({ids})", &ids)?));
    for (table, col) in LABEL_ROWS {
        if !has_table(con, table)? {
            continue;
        }
        let cond = if table == "label_links" {
            "from_id IN ({ids}) OR to_id IN ({ids})".to_owned()
        } else {
            format!("{col} IN ({{ids}})")
        };
        let ids2: Vec<&str> = if table == "label_links" { vec![a, b, a, b] } else { vec![a, b] };
        let rows = {
            let marks = vec!["?"; 2].join(",");
            let sql = cond.replace("{ids}", &marks);
            rows_of(con, table, &sql, &ids2)?
        };
        snap.insert(table.into(), json!(rows));
    }
    Ok(Value::Object(snap))
}

fn put_rows(con: &Connection, table: &str, rows: &[Value], replace: bool) -> Result<()> {
    for row in rows {
        let Some(m) = row.as_object() else { continue };
        let cols: Vec<&String> = m.keys().collect();
        let sql = format!(
            "INSERT {} INTO {table}({}) VALUES({})",
            if replace { "OR REPLACE" } else { "OR IGNORE" },
            cols.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(","),
            vec!["?"; cols.len()].join(",")
        );
        let vals: Vec<rusqlite::types::Value> = m
            .values()
            .map(|v| match v {
                Value::Null => rusqlite::types::Value::Null,
                Value::Bool(b) => rusqlite::types::Value::Integer(*b as i64),
                Value::Number(n) => n
                    .as_i64()
                    .map(rusqlite::types::Value::Integer)
                    .unwrap_or_else(|| rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))),
                Value::String(t) => rusqlite::types::Value::Text(t.clone()),
                other => rusqlite::types::Value::Text(other.to_string()),
            })
            .collect();
        con.execute(&sql, rusqlite::params_from_iter(vals))?;
    }
    Ok(())
}

/// «Повернути» right after a merge: the two labels as they were before it, row for row. Refused when
/// the kept label was changed again after the merge (the user's later work is never undone).
/// `labels` are the ids the window knows: the kept label, or both of a pair.
pub fn undo_merge(con: &Connection, labels: &[String]) -> Result<String> {
    let mut found: Option<(i64, String, String)> = None;
    for l in labels {
        let row: Option<(i64, String, String)> = con
            .query_row(
                "SELECT id,data,entity_id FROM journal WHERE action='merge' AND entity='label' AND entity_id=?
                 AND json_extract(data,'$.до') IS NOT NULL AND json_extract(data,'$.скасовано') IS NULL
                 ORDER BY id DESC LIMIT 1",
                [l],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some(r) = row {
            if found.as_ref().is_none_or(|f| r.0 > f.0) {
                found = Some(r);
            }
        }
    }
    let Some((jid, data, keep)) = found else {
        return refuse("Це злиття вже не повернути.");
    };
    let keep = keep.as_str();
    let later: Option<i64> = con
        .query_row(
            "SELECT j.id FROM journal j, json_each(j.label_refs) r WHERE j.id>? AND r.value=?
             AND j.action NOT IN ('undo') LIMIT 1",
            params![jid, keep],
            |r| r.get(0),
        )
        .optional()?;
    if later.is_some() {
        return refuse("Після злиття мітку вже змінювали, тому повернути його не можна.");
    }
    let mut d = object(Some(data));
    let snap = in_schema_11(d.get("до").cloned().unwrap_or(Value::Null));
    let labels: Vec<Value> = snap["labels"].as_array().cloned().unwrap_or_default();
    let ids: Vec<String> = labels
        .iter()
        .filter_map(|l| l["id"].as_str().map(str::to_owned))
        .collect();
    if ids.len() != 2 {
        return refuse("Це злиття вже не повернути.");
    }
    let marks = "?,?";
    let files: BTreeSet<String> = {
        let mut st = con.prepare(&format!(
            "SELECT DISTINCT file_id FROM file_labels WHERE label_id IN ({marks})"
        ))?;
        let v = st
            .query_map(params![ids[0], ids[1]], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        v
    };
    // first take away every row of both labels, his words about them too, so that nothing holds what the merge
    // made of them. The old rows are put back in order: his statements before the rest of file_labels (their copies
    // come with them), so the schema's guards see each of his statements first
    for (table, _) in LABEL_ROWS.iter().rev() {
        if !has_table(con, table)? {
            continue;
        }
        if *table == "label_links" {
            con.execute(
                "DELETE FROM label_links WHERE from_id IN (?1,?2) OR to_id IN (?1,?2)",
                params![ids[0], ids[1]],
            )?;
        } else {
            con.execute(
                &format!("DELETE FROM {table} WHERE label_id IN ({marks})"),
                params![ids[0], ids[1]],
            )?;
        }
    }
    // then the labels, the one that stayed first (the dropped one comes back under its own id, and may need the
    // name the other took), then what hangs on them
    let mut labels = labels;
    labels.sort_by_key(|l| l["id"] != keep);
    for l in &labels {
        let id = l["id"].as_str().unwrap_or_default();
        let there = con
            .query_row("SELECT 1 FROM labels WHERE id=?", [id], |_| Ok(()))
            .optional()?
            .is_some();
        if there {
            let m = l.as_object().cloned().unwrap_or_default();
            for (k, v) in m.iter().filter(|(k, _)| k.as_str() != "id") {
                let val = match v {
                    Value::Null => rusqlite::types::Value::Null,
                    Value::Number(n) => n
                        .as_i64()
                        .map(rusqlite::types::Value::Integer)
                        .unwrap_or_else(|| rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))),
                    Value::String(t) => rusqlite::types::Value::Text(t.clone()),
                    other => rusqlite::types::Value::Text(other.to_string()),
                };
                con.execute(&format!("UPDATE labels SET {k}=? WHERE id=?"), params![val, id])?;
            }
        } else {
            put_rows(con, "labels", std::slice::from_ref(l), false)?;
        }
    }
    for (table, _) in LABEL_ROWS {
        if !has_table(con, table)? {
            continue;
        }
        let rows: Vec<Value> = snap.get(table).and_then(|v| v.as_array()).cloned().unwrap_or_default();
        put_rows(con, table, &rows, true)?;
    }
    let mut all = files;
    for r in snap["file_labels"].as_array().into_iter().flatten() {
        if let Some(f) = r["file_id"].as_str() {
            all.insert(f.to_owned());
        }
    }
    d.remove("до");
    d.insert("скасовано".into(), json!({"коли": skrynia_store::now()}));
    con.execute(
        "UPDATE journal SET data=? WHERE id=?",
        params![skrynia_store::dumps(&Value::Object(d)), jid],
    )?;
    log(con, "undo", "journal", &jid.to_string(), json!({"дія": "merge"}))?;
    for i in &ids {
        recheck_later(con, Some(i))?;
    }
    for f in &all {
        reindex(con, f)?;
    }
    Ok(keep.to_owned())
}

/// The rows of a merge made before schema 11, as they are kept since: what he said with a label, the faces, the
/// carried memberships and what he called the label have places of their own.
fn in_schema_11(mut snap: Value) -> Value {
    if !snap["user_labels"].is_array() || snap.get("user_carried").is_some() {
        return snap;
    }
    let of = |v: &Value| v.as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()).filter(|v| !v.is_null());
    let (mut carried, mut faces, mut facts, mut rest) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut his = snap["user_labels"].as_array().cloned().unwrap_or_default();
    for mut r in snap["file_labels"].as_array().cloned().unwrap_or_default() {
        if r["provenance"] != "user" || r["model"] != "" {
            rest.push(r);
            continue;
        }
        let all = of(&r["properties"]);
        let user = r["user_id"].as_i64().unwrap_or(1);
        if r["attribution"] != "user" {
            let yes = r["value"].as_f64().is_some_and(|v| v > 0.0);
            let guess = r["attribution"] == "archive" && yes;
            carried.push(json!({
                "file_id": r["file_id"], "label_id": r["label_id"], "user_id": user,
                "who": if guess { "archive" } else { "historical" }, "yes": yes as i64,
                "how": if r["source"] == "confirmed" { "confirmed" } else { "set" }, "confidence": r["confidence"],
                "said": all.as_ref().map(skrynia_store::dumps), "at": r["updated_at"],
            }));
            continue;
        }
        let (with, named) = said::without_faces(all.as_ref());
        for f in named {
            faces.push(json!({"file_id": r["file_id"], "label_id": r["label_id"], "user_id": user,
                              "face": skrynia_store::dumps(&f), "at": r["updated_at"]}));
        }
        for h in his.iter_mut().filter(|h| h["file_id"] == r["file_id"] && h["label_id"] == r["label_id"]) {
            h["said"] = json!(with);
        }
        r["properties"] = json!(with);
        rest.push(r);
    }
    for l in snap["labels"].as_array().into_iter().flatten() {
        let props = of(&l["properties"]).and_then(|p| p.as_object().cloned()).unwrap_or_default();
        for (what, v) in skrynia_store::upgrade::label_said(l["name"].as_str().unwrap_or(""), &props) {
            facts.push(json!({"label_id": l["id"], "what": what, "value": v.to_string(), "at": l["updated_at"]}));
        }
    }
    snap["user_labels"] = json!(his);
    snap["file_labels"] = json!(rest);
    snap["user_carried"] = json!(carried);
    snap["user_faces"] = json!(faces);
    snap["user_label_facts"] = json!(facts);
    snap
}

pub fn merge(
    con: &Connection,
    src_id: &str,
    tgt_id: &str,
    name: Option<&str>,
) -> Result<(String, Vec<String>)> {
    let (Some(src), Some(tgt)) = (visible_label(con, src_id)?, visible_label(con, tgt_id)?) else {
        return refuse("Такої мітки вже немає.");
    };
    if src.id == tgt.id {
        return refuse("Це та сама мітка.");
    }
    if let Some(n) = name {
        // the name of a third label would make two labels of one name: he picks another
        let other: Option<String> = con
            .query_row(
                "SELECT id FROM label_details WHERE coalesce(parent_id,0)=0 AND name=? AND id NOT IN (?,?)
                 AND (level='shared' OR author IS NULL OR author=1) LIMIT 1",
                params![n, src.id, tgt.id],
                |r| r.get(0),
            )
            .optional()?;
        if other.is_some() {
            return refuse(&format!(
                "Мітка «{n}» вже є. Дай іншу назву або вибери одну з міток, що зливаються."
            ));
        }
    }
    // the two labels as they are now, for «Повернути»
    let before = snapshot(con, &src.id, &tgt.id)?;
    if src.kind == "facet" {
        let fids = move_files(con, &src.id, &tgt.id)?;
        log(
            con,
            "merge",
            "label",
            &tgt.id,
            json!({"from": src.name, "files": fids.len(), "до": before}),
        )?;
        recheck_later(con, Some(&tgt.id))?;
        return Ok((tgt.id, fids));
    }
    let (keep, gone) = if is_top_event(&src) && !is_top_event(&tgt) {
        (src, tgt)
    } else {
        (tgt, src)
    };
    let new_name = match name {
        Some(n) => n.to_owned(),
        None if is_mine(&keep.kind, &keep.extra) && is_mine(&gone.kind, &gone.extra) => {
            combine(&keep.name, &gone.name)
        }
        None => {
            let mine = if is_mine(&keep.kind, &keep.extra) {
                &keep
            } else {
                &gone
            };
            head(&mine.name).to_owned()
        }
    };
    let fids = move_files(con, &gone.id, &keep.id)?;
    if is_top_event(&gone) {
        let set = files_of(con, &gone.id)?;
        let set = if set.is_empty() {
            fids.iter().cloned().collect()
        } else {
            set
        };
        dismiss(con, &set)?;
    }
    let mut lex = keep.extra.clone();
    let mut learn = lex
        .get("learn")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (k, v) in gone
        .extra
        .get("learn")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let total = learn.get(k).and_then(Value::as_f64).unwrap_or(0.0) + v.as_f64().unwrap_or(0.0);
        learn.insert(k.clone(), json!(total));
    }
    lex.insert("learn".into(), Value::Object(learn));
    set_label_extra(con, &keep.id, &lex)?;
    con.execute(
        "INSERT OR IGNORE INTO label_aliases SELECT ?,user_id,alias,folded,name_key FROM label_aliases WHERE label_id=?",
        params![keep.id, gone.id],
    )?;
    drop_label(con, &gone.id)?;
    skrynia_store::hints::merged(con, &gone.id, &keep.id)?;
    set_name(con, &keep.id, &new_name, &keep.kind)?;
    log(
        con,
        "merge",
        "label",
        &keep.id,
        json!({"from": [gone.name, keep.name], "name": new_name, "files": fids.len(), "до": before}),
    )?;
    recheck_later(con, Some(&keep.id))?;
    for fid in &fids {
        reindex(con, fid)?;
    }
    Ok((keep.id, fids))
}

/// «Об'єднати з …» on a label page (`web.merge`): the target by name (made as the user's tag when new).
pub fn merge_into(
    con: &Connection,
    session: Option<&str>,
    lid: &str,
    into: &str,
) -> Result<String> {
    let into = into.trim();
    if into.is_empty() || !crate::actions::valid_name(into) {
        return refuse("Введи назву мітки, з якою об'єднати.");
    }
    if visible_label(con, lid)?.is_none() {
        return refuse("Такої мітки вже немає.");
    }
    let row: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1)
             AND (type IN ('tag','entity','collection') OR (type='event' AND parent_id=0))
             ORDER BY type='event' DESC LIMIT 1",
            [into],
            |r| r.get(0),
        )
        .optional()?;
    let tgt = match row {
        Some(t) => t,
        None => match crate::actions::find_label(con, into, "tag")? {
            Some(t) => t,
            // Merge only joins two labels that already exist. A new name
            // here would quietly turn the merge into a rename.
            None => return refuse("Такої мітки немає. Щоб змінити назву, є «Перейменувати»."),
        },
    };
    merge_with(con, session, lid, &tgt)
}

/// Merge `lid` into the label `tgt` the user picked from the list of existing labels. Both must exist:
/// this never makes a label.
pub fn merge_with(con: &Connection, session: Option<&str>, lid: &str, tgt: &str) -> Result<String> {
    if visible_label(con, lid)?.is_none() {
        return refuse("Такої мітки вже немає.");
    }
    let Some(picked) = visible_label(con, tgt)? else {
        return refuse("Такої мітки немає. Щоб змінити назву, є «Перейменувати».");
    };
    let tgt = tgt.to_owned();
    if tgt == lid {
        return refuse("Це та сама мітка.");
    }
    Capture::new(con, session)?.record(
        "merge",
        &[],
        &[lid.to_owned(), tgt.clone()],
        json!({}),
        Some("merge"),
    )?;
    // the label the user picked keeps its name
    Ok(merge(con, lid, &tgt, Some(&picked.name))?.0)
}

/// Delete a label (`web.delete_label`): the user's own from every file; an automatic event becomes
/// «це не подія» and its set of files is not proposed again. Facets and service labels stay.
pub fn delete(con: &Connection, session: Option<&str>, lid: &str) -> Result<String> {
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    if ["facet", "service", "space", "copies", "similar", "letter"].contains(&lab.kind.as_str()) {
        return refuse("Цю мітку прочитано з файлів, її не видаляють.");
    }
    let mut ids = vec![lab.id.clone()];
    ids.extend(
        con.prepare("SELECT id FROM label_details WHERE parent_id=? AND type='event'")?
            .query_map([&lab.id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    let list = skrynia_store::dumps(&json!(ids));
    let fids: Vec<String> = con
        .prepare("SELECT DISTINCT file_id FROM applied_statements WHERE label_id IN (SELECT value FROM json_each(?))")?
        .query_map([&list], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Capture::new(con, session)?.record("remove", &[], &ids, json!({"files": fids}), None)?;
    if is_top_event(&lab) {
        dismiss(con, &fids.iter().cloned().collect())?;
    }
    drop_label(con, &lab.id)?;
    for fid in &fids {
        reindex(con, fid)?;
    }
    log(
        con,
        "delete-label",
        "label",
        &lab.id,
        json!({"name": lab.name, "type": lab.kind, "files": fids}),
    )?;
    recheck_later(con, None)?;
    Ok(lab.kind)
}

/// A label becomes an event with its name (`labelops.to_event`).
pub fn to_event(con: &Connection, lid: &str) -> Result<String> {
    let Some(tag) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    if !USER_TYPES.contains(&tag.kind.as_str()) {
        return refuse("Подією можна зробити лише свою мітку.");
    }
    let fs = files_of(con, lid)?;
    undismiss(con, &fs)?;
    let mut ex = tag.extra;
    ex.insert("made_by".into(), json!("user"));
    said::name_label(con, lid, &free(con, "event", &tag.name, lid)?)?;
    said::say_label(con, lid, "kind", Some(&json!("подія")))?;
    ex.insert("renamed".into(), json!(true));
    ex.insert("kind".into(), json!("подія"));
    con.execute(
        "UPDATE label_details SET type='event',extra=? WHERE id=?",
        params![skrynia_store::dumps(&Value::Object(ex)), lid],
    )?;
    log(
        con,
        "to-event",
        "label",
        lid,
        json!({"from": tag.name, "files": fs.len()}),
    )?;
    regroup_later(con)?;
    Ok(lid.to_owned())
}

/// An event stops being one; the label, its statements and sub-labels stay (`labelops.to_tag`).
pub fn to_tag(con: &Connection, lid: &str) -> Result<String> {
    let Some(ev) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    if !is_top_event(&ev) {
        return refuse("Ці файли й так не мають спільної мітки.");
    }
    let name = if is_mine(&ev.kind, &ev.extra) {
        ev.name.clone()
    } else {
        head(&ev.name).to_owned()
    };
    let fids = files_of(con, lid)?;
    dismiss(con, &fids)?;
    con.execute(
        "DELETE FROM file_labels WHERE rowid IN (SELECT statement_row FROM event_candidates WHERE label_id=?)",
        [lid],
    )?;
    let mut ex = ev.extra;
    if ex.get("kind").and_then(Value::as_str) == Some("подія") {
        said::say_label(con, lid, "kind", None)?;
        ex.shift_remove("kind");
    }
    ex.insert("made_by".into(), json!("user"));
    let name = free(con, "tag", &name, lid)?;
    if said::label_facts(con, lid)?.contains_key("name") {
        said::name_label(con, lid, &name)?;
    }
    con.execute(
        "UPDATE label_details SET type='tag',name=?,extra=? WHERE id=?",
        params![name, skrynia_store::dumps(&Value::Object(ex)), lid],
    )?;
    log(
        con,
        "to-tag",
        "label",
        lid,
        json!({"from": ev.name, "files": fids.len()}),
    )?;
    recheck_later(con, Some(lid))?;
    Ok(lid.to_owned())
}

/// What a label is: «мітка», «подія», «людина» … (`labelops.KINDS`).
pub const KINDS: [&str; 9] = [
    "мітка",
    "подія",
    "людина",
    "тварина",
    "виріб",
    "бренд",
    "місце",
    "проєкт",
    "документ",
];

/// Rough time bounds from the dates of a label's files, reliable dates first.
pub fn period_from_files(con: &Connection, lid: &str) -> Result<Option<(String, String)>> {
    let rows: Vec<(String, Option<String>)> = con
        .prepare(
            "SELECT f.taken_at, f.date_source FROM applied_statements fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND fl.sign=1 AND f.taken_at IS NOT NULL",
        )?
        .query_map([lid], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let good: Vec<&String> = rows
        .iter()
        .filter(|r| {
            matches!(
                r.1.as_deref(),
                Some("user" | "exif" | "video" | "filename" | "email" | "document")
            )
        })
        .map(|r| &r.0)
        .collect();
    let all: Vec<&String> = if good.is_empty() {
        rows.iter().map(|r| &r.0).collect()
    } else {
        good
    };
    match (all.iter().min(), all.iter().max()) {
        (Some(lo), Some(hi)) => Ok(Some((
            lo.chars().take(10).collect(),
            hi.chars().take(10).collect(),
        ))),
        _ => Ok(None),
    }
}

/// Change what a label is (`labelops.set_kind`); to «подія» and back changes its type too.
pub fn set_kind(con: &Connection, lid: &str, kind: &str) -> Result<String> {
    let kind: String = kind.trim().to_lowercase().chars().take(30).collect();
    let kind = if kind.is_empty() {
        "мітка".to_owned()
    } else {
        kind
    };
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let event = is_top_event(&lab);
    let lid = if kind == "подія" && !event {
        if !USER_TYPES.contains(&lab.kind.as_str()) {
            return Ok(lid.to_owned());
        }
        to_event(con, lid)?
    } else if kind != "подія" && event {
        to_tag(con, lid)?
    } else {
        lid.to_owned()
    };
    said::say_label(con, &lid, "kind", Some(&json!(kind)))?;
    let mut ex = label_extra(con, &lid)?;
    if kind == "подія" {
        if let Some((lo, hi)) = period_from_files(con, &lid)? {
            ex.entry("start").or_insert(json!(format!("{lo}T00:00:00")));
            ex.entry("end").or_insert(json!(format!("{hi}T23:59:59")));
        }
    }
    set_label_extra(con, &lid, &ex)?;
    log(con, "kind", "label", &lid, json!({"kind": kind}))?;
    Ok(lid)
}

/// The pairs the user said are different labels.
fn distinct(con: &Connection) -> Result<HashSet<BTreeSet<String>>> {
    Ok(serde_json::from_value::<Vec<Vec<String>>>(answers::value(con, answers::DISTINCT)?)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.into_iter().collect())
        .collect())
}

/// «Це різні»: the pair is not asked about again.
pub fn mark_distinct(con: &Connection, a: &str, b: &str) -> Result<()> {
    answers::add(con, answers::DISTINCT, &json!([a, b]))?;
    log(con, "distinct", "label", a, json!({"з": b}))
}

/// «Так, частина»: `child` is a kind of `parent` (Вуді ⊂ Сумки).
pub fn set_part(con: &Connection, child: &str, parent: &str) -> Result<()> {
    let mut ex = label_extra(con, child)?;
    ex.insert("part_of".into(), json!(parent));
    set_label_extra(con, child, &ex)?;
    log(con, "part-of", "label", child, json!({"ціле": parent}))?;
    recheck_later(con, Some(child))
}

/// The answer to a pair the archive asked about (`/label_pair`): `merge`, `part` or `distinct`.
pub fn answer_pair(
    con: &Connection,
    session: Option<&str>,
    a: &str,
    b: &str,
    act: &str,
    name: &str,
) -> Result<()> {
    let name = name.trim();
    let action = match act {
        "merge" => "merge",
        "part" => "direction",
        "distinct" => "reject",
        _ => return refuse("Невідома відповідь."),
    };
    Capture::new(con, session)?.record(
        action,
        &[],
        &[a.to_owned(), b.to_owned()],
        json!({}),
        Some(act),
    )?;
    match act {
        "merge" => merge(con, a, b, (!name.is_empty()).then_some(name)).map(|_| ()),
        "part" => set_part(con, a, b),
        _ => mark_distinct(con, a, b),
    }
}

/// Undo an automatic merge: two labels on the same files again, never merged again (`labelops.unmerge`).
pub fn unmerge(con: &Connection, keep: &str, data: &Value) -> Result<()> {
    let src = &data["src"];
    let kind = src["type"].as_str().unwrap_or("tag");
    let name = src["name"].as_str().unwrap_or("?");
    let extra = object(src["extra"].as_str().map(str::to_owned));
    let new = label_id(
        con,
        kind,
        &free(con, kind, name, "")?,
        None,
        Some(&extra),
        Some(1),
        Scope::Own,
    )?;
    let w = weight(con, &new)?;
    for f in data["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        assign(
            con,
            f,
            &new,
            "user",
            &Assign {
                confidence: w,
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'",
            params![f, new],
        )?;
    }
    if visible_label(con, keep)?.is_some() {
        let name = data["tgt_name"].as_str().unwrap_or("?");
        con.execute(
            "UPDATE label_details SET name=? WHERE id=?",
            params![free(con, "tag", name, keep)?, keep],
        )?;
        mark_distinct(con, keep, &new)?;
    }
    Ok(())
}

/// One pair of labels the archive asks about.
#[derive(Debug, Clone)]
pub struct Pair {
    pub a: (String, String),
    pub b: (String, String),
    /// Share of common files (for «одне й те саме») or the sizes (part, whole).
    pub share: f64,
    pub sizes: (usize, usize),
}

fn kind_of(extra: &Map<String, Value>) -> String {
    extra
        .get("kind")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("мітка")
        .to_owned()
}

/// Pairs of labels (the user's and events) on nearly the same files: «можливо, одне й те саме».
pub fn similar_pairs(con: &Connection, limit: usize) -> Result<Vec<Pair>> {
    let dist = distinct(con)?;
    let mut rows: HashMap<String, (String, String, Map<String, Value>)> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT id,type,name,extra FROM label_details WHERE type IN ('tag','entity','collection','event') AND parent_id=0",
        )?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            rows.insert(r.get(0)?, (r.get(1)?, r.get(2)?, object(r.get(3)?)));
        }
    }
    let mut files: HashMap<String, BTreeSet<String>> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.label_id, fl.file_id FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
             WHERE fl.sign=1 AND l.parent_id=0 AND l.type IN ('tag','entity','collection','event')",
        )?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            files.entry(r.get(0)?).or_default().insert(r.get(1)?);
        }
    }
    files.retain(|lid, s| s.len() >= 2 && rows.contains_key(lid));
    let mut by_file: HashMap<&String, Vec<&String>> = HashMap::new();
    for (lid, s) in &files {
        for f in s {
            by_file.entry(f).or_default().push(lid);
        }
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for lids in by_file.values() {
        for i in 0..lids.len() {
            for j in i + 1..lids.len() {
                let (a, b) = if lids[i] < lids[j] {
                    (lids[i], lids[j])
                } else {
                    (lids[j], lids[i])
                };
                if !seen.insert((a.clone(), b.clone())) {
                    continue;
                }
                let (ra, rb) = (&rows[a], &rows[b]);
                if !(is_mine(&ra.0, &ra.2) || is_mine(&rb.0, &rb.2)) {
                    continue;
                }
                let pair: BTreeSet<String> = [a.clone(), b.clone()].into();
                let part = |x: &Map<String, Value>, other: &str| {
                    x.get("part_of").and_then(Value::as_str) == Some(other)
                };
                if dist.contains(&pair) || part(&ra.2, b) || part(&rb.2, a) {
                    continue;
                }
                let (sa, sb) = (&files[a], &files[b]);
                let share = sa.intersection(sb).count() as f64 / sa.union(sb).count() as f64;
                if share >= SAME_FILES {
                    out.push(Pair {
                        a: (a.clone(), ra.1.clone()),
                        b: (b.clone(), rb.1.clone()),
                        share,
                        sizes: (sa.len(), sb.len()),
                    });
                }
            }
        }
    }
    out.sort_by(|x, y| y.share.total_cmp(&x.share).then(x.a.0.cmp(&y.a.0)));
    out.truncate(limit);
    Ok(out)
}

const NOT_PART: [&str; 5] = ["людина", "тварина", "бренд", "місце", "подія"];

/// (part, whole): the user's label wholly inside another and at most 70% of it («це частина?»).
pub fn part_pairs(con: &Connection, limit: usize) -> Result<Vec<Pair>> {
    let dist = distinct(con)?;
    let mut rows: HashMap<String, (String, Map<String, Value>)> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT id,name,extra FROM label_details WHERE type IN ('tag','entity','collection')",
        )?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            rows.insert(r.get(0)?, (r.get(1)?, object(r.get(2)?)));
        }
    }
    let mut sets: HashMap<String, BTreeSet<String>> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.label_id, fl.file_id FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
             JOIN files f ON f.id=fl.file_id WHERE fl.sign=1 AND f.here
             AND (fl.source IN ('user','merge') OR fl.model='spread') AND l.type IN ('tag','entity','collection')",
        )?;
        let mut q = st.query([])?;
        while let Some(r) = q.next()? {
            sets.entry(r.get(0)?).or_default().insert(r.get(1)?);
        }
    }
    sets.retain(|lid, s| {
        s.len() >= MIN_FILES
            && rows
                .get(lid)
                .is_some_and(|r| !r.1.contains_key("project_root"))
    });
    let mut out = Vec::new();
    for (a, sa) in &sets {
        let ra = &rows[a];
        if ra.1.contains_key("part_of") {
            continue;
        }
        for (b, sb) in &sets {
            let rb = &rows[b];
            let pair: BTreeSet<String> = [a.clone(), b.clone()].into();
            if a == b
                || dist.contains(&pair)
                || rb.1.get("part_of").and_then(Value::as_str) == Some(a)
            {
                continue;
            }
            let (kc, kp) = (kind_of(&ra.1), kind_of(&rb.1));
            let could = !NOT_PART.contains(&kc.as_str())
                && !NOT_PART.contains(&kp.as_str())
                && (kc == kp || kc == "мітка" || kp == "мітка");
            if sa.is_subset(sb) && sa.len() as f64 <= PART_MAX * sb.len() as f64 && could {
                out.push(Pair {
                    a: (a.clone(), ra.0.clone()),
                    b: (b.clone(), rb.0.clone()),
                    share: sa.len() as f64 / sb.len() as f64,
                    sizes: (sa.len(), sb.len()),
                });
            }
        }
    }
    out.sort_by(|x, y| y.sizes.0.cmp(&x.sizes.0).then(x.a.0.cmp(&y.a.0)));
    out.truncate(limit);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{mark, Target};
    use crate::testing::{archive, count};

    #[test]
    fn common_names() {
        assert_eq!(combine("Мій кіт", "Вася"), "Мій кіт Вася");
        assert_eq!(combine("Ювілей", "Ювілей 50 років"), "Ювілей 50 років");
        assert_eq!(combine("Енн/Вуді", "Енн|Вуді"), "Енн/Вуді");
        assert_eq!(norm("Мій  кіт_Вася!"), "мій кіт вася");
    }

    #[test]
    fn merge_pairs_and_kinds() {
        let (_d, mut a, ids) = archive(4);
        a.write(|con| {
            let cat = mark(con, None, &ids, Target::Name("Кіт"), "tag", 1, false).unwrap();
            let vasya = mark(con, None, &ids, Target::Name("Вася"), "tag", 1, false).unwrap();
            let pairs = similar_pairs(con, 10).unwrap();
            assert_eq!(pairs.len(), 1);
            let (kept, moved) = merge(con, &vasya, &cat, None).unwrap();
            assert_eq!(kept, cat);
            assert_eq!(moved.len(), 4);
            assert_eq!(
                count(con, "SELECT COUNT(*) FROM labels WHERE role='tag'"),
                1
            );
            let name: String =
                con.query_row("SELECT name FROM labels WHERE id=?", [&kept], |r| r.get(0))?;
            assert_eq!(name, "Кіт Вася");
            let bag = mark(con, None, &ids[..2], Target::Name("Сумка"), "tag", 1, false).unwrap();
            let all = mark(con, None, &ids, Target::Name("Речі"), "tag", 1, false).unwrap();
            let parts = part_pairs(con, 10).unwrap();
            assert!(parts.is_empty(), "two files are too few for a part");
            mark_distinct(con, &bag, &all).unwrap();
            let ev = set_kind(con, &bag, "подія").unwrap();
            assert_eq!(
                count(con, "SELECT COUNT(*) FROM labels WHERE role='event'"),
                1
            );
            to_tag(con, &ev).unwrap();
            delete(con, None, &all).unwrap();
            assert_eq!(
                count(
                    con,
                    "SELECT COUNT(*) FROM labels WHERE name='Речі' AND role='tag'"
                ),
                0
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn merge_into_never_makes_a_new_label() {
        let (_d, mut a, ids) = archive(3);
        a.write(|con| {
            let cat = mark(con, None, &ids, Target::Name("Кіт"), "tag", 1, false).unwrap();
            let before = count(con, "SELECT COUNT(*) FROM labels");
            let err = merge_into(con, None, &cat, "Такої немає").unwrap_err();
            assert!(err.to_string().contains("Такої мітки немає"), "{err}");
            assert_eq!(count(con, "SELECT COUNT(*) FROM labels"), before);
            let name: String =
                con.query_row("SELECT name FROM labels WHERE id=?", [&cat], |r| r.get(0))?;
            assert_eq!(name, "Кіт", "a refused merge must not rename");
            let dog = mark(con, None, &ids[..1], Target::Name("Пес"), "tag", 1, false).unwrap();
            assert_eq!(merge_into(con, None, &cat, "Пес").unwrap(), dog);
            let fox = mark(con, None, &ids[..1], Target::Name("Лис"), "tag", 1, false).unwrap();
            assert!(merge_with(con, None, &fox, "немає-такого-id").is_err());
            assert_eq!(merge_with(con, None, &fox, &dog).unwrap(), dog);
            let name: String =
                con.query_row("SELECT name FROM labels WHERE id=?", [&dog], |r| r.get(0))?;
            assert_eq!(name, "Пес", "the picked label keeps its name");
            Ok(())
        })
        .unwrap();
    }

    /// All that is kept of labels and what is said with them, without the times the rows changed.
    fn all_of_labels(con: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        for sql in [
            "SELECT 'label',id,name,role,sensitive,json(properties) FROM labels",
            "SELECT 'fact',label_id,what,value FROM user_label_facts",
            "SELECT 'his',label_id,file_id,yes,how,said FROM user_labels",
            "SELECT 'face',label_id,file_id,face FROM user_faces",
            "SELECT 'carried',label_id,file_id,who,yes FROM user_carried",
            "SELECT 'row',label_id,file_id,source,model,provenance,attribution,value>0,solid FROM file_labels",
        ] {
            let mut st = con.prepare(sql).unwrap();
            let n = st.column_count();
            let rows = st
                .query_map([], |r| {
                    (0..n)
                        .map(|i| Ok(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?)))
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .unwrap();
            out.extend(rows.map(|r| r.unwrap().join(" ")));
        }
        out.sort();
        out
    }

    /// A merge made before schema 11 has its «before» in the rows of that time; it can still be taken back.
    #[test]
    fn a_merge_of_an_older_version_is_taken_back() {
        let (_d, mut a, ids) = archive(4);
        a.write(|con| {
            let olha = mark(con, None, &ids[..2], Target::Name("Ольга"), "tag", 1, false).unwrap();
            mark(con, None, &ids[3..], Target::Id(&olha), "tag", -1, false).unwrap();
            said::set_faces(con, &ids[0], &olha, &[json!({"file": ids[0], "index": 0, "box": [1, 2, 3, 4]})])?;
            said::name_label(con, &olha, "Оля")?;
            said::say_label(con, &olha, "hidden", Some(&json!(1)))?;
            let trip = label_id(con, "event", "Субота", None, None, None, Scope::Own)?;
            for f in &ids {
                assign(con, f, &trip, "model", &Assign { model: "events-v1", ..Default::default() })?;
            }
            let before = all_of_labels(con);
            let (kept, _) = merge(con, &trip, &olha, None).unwrap();
            assert_ne!(before, all_of_labels(con));

            // the journal's row as schema 10 wrote it: no tables of his but user_labels, the faces in the row's properties
            let (jid, data): (i64, String) =
                con.query_row("SELECT id,data FROM journal WHERE action='merge'", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut d: Value = serde_json::from_str(&data).unwrap();
            let faces = d["до"]["user_faces"].as_array().unwrap().clone();
            assert_eq!(faces.len(), 1);
            let snap = d["до"].as_object_mut().unwrap();
            for t in ["user_carried", "user_faces", "user_label_facts", "label_guesses"] {
                snap.shift_remove(t);
            }
            for r in snap["user_labels"].as_array_mut().unwrap() {
                r.as_object_mut().unwrap().shift_remove("said");
            }
            for r in snap["file_labels"].as_array_mut().unwrap() {
                if r["provenance"] == "user" && r["file_id"] == faces[0]["file_id"] {
                    let f: Value = serde_json::from_str(faces[0]["face"].as_str().unwrap()).unwrap();
                    r["properties"] = json!(json!({"faces": [f]}).to_string());
                }
            }
            con.execute("UPDATE journal SET data=? WHERE id=?", params![d.to_string(), jid])?;

            undo_merge(con, &[kept]).unwrap();
            assert_eq!(before, all_of_labels(con));
            Ok(())
        })
        .unwrap();
    }
}
