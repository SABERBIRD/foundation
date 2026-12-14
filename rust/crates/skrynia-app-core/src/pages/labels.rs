//! «Мітки» (the tree and the pairs to check), one label's page, and «Невпевнено».

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_review::{findings, labelops, tree, unsure};

use super::{hits, s, session, write};
use crate::{err, Core, Res};

fn extra_of(text: Option<String>) -> Map<String, Value> {
    text.and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn ids(con: &Connection, sql: &str, p: impl rusqlite::Params) -> Res<Vec<String>> {
    let mut st = con.prepare(sql).map_err(err)?;
    let rows = st
        .query_map(p, |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    Ok(rows)
}

fn pair(p: &labelops::Pair) -> Value {
    json!({"a": {"id": p.a.0, "name": p.a.1}, "b": {"id": p.b.0, "name": p.b.1},
           "share": p.share, "sizes": [p.sizes.0, p.sizes.1]})
}

// ---------------------------------------------------------------- «Мітки»

/// «Мітки» as albums: every label the user sees (no service ones: types, formats, folders, months) with
/// its number of files and a cover, the newest picture among them. Folder names are not labels.
pub fn albums(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let mut st = con
        .prepare(
            "SELECT l.id, coalesce(n.name,l.name), COUNT(DISTINCT fl.file_id)
             FROM labels l JOIN applied_file_labels fl ON fl.label_id=l.id
             JOIN files f ON f.id=fl.file_id AND f.trashed_at IS NULL
             LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=1
             WHERE l.service=0 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
             AND fl.value>0 AND (fl.user_id IS NULL OR fl.user_id=1) AND NOT EXISTS (
                 SELECT 1 FROM applied_file_labels no WHERE no.label_id=l.id AND no.file_id=fl.file_id
                 AND no.user_id=1 AND no.source IN ('set','confirmed') AND no.value<0)
             GROUP BY l.id",
        )
        .map_err(err)?;
    let rows: Vec<(String, String, i64)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    let mut cover = con
        .prepare(
            "SELECT f.id FROM applied_file_labels fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND fl.value>0 AND f.trashed_at IS NULL AND f.kind='image' AND f.sensitive=0
             ORDER BY f.taken_at DESC LIMIT 8",
        )
        .map_err(err)?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, name, files) in rows {
        let ids: Vec<String> = cover
            .query_map([&id], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        let thumb = ids.iter().find_map(|fid| crate::browse::thumb(&con, fid)).or_else(|| {
            ids.first().and_then(|fid| {
                skrynia_import::import::file_path(&con, fid)
                    .ok()
                    .flatten()
                    .map(|p| p.display().to_string())
            })
        });
        out.push(json!({"id": id, "name": name, "files": files, "thumb": thumb}));
    }
    out.sort_by(|a, b| {
        skrynia_slices::fold(a["name"].as_str().unwrap_or(""))
            .cmp(&skrynia_slices::fold(b["name"].as_str().unwrap_or("")))
    });
    Ok(json!({"labels": out}))
}

/// The labels the selected files carry (the same ones «Мітки» counts), each with how many of them have it,
/// and which of them (`files`), so the selection bar can offer to take a label off them, or put it on the rest. Most shared first.
pub fn selection_labels(core: &Core, files: &[String]) -> Res<Value> {
    let con = core.reader()?;
    if files.is_empty() {
        return Ok(json!({"labels": [], "files": 0}));
    }
    let list = serde_json::to_string(files).map_err(err)?;
    let mut st = con
        .prepare(
            "SELECT l.id, coalesce(n.name,l.name), COUNT(DISTINCT fl.file_id), json_group_array(DISTINCT fl.file_id)
             FROM json_each(?1) sel
             JOIN applied_file_labels fl ON fl.file_id=sel.value
             JOIN labels l ON l.id=fl.label_id
             JOIN files f ON f.id=fl.file_id AND f.trashed_at IS NULL
             LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=1
             WHERE l.service=0 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
             AND fl.value>0 AND (fl.user_id IS NULL OR fl.user_id=1) AND NOT EXISTS (
                 SELECT 1 FROM applied_file_labels no WHERE no.label_id=l.id AND no.file_id=fl.file_id
                 AND no.user_id=1 AND no.source IN ('set','confirmed') AND no.value<0)
             GROUP BY l.id",
        )
        .map_err(err)?;
    let mut rows: Vec<(String, String, i64, String)> = st
        .query_map([&list], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    rows.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| skrynia_slices::fold(&a.1).cmp(&skrynia_slices::fold(&b.1)))
    });
    let distinct: HashSet<&String> = files.iter().collect();
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, name, count, has)| {
            let has: Value = serde_json::from_str(&has).unwrap_or(Value::Null);
            json!({"id": id, "name": name, "count": count, "files": has})
        })
        .collect();
    Ok(json!({"labels": out, "files": distinct.len()}))
}

