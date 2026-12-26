//! The file page's review part (the old app's `/file/<id>`): labels by branch with their «так / ні / ×»,
//! the date with its doubt and the user's own date, the trash, what is near the file, and «Знайти
//! схожі» by look. The media, the text and the speech come from `browse::file`.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::types::Value as Sql;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_labels::UNCERTAIN;
use skrynia_review::derive::DERIVED;
use skrynia_review::{folders, tree};

use super::{hits, s, session, write};
use crate::{err, Core, Res};

/// `web.DATE_SRC_UA`: where the date of a file came from.
fn date_source_ua(src: &str) -> &str {
    match src {
        "user" => "твоя дата",
        "exif" => "EXIF",
        "video" => "метадані відео",
        "email" => "дата листа",
        "filename" => "назва файлу",
        "document" => "метадані документа",
        "mtime" => "дата зміни файлу",
        "import" => "дата імпорту",
        other => other,
    }
}

fn text(v: Sql) -> Option<String> {
    match v {
        Sql::Text(t) => Some(t),
        Sql::Integer(i) => Some(i.to_string()),
        _ => None,
    }
}

fn object(text: Option<&str>) -> Map<String, Value> {
    text.and_then(|t| serde_json::from_str::<Value>(t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// One statement on the file, with its label.
struct Row {
    label: String,
    name: String,
    kind: String,
    parent: Option<String>,
    pname: Option<String>,
    ptype: Option<String>,
    source: String,
    model: String,
    sign: i64,
    confidence: Option<f64>,
    value: Option<String>,
    attribution: Option<String>,
}

fn rows(con: &Connection, fid: &str) -> Res<Vec<Row>> {
    let mut st = con
        .prepare(
            "SELECT fl.label_id, l.name, l.type, l.parent_id, p.name, p.type, fl.source, fl.model, fl.sign,
                    fl.confidence, fl.value, fl.attribution
             FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
             LEFT JOIN label_details p ON p.id=l.parent_id
             WHERE fl.file_id=? ORDER BY l.type, p.name, l.name",
        )
        .map_err(err)?;
    let out = st
        .query_map([fid], |r| {
            Ok(Row {
                label: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                parent: text(r.get(3)?),
                pname: r.get(4)?,
                ptype: r.get(5)?,
                source: r.get(6)?,
                model: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                sign: r.get(8)?,
                confidence: r.get(9)?,
                value: r.get(10)?,
                attribution: r.get(11)?,
            })
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    Ok(out)
}

/// The review part of the file page.
pub fn card(core: &Core, args: &Value) -> Res<Value> {
    let fid = s(args, "id").to_owned();
    let con = core.reader()?;
    type F = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    );
    let f: Option<F> = con
        .query_row(
            "SELECT taken_at, date_source, extra, trashed_at, parse_state FROM files WHERE id=?",
            [&fid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .map_err(err)?;
    let Some((taken_at, date_source, extra, trashed_at, parse_state)) = f else {
        return Err("такого файла в архіві немає".into());
    };
    let ex = object(extra.as_deref());
    let rows = rows(&con, &fid)?;

    // a doubt is not a label of its own but the state of the label it is about
    let mut doubts: HashMap<String, Vec<String>> = HashMap::new();
    let mut date_doubt = String::new();
    for r in &rows {
        if r.kind != "service" || r.name != UNCERTAIN {
            continue;
        }
        let v = object(r.value.as_deref());
        let why = v
            .get("чому")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if let Some(lab) = v.get("мітка").and_then(Value::as_str) {
            if !r.model.starts_with("suggest:") && !r.model.starts_with("user:") {
                doubts.entry(lab.to_owned()).or_default().push(why);
            }
        } else if r.model == "dates" {
            date_doubt = why;
        }
    }
    let mut grouped: IndexMap<&str, Vec<&Row>> = IndexMap::new();
    for r in &rows {
        grouped.entry(r.label.as_str()).or_default().push(r);
    }
    let places = tree::file_places(&con, &fid).map_err(err)?;
    let parents = tree::named_parents(&con, &fid).map_err(err)?;
    let sub_parents: HashSet<&str> = rows
        .iter()
        .filter(|r| r.kind == "event" && r.sign == 1)
        .filter_map(|r| r.parent.as_deref())
        .collect();
    let mine_names: HashSet<&str> = rows
        .iter()
        .filter(|r| ["tag", "entity", "collection"].contains(&r.kind.as_str()) && r.sign == 1)
        .map(|r| r.name.as_str())
        .collect();
    let mut branches: IndexMap<String, Vec<Value>> = tree::BRANCHES
        .iter()
        .map(|b| (b.to_string(), Vec::new()))
        .collect();
    let mut more = Vec::new();
    let mut asked: Vec<(String, Option<f64>)> = Vec::new();
    for (lid, rs) in &grouped {
        let r0 = rs[0];
        if ["space", "service", "copies", "similar", "letter"].contains(&r0.kind.as_str()) {
            continue;
        }
        if rs.iter().any(|r| r.source == "user" && r.sign < 0) {
            continue; // «точно ні» is not shown as a label
        }
        let user = rs
            .iter()
            .any(|r| r.attribution.as_deref() == Some("user") && r.sign > 0);
        let historical = !user
            && rs
                .iter()
                .any(|r| r.attribution.as_deref() == Some("historical") && r.sign > 0);
        let top = r0.parent.as_deref().is_none_or(|p| p == "0");
        if r0.kind == "event" && top && sub_parents.contains(lid) {
            continue; // the event shows through its part: «Подія › частина»
        }
        let (branch, sub) = places
            .get(*lid)
            .cloned()
            .unwrap_or((tree::NEUTRAL.to_owned(), None));
        let mut shown = if r0.kind == "event" {
            let part = if mine_names.contains(r0.name.as_str()) {
                String::new()
            } else {
                format!(" › {}", r0.name)
            };
            match (&r0.pname, r0.ptype.as_deref()) {
                (Some(p), Some("event")) => format!("{p}{part}"),
                _ => r0.name.clone(),
            }
        } else if r0.kind == "facet" && r0.pname.is_some() {
            let lead = sub.is_some() || branch == "Люди" || branch == tree::SERVICE;
            let p = r0.pname.as_deref().unwrap_or("");
            if lead {
                format!("{p}: {}", r0.name)
            } else {
                r0.name.clone()
            }
        } else {
            let mut t = match &sub {
                Some(sub) => format!("{sub}: {}", r0.name),
                None => r0.name.clone(),
            };
            if let Some(p) = parents.get(*lid) {
                t = format!("{p} › {t}");
            }
            t
        };
        if rs
            .iter()
            .any(|r| r.value.as_deref().is_some_and(|v| v.contains("\"акцент\"")))
        {
            shown.push_str(" (акцент)");
        }
        if rs.iter().all(|r| r.model == DERIVED) {
            more.push(json!({"id": lid, "shown": shown}));
            continue;
        }
        let notes: Vec<String> = if user {
            Vec::new()
        } else {
            doubts.get(*lid).cloned().unwrap_or_default()
        };
        let ctl = if historical {
            Some("old")
        } else if !notes.is_empty() {
            let conf = rs
                .iter()
                .filter(|r| r.source == "model")
                .filter_map(|r| r.confidence)
                .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))));
            asked.push((lid.to_string(), conf));
            Some("ask")
        } else if tree::removable(&r0.kind, &branch) {
            Some("drop")
        } else {
            None
        };
        branches.entry(branch).or_default().push(json!({
            "id": lid, "shown": shown, "doubts": notes, "ctl": ctl, "kind": r0.kind,
        }));
    }
    // the system asks about these labels: the question is recorded like everywhere else
    if !asked.is_empty() {
        let f = fid.clone();
        write(core, move |con| {
            for (lid, conf) in &asked {
                skrynia_review::decisions::show(
                    con,
                    Some(session()),
                    std::slice::from_ref(&f),
                    std::slice::from_ref(lid),
                    "membership",
                    *conf,
                    &Map::new(),
                )?;
            }
            Ok(())
        })?;
    }
    let order = tree::order(
        branches
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, _)| k.as_str()),
    );
    let branches: Vec<Value> = order
        .iter()
        .map(|b| {
            json!({"name": b, "folded": tree::COLLAPSED.contains(&b.as_str()), "labels": branches[b]})
        })
        .collect();

    // the file's history: where it came from, for export back into folders
    let mut origins = Vec::new();
    {
        let mut st = con
            .prepare(
                "SELECT rel FROM origins WHERE file_id=? ORDER BY COALESCE(mtime, seen_at), id",
            )
            .map_err(err)?;
        let rels = st
            .query_map([&fid], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        for rel in rels {
            let crumbs: Vec<Value> = folders::crumbs(&rel)
                .into_iter()
                .map(|(name, path)| json!({"name": name, "path": path}))
                .collect();
            let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
            origins.push(json!({"crumbs": crumbs, "name": name}));
        }
    }
    let copies: Vec<String> = {
        let mut st = con
            .prepare(
                "SELECT o.rel FROM files d JOIN origins o ON o.file_id=d.id JOIN user_facts u ON u.file_id=d.id
                 WHERE d.trashed_at IS NOT NULL AND d.gone_at IS NULL
                   AND json_extract(u.chose,'$.лишено')=?",
            )
            .map_err(err)?;
        let v = st
            .query_map([&fid], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        v
    };

    // the date: the user can put their own (the phone got the time zone wrong, the name has it right)
    let now16: String = taken_at.as_deref().unwrap_or("").chars().take(16).collect();
    let mut date_options = Vec::new();
    for (src, label) in [("exif", "з EXIF"), ("filename", "з назви")] {
        if let Some(d) = ex.get(&format!("date_{src}")).and_then(Value::as_str) {
            let d16: String = d.chars().take(16).collect();
            if !d.is_empty() && d16 != now16 {
                date_options
                    .push(json!({"use": src, "label": label, "date": d16.replace('T', " ")}));
            }
        }
    }

    // near: collapsible sections
    let near_sql = |kinds: &str, n: usize| {
        format!(
            "SELECT DISTINCT b.file_id FROM applied_statements a
             JOIN label_details l ON l.id=a.label_id AND l.type IN ({kinds})
             JOIN applied_statements b ON b.label_id=a.label_id AND b.sign=1 JOIN files f ON f.id=b.file_id
             WHERE a.file_id=?1 AND a.sign=1 AND b.file_id<>?1 AND f.gone_at IS NULL ORDER BY f.taken_at LIMIT {n}"
        )
    };
    let mut near = Vec::new();
    for (title, kinds, limit, open) in [
        (
            "Можливі дублікати цього файлу",
            "'copies','similar'",
            60,
            true,
        ),
        ("Поруч у часі", "'event'", 120, true),
        ("З того самого листа", "'letter'", 60, true),
        (
            "З тими ж мітками",
            "'tag','entity','collection'",
            120,
            false,
        ),
    ] {
        let mut st = con.prepare(&near_sql(kinds, limit)).map_err(err)?;
        let ids = st
            .query_map([&fid], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        if !ids.is_empty() {
            near.push(json!({"title": title, "open": open, "files": hits(&con, &ids)?}));
        }
    }
    let similar = con
        .query_row("SELECT 1 FROM embeddings WHERE file_id=?", [&fid], |_| {
            Ok(())
        })
        .optional()
        .map_err(err)?
        .is_some();
    let said = skrynia_store::said::facts(&con, &fid).map_err(err)?;
    let gone: bool = con
        .query_row("SELECT gone_at IS NOT NULL FROM files WHERE id=?", [&fid], |r| r.get(0))
        .map_err(err)?;
    let chose = |k: &str| said.chose.as_ref().and_then(|d| d.get(k)).cloned().unwrap_or(Value::Null);
    let meta = |k: &str| ex.get(k).cloned().unwrap_or(Value::Null);
    Ok(json!({
        "id": fid,
        "branches": branches,
        "more": more,
        "origins": origins,
        "copies_in_trash": copies,
        "taken_at": taken_at,
        "date_source": date_source.as_deref().map(date_source_ua),
        "date_doubt": date_doubt,
        "date_user": said.date.is_some(),
        "date_options": date_options,
        "trashed_at": trashed_at,
        // erased from the bin, or missing from the folder
        "gone": gone,
        "trash_why": chose("чому"),
        "trash_kept": chose("лишено"),
        "near": near,
        "similar": similar,
        "gps": meta("gps"),
        "duration": meta("duration"),
        "title": meta("title"),
        "pages": meta("pages"),
        "unparsed": parse_state != "ok",
    }))
}

/// «Знайти схожі»: files nearest by look (cosine of the file's own picture vectors), not in the trash.
pub fn similar(core: &Core, args: &Value) -> Res<Value> {
    let fid = s(args, "id").to_owned();
    let con = core.reader()?;
    let own: Option<(String, Vec<u8>)> = con
        .query_row(
            "SELECT model, vec FROM embeddings WHERE file_id=? ORDER BY created_at DESC LIMIT 1",
            [&fid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(err)?;
    let Some((model, vec)) = own else {
        return Err("Для цього файлу ще немає вектора вигляду: його порахують у фоні.".into());
    };
    let floats = |b: &[u8]| -> Vec<f32> {
        b.chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    };
    let me = floats(&vec);
    let mut st = con
        .prepare(
            "SELECT e.file_id, e.vec FROM embeddings e JOIN files f ON f.id=e.file_id
             WHERE e.model=? AND f.here AND e.file_id<>?",
        )
        .map_err(err)?;
    let mut scored: Vec<(f32, String)> = Vec::new();
    let mut rs = st.query(params![model, fid]).map_err(err)?;
    while let Some(r) = rs.next().map_err(err)? {
        let id: String = r.get(0).map_err(err)?;
        let v = floats(&r.get::<_, Vec<u8>>(1).map_err(err)?);
        if v.len() != me.len() {
            continue;
        }
        // the vectors are stored normalized: the dot product is the cosine
        scored.push((me.iter().zip(&v).map(|(a, b)| a * b).sum(), id));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.truncate(60);
    let ids: Vec<String> = scored.into_iter().map(|(_, id)| id).collect();
    Ok(json!({
        "file": hits(&con, std::slice::from_ref(&fid))?.into_iter().next(),
        "files": hits(&con, &ids)?,
    }))
}
