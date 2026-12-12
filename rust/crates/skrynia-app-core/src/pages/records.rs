//! «Вміст не розібрано» (and any other service label), «Журнал» with its undo, and «Папки».

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use skrynia_labels::{UNCERTAIN, UNPARSED};
use skrynia_review::{findings, folders};

use super::{hits, s};
use crate::{err, Core, Res};

const SERVICE_FILES: i64 = 2000;

/// The files of a service label with the reason for each («Вміст не розібрано» and the like).
pub fn service(core: &Core, args: &Value) -> Res<Value> {
    let name = match s(args, "name") {
        "" => UNPARSED,
        n => n,
    };
    if name == UNCERTAIN {
        return Err("«Невпевнено» має свою сторінку.".into());
    }
    let con = core.reader()?;
    let lid: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE type='service' AND name=?",
            [name],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    let intro = match name {
        UNPARSED => {
            "Формат поки не розбирається: файл збережено, він бере участь у пошуку й подіях за назвою, \
             шляхом і метаданими. Коли з'явиться читач, розбереться сам."
        }
        _ => "",
    };
    let Some(lid) = lid else {
        return Ok(json!({"name": name, "intro": intro, "total": 0, "files": []}));
    };
    let hidden = findings::hidden(&con).map_err(err)?;
    let mut st = con
        .prepare(
            "SELECT f.id, fl.value FROM applied_statements fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND f.trashed_at IS NULL ORDER BY f.taken_at, f.id LIMIT ?",
        )
        .map_err(err)?;
    let rows = st
        .query_map(params![lid, SERVICE_FILES], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let mut order: Vec<String> = Vec::new();
    let mut why: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (fid, value) in rows {
        if hidden.contains(&fid) {
            continue;
        }
        let v: Value = value
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        if !why.contains_key(&fid) {
            order.push(fid.clone());
        }
        let list = why.entry(fid).or_default();
        if let Some(text) = v
            .get("чому")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        {
            list.push(text.to_owned());
        }
    }
    let mut files = hits(&con, &order)?;
    for f in &mut files {
        if let Some(w) = f["id"].as_str().and_then(|id| why.get(id)) {
            f["why"] = json!(w.join(" · "));
        }
    }
    Ok(json!({"name": name, "intro": intro, "total": order.len(), "files": files}))
}

// ---------------------------------------------------------------- «Журнал»

fn action_ua(action: &str) -> &str {
    match action {
        "vision" => "модель зору",
        "process" => "розбір",
        "trash" => "у кошик",
        "restore" => "з кошика",
        "mark" => "мітка",
        "unmark" => "зняв мітку",
        "drop" => "прибрав мітку",
        "undrop" => "повернув мітку",
        "rename" => "перейменування",
        "events-error" => "помилка перерахунку подій",
        "set-date" => "своя дата",
        "keep-all" => "лишити всі",
        "delete-label" => "видалив мітку",
        "spread" => "мітку поставила система",
        "undo" => "повернуто",
        "merge-auto" => "мітки злила система",
        "merge" => "об'єднання міток",
        "distinct" => "мітки різні",
        "part-of" => "мітка — частина іншої",
        "forget-folder" => "забув папку",
        "hide-label" => "сховав файли мітки",
        "unhide-label" => "знову показав файли мітки",
        "pause" => "звільнив комп'ютер (пауза)",
        "resume" => "рахувати далі",
        other => other,
    }
}

fn str_of<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut cur = v;
    for p in path {
        cur = &cur[*p];
    }
    cur.as_str().unwrap_or("")
}

fn count_of(v: &Value, key: &str) -> usize {
    v[key].as_array().map_or(0, Vec::len)
}

pub fn journal(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let mut st = con
        .prepare("SELECT id, at, action, entity, entity_id, data FROM journal ORDER BY id DESC LIMIT 300")
        .map_err(err)?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let out: Vec<Value> = rows
        .into_iter()
        .map(|(id, at, action, entity, entity_id, data)| {
            let raw = data.unwrap_or_default();
            let d: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let entity = entity.unwrap_or_default();
            let entity_id = entity_id.unwrap_or_default();
            let mut label = Value::Null;
            let what = match action.as_str() {
                "merge-auto" => {
                    label = json!(entity_id);
                    format!(
                        "«{}» + «{}» → «{}» — {}",
                        str_of(&d, &["src", "name"]),
                        str_of(&d, &["tgt_name"]),
                        str_of(&d, &["name"]),
                        str_of(&d, &["чому"])
                    )
                }
                "forget-folder" => format!(
                    "«{entity_id}»: прибрано місць {}, у кошик {} файлів, що лежали лише там",
                    count_of(&d, "rows"),
                    count_of(&d, "trashed")
                ),
                "spread" => {
                    label = json!(entity_id);
                    format!(
                        "«{}» на {} файлів — {}",
                        str_of(&d, &["name"]),
                        count_of(&d, "files"),
                        str_of(&d, &["чому"])
                    )
                }
                _ => raw.chars().take(300).collect(),
            };
            let undone = d.get("скасовано").filter(|u| !u.is_null());
            json!({
                "id": id,
                "at": at.chars().take(19).collect::<String>().replace('T', " "),
                "action": action_ua(&action),
                "what_of": if entity == "folder" { entity.clone() } else {
                    format!("{entity} {}", entity_id.chars().take(12).collect::<String>())
                },
                "text": what,
                "label": label,
                "undone": undone.is_some(),
                "skipped": undone.and_then(|u| u.get("пропущено")).and_then(Value::as_i64).unwrap_or(0),
                "can_undo": undone.is_none()
                    && ["spread", "trash", "merge-auto", "forget-folder"].contains(&action.as_str()),
            })
        })
        .collect();
    Ok(json!({"rows": out}))
}

// ---------------------------------------------------------------- «Папки»

pub fn folder(core: &Core, args: &Value) -> Res<Value> {
    let pre = s(args, "path").trim_matches('/').to_owned();
    let con = core.reader()?;
    let subs = folders::children(&con, &pre).map_err(err)?;
    let crumbs: Vec<Value> = if pre.is_empty() {
        Vec::new()
    } else {
        folders::crumbs(&format!("{pre}/x"))
            .into_iter()
            .map(|(name, path)| json!({"name": name, "path": path}))
            .collect()
    };
    let mut summary = Value::Null;
    let mut only_here = Vec::new();
    if !pre.is_empty() {
        let s = folders::summary(&con, &pre).map_err(err)?;
        let hidden = findings::hidden(&con).map_err(err)?;
        let sample: Vec<String> = s
            .only_here
            .iter()
            .filter(|f| !hidden.contains(*f))
            .take(24)
            .cloned()
            .collect();
        only_here = hits(&con, &sample)?;
        summary = json!({"placements": s.placements, "files": s.files, "keep": s.keep,
                         "only_here": s.only_here.len()});
    }
    Ok(json!({
        "path": pre,
        "name": pre.rsplit('/').next().unwrap_or(""),
        "crumbs": crumbs,
        "summary": summary,
        "only_here": only_here,
        "subs": subs.into_iter().map(|(name, n)| json!({
            "name": name,
            "path": if pre.is_empty() { name.clone() } else { format!("{pre}/{name}") },
            "count": n,
        })).collect::<Vec<_>>(),
    }))
}