pub fn labels(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let t = tree::slices(&con).map_err(err)?;
    let order = tree::ranked(&con, &t).map_err(err)?;
    let branches: Vec<Value> = order
        .iter()
        .map(|name| {
            let parts = &t[name];
            let mut subs: Vec<(&Option<String>, &Vec<tree::Item>)> = parts.iter().collect();
            subs.sort_by(|a, b| (a.0.is_some(), a.0).cmp(&(b.0.is_some(), b.0)));
            let total: usize = parts.values().map(Vec::len).sum();
            json!({
                "name": name,
                "count": total,
                "folded": tree::COLLAPSED.contains(&name.as_str()),
                "subs": subs.iter().map(|(sub, items)| json!({
                    "name": sub,
                    "labels": items.iter().map(|i| json!({"id": i.id, "name": i.name, "mine": i.mine,
                        "hidden": i.hidden, "files": i.files})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let same = labelops::similar_pairs(&con, unsure::SESSION_LIMIT).map_err(err)?;
    let parts = labelops::part_pairs(&con, unsure::SESSION_LIMIT).map_err(err)?;
    drop(con);
    // what the user was shown, for the label trust (like the old page)
    let shown: Vec<(Vec<String>, &str, f64)> = same
        .iter()
        .map(|p| (vec![p.a.0.clone(), p.b.0.clone()], "merge", p.share))
        .chain(
            parts
                .iter()
                .map(|p| (vec![p.a.0.clone(), p.b.0.clone()], "direction", p.share)),
        )
        .collect();
    if !shown.is_empty() {
        let session = session();
        let _ = write(core, move |con| {
            for (labels, kind, share) in &shown {
                skrynia_review::decisions::show(
                    con,
                    Some(session),
                    &[],
                    labels,
                    kind,
                    Some(*share),
                    &Map::new(),
                )?;
            }
            Ok(())
        });
    }
    Ok(json!({
        "branches": branches,
        "same": same.iter().map(pair).collect::<Vec<_>>(),
        "parts": parts.iter().map(pair).collect::<Vec<_>>(),
    }))
}

// ---------------------------------------------------------------- one label

const LABEL_FILES: usize = 2000;

pub fn label(core: &Core, args: &Value) -> Res<Value> {
    let lid = s(args, "id").to_owned();
    let con = core.reader()?;
    let row = con
        .query_row(
            "SELECT name,type,CAST(parent_id AS TEXT),extra FROM label_details WHERE id=?
             AND (level='shared' OR author IS NULL OR author=1)",
            [&lid],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()
        .map_err(err)?;
    let Some((name, kind, parent, extra)) = row else {
        return Err("Такої мітки немає (можливо, її вже об'єднали чи видалили).".into());
    };
    let ex = extra_of(extra);
    let parent = parent.filter(|p| p != "0");
    let parent_name: Option<String> = match &parent {
        Some(p) => con
            .query_row("SELECT name FROM label_details WHERE id=?", [p], |r| {
                r.get(0)
            })
            .optional()
            .map_err(err)?,
        None => None,
    };
    let files = ids(
        &con,
        "SELECT f.id FROM applied_statements fl JOIN files f ON f.id=fl.file_id
         WHERE fl.label_id=?1 AND fl.sign=1
         AND f.id NOT IN (SELECT file_id FROM applied_statements WHERE label_id=?1 AND source='user' AND sign=-1)
         GROUP BY f.id ORDER BY f.taken_at, f.id LIMIT ?2",
        params![lid, LABEL_FILES as i64],
    )?;
    let anc_hidden = con
        .query_row(
            "WITH RECURSIVE a(id, pid) AS (SELECT id, parent_id FROM label_details WHERE id=?
               UNION SELECT l.id, l.parent_id FROM label_details l JOIN a ON l.id = a.pid)
             SELECT 1 FROM a JOIN label_details l ON l.id=a.id
             WHERE json_extract(l.extra, '$.hidden') = 1 LIMIT 1",
            [&lid],
            |_| Ok(()),
        )
        .optional()
        .map_err(err)?
        .is_some();
    let mine = labelops::is_mine(&kind, &ex);
    let folder = kind == "facet" && parent_name.as_deref() == Some("Папка");
    let event = kind == "event";
    // files near the event in time that are not in it
    let mut near = Vec::new();
    if event {
        if let (Some(start), Some(end)) = (
            ex.get("start").and_then(Value::as_str),
            ex.get("end").and_then(Value::as_str),
        ) {
            let mut st = con
                .prepare(
                    "SELECT id, extra FROM files WHERE taken_at BETWEEN datetime(?1, '-6 hours') AND datetime(?2, '+6 hours')
                     AND trashed_at IS NULL
                     AND id NOT IN (SELECT file_id FROM applied_statements WHERE label_id=?3) ORDER BY taken_at LIMIT 60",
                )
                .map_err(err)?;
            let rows = st
                .query_map(params![start, end, lid], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(err)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(err)?;
            near = rows
                .into_iter()
                .filter(|(_, x)| {
                    extra_of(x.clone())
                        .get("date_reliability")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0)
                        >= 0.4
                })
                .map(|(id, _)| id)
                .collect();
        }
    }
    let vetoed = ids(
        &con,
        "SELECT DISTINCT f.id FROM applied_statements fl JOIN files f ON f.id=fl.file_id
         WHERE fl.label_id=? AND fl.source='user' AND fl.sign=-1",
        [&lid],
    )?;
    // parts of an event (pauses between shots split it)
    let mut sections = Vec::new();
    if event {
        let mut st = con
            .prepare(
                "SELECT id,name FROM label_details WHERE type='event' AND CAST(parent_id AS TEXT)=?
                 AND id IN (SELECT label_id FROM applied_statements WHERE sign=1)
                 ORDER BY json_extract(extra,'$.start')",
            )
            .map_err(err)?;
        let kids = st
            .query_map([&lid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        let mut inside = HashSet::new();
        for (kid, kname) in &kids {
            let kf = ids(
                &con,
                "SELECT f.id FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                 WHERE fl.label_id=? AND fl.sign=1 GROUP BY f.id ORDER BY f.taken_at",
                [kid],
            )?;
            inside.extend(kf.iter().cloned());
            sections.push(json!({"id": kid, "name": kname, "files": hits(&con, &kf)?}));
        }
        if !kids.is_empty() {
            let rest: Vec<String> = files
                .iter()
                .filter(|f| !inside.contains(*f))
                .cloned()
                .collect();
            if !rest.is_empty() {
                sections.push(
                    json!({"id": null, "name": "Без вкладеної мітки", "files": hits(&con, &rest)?}),
                );
            }
        }
    }
    let period = ex.get("period").cloned().unwrap_or(Value::Null);
    let removable = ["tag", "entity", "collection", "smart", "event"].contains(&kind.as_str());
    let mergeable = !["service", "space", "copies", "similar"].contains(&kind.as_str());
    let named = ["event", "tag", "collection", "entity"].contains(&kind.as_str());
    Ok(json!({
        "id": lid,
        "name": name,
        "title": match &parent_name { Some(p) => format!("{p} › {name}"), None => name.clone() },
        "type": kind,
        "kind": ex.get("kind").and_then(Value::as_str).unwrap_or("мітка"),
        "kinds": labelops::KINDS,
        "count": files.len(),
        "hidden": truthy(ex.get("hidden")),
        "hidden_above": anc_hidden,
        "sensitive": truthy(ex.get("sensitive")),
        "nsfw": truthy(ex.get("nsfw")),
        "hide_adult": crate::slices::hide_adult(&con),
        "can_flag": kind != "service",
        "doubt": ex.get("confidence").and_then(Value::as_f64).is_some_and(|c| c < 0.65),
        "can_rename": named,
        "can_kind": named,
        "folder": folder,
        "project": if truthy(ex.get("personal")) {
            json!({"root": ex.get("project_root").and_then(Value::as_str).unwrap_or(""), "sure": truthy(ex.get("sure"))})
        } else { Value::Null },
        "period": if mine && !event && !truthy(ex.get("personal")) { json!({
            "from": period.get("from").and_then(Value::as_str).unwrap_or(""),
            "to": period.get("to").and_then(Value::as_str).unwrap_or(""),
        }) } else { Value::Null },
        "auto_period": if event && parent.is_none() && truthy(period.get("auto")) { period.clone() } else { Value::Null },
        "can_merge": mergeable,
        "delete": if removable {
            json!(if event && !mine { "Прибрати цю мітку" } else { "Видалити мітку" })
        } else { Value::Null },
        "delete_hint": if event { "мітка зникне, а Скриня більше не пропонуватиме цим файлам спільну мітку; самі файли лишаться" }
                       else { "мітка зникне з усіх файлів; самі файли лишаться" },
        "files": if sections.is_empty() { json!(hits(&con, &files)?) } else { json!([]) },
        "sections": sections,
        "near": hits(&con, &near)?,
        "vetoed": hits(&con, &vetoed)?,
    }))
}

// ---------------------------------------------------------------- «Невпевнено»

pub fn unsure_page(core: &Core) -> Res<Value> {
    let hidden = {
        let con = core.reader()?;
        findings::hidden(&con).map_err(err)?
    };
    let session = session();
    let u = write(core, move |con| {
        unsure::collect(con, Some(session), &hidden)
    })?;
    let con = core.reader()?;
    let mut questions = Vec::new();
    for q in &u.questions {
        let sources: Vec<String> = q.sources.iter().map(|x| x.0.clone()).collect();
        let shown = hits(&con, &sources)?;
        questions.push(json!({
            "file": hits(&con, std::slice::from_ref(&q.file))?.pop(),
            "label": q.label, "name": q.label_name, "sign": q.sign,
            "sources": q.sources.iter().map(|(f, v)| json!({
                "id": f, "yes": *v > 0.0,
                "name": shown.iter().find(|h| h["id"] == f.as_str()).map(|h| h["name"].clone()),
            })).collect::<Vec<_>>(),
        }));
    }
    let mut dups = Vec::new();
    for (g, fs) in &u.dups {
        // the same pixels in every file (nothing the search could have got wrong); never «Дублікати»,
        // which are the same bytes (one record), so `exact` stays false
        let same_picture: bool = con
            .query_row(
                "SELECT COUNT(*)>0 AND SUM(json_extract(value,'$.як')='копія')=COUNT(*)
                 FROM label_statements WHERE label_id=? AND source='model' AND model=?",
                rusqlite::params![g, skrynia_import::dups::MODEL],
                |r| r.get(0),
            )
            .map_err(err)?;
        // where each copy lies in the archive, the same folder «Дублікати» shows
        let mut files = hits(&con, fs)?;
        for (f, id) in files.iter_mut().zip(fs) {
            let (now, _) = skrynia_import::trash::whereabouts(&con, id).map_err(err)?;
            f["lies"] = json!(now);
            super::records::dup_facts(&con, f, id)?;
        }
        dups.push(json!({"group": g, "files": files, "exact": false, "same_picture": same_picture}));
    }
    let mut labels = Vec::new();
    for l in &u.labels {
        let fs: Vec<String> = l.files.iter().map(|d| d.file.clone()).collect();
        let mut rows = hits(&con, &fs)?;
        why(&mut rows, &l.files);
        labels.push(
            json!({"id": l.label, "name": l.name, "sure": hits(&con, &l.sure)?, "files": rows}),
        );
    }
    let of: Vec<String> = u.other.iter().map(|d| d.file.clone()).collect();
    let mut other = hits(&con, &of)?;
    why(&mut other, &u.other);
    Ok(
        json!({"total": u.total, "questions": questions, "dups": dups, "labels": labels, "other": other}),
    )
}

fn why(rows: &mut [Value], doubts: &[unsure::Doubt]) {
    for row in rows {
        if let Some(d) = doubts.iter().find(|d| row["id"] == d.file.as_str()) {
            row["why"] = json!(d.why);
        }
    }
}
