//! «Вміст не розібрано» (and any other service label), «Журнал» with its undo, and «Папки».

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::emptying;
use skrynia_import::trash::TRASH;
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
             WHERE fl.label_id=? AND f.here
               AND (?3 = 0 OR f.parse_state = 'error')
             ORDER BY f.taken_at, f.id LIMIT ?2",
        )
        .map_err(err)?;
    let rows = st
        .query_map(params![lid, SERVICE_FILES, i64::from(name == UNPARSED)], |r| {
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
        "events-error" => "помилка перерахунку груп файлів",
        "set-date" => "своя дата",
        "keep-all" => "зберіг дублікати",
        "not-dups" => "це не дублікати",
        "search-dups-again" => "знову шукати дублі",
        "delete-label" => "видалив мітку",
        "spread" => "мітку поставила система",
        "undo" => "повернуто",
        "merge-auto" => "мітки злила система",
        "merge" => "об'єднання міток",
        "distinct" => "мітки різні",
        "part-of" => "мітка — частина іншої",
        "forget-folder" => "забув папку",
        "hide-label" => "сховав файли мітки",
        "label-flag" => "змінив перемикач мітки",
        "unhide-label" => "знову показав файли мітки",
        "pause" => "звільнив комп'ютер (пауза)",
        "resume" => "рахувати далі",
        "add" => "додано",
        "copy-seen" => "та сама копія",
        "import-end" => "імпорт",
        // changed in the folder outside Скриня (docs/journal.md)
        "moved" => "перенесено в теці",
        "changed" => "змінено в теці",
        "missing" => "зникло з теки",
        "returned" => "повернулось у теку",
        "found" => "нове в теці",
        "bin-emptied" => "кошик очищено",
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

fn num_of(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or(0)
}

/// A size as the window writes it: «1,2 ГБ».
fn bytes_ua(n: i64) -> String {
    let (x, unit) = match n {
        n if n < 1 << 10 => return format!("{n} Б"),
        n if n < 1 << 20 => return format!("{} КБ", (n as f64 / 1024.0).round()),
        n if n < 1 << 30 => (n as f64 / f64::from(1 << 20), "МБ"),
        n => (n as f64 / f64::from(1 << 30), "ГБ"),
    };
    let x = format!("{x:.1}").replace('.', ",");
    format!("{} {unit}", x.strip_suffix(",0").unwrap_or(&x))
}

fn plural<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    match (n % 10, n % 100) {
        (1, h) if h != 11 => one,
        (2..=4, h) if !(12..=14).contains(&h) => few,
        _ => many,
    }
}

/// «Скриня стерла 3 файли, 1,2 ГБ: минуло 30 діб — лист.txt, …»
fn emptied(d: &Value) -> String {
    let files = num_of(d, "files");
    let why = if str_of(d, &["why"]) == "size" {
        format!("кошик більший за {} ГБ", num_of(d, "gb"))
    } else {
        let days = num_of(d, "days");
        format!("{} {days} {}", plural(days, "минула", "минули", "минуло"), plural(days, "доба", "доби", "діб"))
    };
    let names: Vec<&str> = d["names"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let more = files - names.len() as i64;
    format!(
        "Скриня стерла {files} {}, {}: {why} — {}{}",
        plural(files, "файл", "файли", "файлів"),
        bytes_ua(num_of(d, "bytes")),
        names.join(", "),
        if more > 0 { format!(" і ще {more}") } else { String::new() }
    )
}

fn label_name(con: &rusqlite::Connection, id: &str) -> Option<String> {
    con.query_row("SELECT name FROM labels WHERE id=?", [id], |r| r.get(0)).ok()
}

/// What a journal row is about, in words: a file by its name, a label by its name, an import by its number.
fn what_of(con: &rusqlite::Connection, entity: &str, id: &str) -> String {
    let short = || format!("{entity} {}", id.chars().take(12).collect::<String>());
    match entity {
        "folder" => "папка".into(),
        "file" => con
            .query_row(
                "SELECT rel FROM origins WHERE file_id=? ORDER BY id LIMIT 1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .map(|rel| rel.rsplit('/').next().unwrap_or(&rel).to_owned())
            .unwrap_or_else(short),
        "label" => label_name(con, id).map(|n| format!("мітка «{n}»")).unwrap_or_else(short),
        "batch" => "імпорт".into(),
        "bin" => "кошик".into(),
        _ => short(),
    }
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
                "add" => format!("лежить у {}", str_of(&d, &["to"])),
                "moved" if d["from"].is_string() => {
                    format!("{} → {}", str_of(&d, &["from"]), str_of(&d, &["to"]))
                }
                "changed" => format!("{}: інший вміст, мітки лишились", str_of(&d, &["path"])),
                "missing" => format!("{}: мітки збережено, якщо файл повернеться", str_of(&d, &["path"])),
                "returned" | "found" => str_of(&d, &["to"]).to_owned(),
                "bin-emptied" => emptied(&d),
                "copy-seen" => format!("уже є в архіві, звідки: {}", str_of(&d, &["from"])),
                "import-end" => format!(
                    "нових {}, уже були {}, помилок {}",
                    num_of(&d, "new"),
                    num_of(&d, "copies"),
                    num_of(&d, "errors")
                ),
                "mark" | "unmark" | "drop" | "undrop" if d["label"].is_string() => {
                    let id = str_of(&d, &["label"]);
                    label = json!(id);
                    let name = label_name(&con, id).unwrap_or_else(|| id.chars().take(8).collect());
                    if action == "mark" && d["sign"].as_i64() == Some(-1) {
                        format!("«{name}»: ні")
                    } else {
                        format!("«{name}»")
                    }
                }
                _ => raw.chars().take(300).collect(),
            };
            let undone = d.get("скасовано").filter(|u| !u.is_null());
            json!({
                "id": id,
                "at": at.chars().take(19).collect::<String>().replace('T', " "),
                "action": action_ua(&action),
                "what_of": what_of(&con, &entity, &entity_id),
                "raw": raw,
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

// ---------------------------------------------------------------- «Кошик» and duplicates

/// Why a copy went to the bin: `chose` of [`skrynia_store::said::Facts`].
fn dedupe_why(chose: Option<String>) -> String {
    chose
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["чому"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "у кошику".into())
}

/// Who put a file in the bin and how, from the journal: `kind` is `user` (he put it there; `how` is
/// `key`, `button` or `dups` when it was written down), `folder` (it lay only in a folder he took out of
/// the archive; `folder` names it), `old-dups` (the old version of Скриня moved it out as a duplicate)
/// or `unknown` (nothing in the journal, an older version). `at` is when, `restored` how many times he
/// took it out of the bin before.
fn trash_origin(con: &rusqlite::Connection, id: &str, old_dups: bool) -> Res<Value> {
    use rusqlite::OptionalExtension;
    let by_hand: Option<(i64, String, String)> = con
        .query_row(
            "SELECT id, at, coalesce(json_extract(data,'$.how'),'') FROM journal
             WHERE action='trash' AND entity='file' AND entity_id=? ORDER BY id DESC LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(err)?;
    let with_folder: Option<(i64, String, String)> = con
        .query_row(
            "SELECT j.id, j.at, j.entity_id FROM journal j, json_each(j.data,'$.trashed') t
             WHERE j.action='forget-folder' AND t.value=? ORDER BY j.id DESC LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(err)?;
    let restored: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM journal WHERE action='restore' AND entity='file' AND entity_id=?",
            [id],
            |r| r.get(0),
        )
        .map_err(err)?;
    let newest = |a: &Option<(i64, String, String)>| a.as_ref().map(|x| x.0).unwrap_or(-1);
    Ok(match (&by_hand, &with_folder) {
        (_, Some((_, at, folder))) if newest(&with_folder) > newest(&by_hand) => {
            json!({"kind": "folder", "folder": folder, "at": at, "restored": restored})
        }
        (Some((_, at, how)), _) => json!({"kind": "user", "how": how, "at": at, "restored": restored}),
        _ if old_dups => json!({"kind": "old-dups", "restored": restored}),
        _ => json!({"kind": "unknown", "restored": restored}),
    })
}

/// Files in the trash, newest first; `auto` keeps only the ones the archive put there as duplicates. Each says
/// how many days it has `left` (nothing: it does not leave by time), and whether it `stays`: a file that is marked as
/// deleted and lies in its own folder is not erased ([`skrynia_import::emptying`]). `rule` is his choice.
pub fn trash(core: &Core, args: &Value) -> Res<Value> {
    let auto = s(args, "source") == "auto";
    let con = core.reader()?;
    let sql = format!(
        "SELECT id, u.chose FROM files LEFT JOIN user_facts u ON u.file_id=id
         WHERE trashed_at IS NOT NULL AND gone_at IS NULL{}
         ORDER BY trashed_at DESC",
        if auto {
            " AND u.chose IS NOT NULL
              AND coalesce(json_extract(u.chose,'$.чому'),'') <> 'ти обрав інший кадр'"
        } else {
            ""
        }
    );
    let mut st = con.prepare(&sql).map_err(err)?;
    let rows = st
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let mut files = hits(&con, &ids)?;
    let left = emptying::days_left(&con).map_err(err)?.unwrap_or_default();
    let rule = emptying::Rule::read(&con).map_err(err)?;
    for (f, (id, extra)) in files.iter_mut().zip(rows) {
        f["why"] = json!(dedupe_why(extra));
        let (now, before) = skrynia_import::trash::whereabouts(&con, &id).map_err(err)?;
        f["left"] = json!(left.get(&id));
        f["stays"] = json!(!now.as_deref().is_some_and(|n| n.starts_with(&format!("{TRASH}/"))));
        f["lies"] = json!(now);
        f["was"] = json!(before);
        f["origin"] = trash_origin(&con, &id, f["why"].as_str() != Some("у кошику"))?;
    }
    Ok(json!({"auto": auto, "total": files.len(), "files": files, "folder": TRASH,
              "rule": {"days": rule.days, "gb": rule.gb}}))
}

const DUP_GROUPS: usize = 300;

/// What one member of a group of duplicates is, for the page.
struct Member {
    id: String,
    how: String,
    trashed: bool,
    why: String,
    size: i64,
    added: String,
    lies: String,
    was: Option<String>,
}

/// What tells files of a duplicate group apart, beside what a tile already has: where the date came
/// from, when the file was last changed on disk (its first origin), when it was added to the archive.
pub(crate) fn dup_facts(con: &rusqlite::Connection, f: &mut Value, id: &str) -> Res<()> {
    let (source, added, mtime): (Option<String>, Option<String>, Option<String>) = con
        .query_row(
            "SELECT f.date_source, f.added_at,
                    (SELECT o.mtime FROM origins o WHERE o.file_id=f.id ORDER BY o.mtime LIMIT 1)
             FROM files f WHERE f.id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(err)?
        .unwrap_or((None, None, None));
    f["date_from"] = json!(source);
    f["changed_at"] = json!(mtime);
    if f.get("added_at").map_or(true, Value::is_null) {
        f["added_at"] = json!(added);
    }
    Ok(())
}

fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// The duplicates page, one group per set of copies or similar shots, in three tabs: «Пропозиції»
/// (the files of the group still in the archive, which the user has not said to keep as they are),
/// «Погоджені» (groups he marked «Це навмисно»; the same group comes back to «Пропозиції» when a new
/// file joins it) and «Видалені» (groups with files in the bin, with where they lie now and where they
/// were). Newest first, in the groups and in each group. `bytes` is the room the extra files take (each
/// group less its largest file), `agreed_bytes` the part of it in «Погоджені». Nothing here asks or warns.
pub fn dups(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let agreed_sets = skrynia_import::dups::dismissed_sets(&con).map_err(err)?;
    let mut st = con
        .prepare(
            "SELECT id FROM label_details WHERE type IN ('copies','similar') ORDER BY name DESC",
        )
        .map_err(err)?;
    let groups = st
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let mut st = con
        .prepare(
            "SELECT f.id, fl.value, f.trashed_at IS NOT NULL,
                    (SELECT u.chose FROM user_facts u WHERE u.file_id=f.id), f.size, f.added_at,
                    (SELECT l.rel_path FROM locations l WHERE l.file_id=f.id ORDER BY l.volume_id LIMIT 1)
             FROM applied_statements fl JOIN files f ON f.id=fl.file_id WHERE fl.label_id=?
             AND f.gone_at IS NULL",
        )
        .map_err(err)?;
    struct Group {
        id: String,
        members: Vec<Member>,
        newest: String,
    }
    let mut all = Vec::new();
    for g in &groups {
        let rows = st
            .query_map([g], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, bool>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        let mut seen = std::collections::HashSet::new();
        let mut members = Vec::new();
        for (id, value, trashed, extra, size, added, rel) in rows {
            if !seen.insert(id.clone()) {
                continue;
            }
            let how = value
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .and_then(|v| v["як"].as_str().map(str::to_owned))
                .unwrap_or_default();
            let was = if trashed {
                skrynia_import::trash::whereabouts(&con, &id)
                    .map_err(err)?
                    .1
            } else {
                None
            };
            members.push(Member {
                how: match how.as_str() {
                    "копія" => "та сама картинка",
                    "версія" => "можлива версія",
                    "серія" => "кадр поруч у часі",
                    _ => "",
                }
                .into(),
                why: if trashed { dedupe_why(extra) } else { String::new() },
                id,
                trashed,
                size,
                added,
                lies: rel.unwrap_or_default().replace('\\', "/"),
                was,
            });
        }
        members.sort_by(|a, b| b.added.cmp(&a.added).then_with(|| a.id.cmp(&b.id)));
        let newest = members.first().map(|m| m.added.clone()).unwrap_or_default();
        all.push(Group {
            id: g.clone(),
            members,
            newest,
        });
    }
    all.sort_by(|a, b| b.newest.cmp(&a.newest).then_with(|| a.id.cmp(&b.id)));

    // how sure the archive is about each group it would propose: a group below the threshold is not
    // shown (and takes no room in the figures); the surest groups come first
    let model = skrynia_import::dupmodel::Model::load(&con).map_err(err)?;
    let (mut bytes, mut agreed_bytes, mut bin_bytes) = (0i64, 0i64, 0i64);
    // the same room said apart for real duplicates (the same pixels) and for similar files
    let (mut same_bytes, mut similar_bytes) = (0i64, 0i64);
    let (mut proposed, mut agreed, mut deleted) = (Vec::new(), Vec::new(), Vec::new());
    let (mut n_proposed, mut n_agreed) = (0usize, 0usize);
    for g in &all {
        let active: Vec<&Member> = g.members.iter().filter(|m| !m.trashed).collect();
        let ids: std::collections::HashSet<String> =
            active.iter().map(|m| m.id.clone()).collect();
        let is_agreed = active.len() >= 2 && agreed_sets.iter().any(|set| ids.is_subset(set));
        // the same pixels in every file: nothing for the model to doubt. Still not «Дублікати»: those are
        // the same bytes, and the same bytes are one record here (shown as `places` below), so a group of
        // records is at most «Схожі», with what differs said (docs/decisions.md, «Дублікати are the same
        // bytes»): a GIF and a PNG of one of its frames have the same pixels and are two files.
        let same_picture = active.iter().all(|m| m.how == "та сама картинка");
        let exact = false;
        let score = if active.len() >= 2 && !is_agreed && !same_picture {
            let list: Vec<String> = active.iter().map(|m| m.id.clone()).collect();
            let infos = skrynia_import::dupmodel::infos(&con, &list).map_err(err)?;
            skrynia_import::dupmodel::group_score(&model, &infos, &list)
        } else {
            1.0
        };
        let shown = active.len() >= 2 && (is_agreed || score >= skrynia_import::dupmodel::THRESHOLD);
        let extra = active.iter().map(|m| m.size).sum::<i64>()
            - active.iter().map(|m| m.size).max().unwrap_or(0);
        if shown {
            bytes += extra;
            if exact {
                same_bytes += extra;
            } else {
                similar_bytes += extra;
            }
            if is_agreed {
                agreed_bytes += extra;
            }
        }
        let gone = g.members.iter().filter(|m| m.trashed).count();
        bin_bytes += g.members.iter().filter(|m| m.trashed).map(|m| m.size).sum::<i64>();
        let render = |only_active: bool| -> Res<Value> {
            let chosen: Vec<&Member> = g
                .members
                .iter()
                .filter(|m| !only_active || !m.trashed)
                .collect();
            let ids: Vec<String> = chosen.iter().map(|m| m.id.clone()).collect();
            let mut files = hits(&con, &ids)?;
            for (f, m) in files.iter_mut().zip(&chosen) {
                f["how"] = json!(m.how);
                f["trashed"] = json!(m.trashed);
                f["size"] = json!(m.size);
                f["added_at"] = json!(m.added);
                f["lies"] = json!(m.lies);
                dup_facts(&con, f, &m.id)?;
                if m.trashed {
                    f["why"] = json!(m.why);
                    f["was"] = json!(m.was);
                }
            }
            let folders: std::collections::HashSet<&str> =
                active.iter().map(|m| folder_of(&m.lies)).collect();
            Ok(json!({
                "group": g.id,
                "files": files,
                "extra_bytes": extra.max(0),
                "one_folder": active.len() >= 2 && folders.len() == 1,
                "exact": exact,
                "same_picture": same_picture,
                "sure": (score * 100.0).round() / 100.0,
            }))
        };
        if shown {
            if is_agreed {
                n_agreed += 1;
                if agreed.len() < DUP_GROUPS {
                    agreed.push(render(true)?);
                }
            } else {
                n_proposed += 1;
                proposed.push((score, render(true)?));
            }
        }
        if gone > 0 && deleted.len() < DUP_GROUPS {
            deleted.push(render(false)?);
        }
    }
    // surest first; `all` is newest first, and the sort keeps that order among equal scores
    proposed.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let proposed: Vec<Value> = proposed
        .into_iter()
        .take(DUP_GROUPS)
        .map(|(_, v)| v)
        .collect();
    let totals = json!({
        "proposed": n_proposed,
        "agreed": n_agreed,
        "deleted": all.iter().filter(|g| g.members.iter().any(|m| m.trashed)).count(),
    });
    // the same file added in several folders: kept once, shown in each (browse::folder); listed here so
    // the user sees where it was added
    let (vid, _) = skrynia_import::import::volume_path(&con, None).map_err(err)?;
    let mut by_file: Vec<(String, String, Vec<String>)> = Vec::new();
    for c in skrynia_import::import::copy_places(&con, vid).map_err(err)? {
        match by_file.iter_mut().find(|(id, _, _)| *id == c.file_id) {
            Some((_, _, v)) => v.push(c.place),
            None => by_file.push((c.file_id, c.kept, vec![c.place])),
        }
    }
    let exact: Vec<String> = by_file.iter().map(|(id, _, _)| id.clone()).collect();
    let mut places = Vec::new();
    for (mut f, (id, kept, also)) in hits(&con, &exact)?.into_iter().zip(&by_file) {
        dup_facts(&con, &mut f, id)?;
        places.push(json!({"file": f, "kept": kept, "places": also}));
    }
    // a file added from several folders that lands in one place anyway (files laid out by date): the
    // folders it came from, said by their names
    let mut st = con
        .prepare(
            "SELECT f.id FROM files f JOIN origins o ON o.file_id=f.id WHERE f.here
             GROUP BY f.id HAVING COUNT(DISTINCT o.path) > 1 ORDER BY COUNT(o.id) DESC LIMIT 300",
        )
        .map_err(err)?;
    let more: Vec<String> = st
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?
        .into_iter()
        .filter(|id| !exact.contains(id))
        .collect();
    for (mut f, id) in hits(&con, &more)?.into_iter().zip(&more) {
        dup_facts(&con, &mut f, id)?;
        let mut st = con
            .prepare("SELECT path FROM origins WHERE file_id=? ORDER BY mtime, id")
            .map_err(err)?;
        let mut from: Vec<String> = Vec::new();
        for p in st
            .query_map([id], |r| r.get::<_, String>(0))
            .map_err(err)?
            .flatten()
        {
            let dir = std::path::Path::new(&p)
                .parent()
                .and_then(|d| d.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !from.contains(&dir) {
                from.push(dir);
            }
        }
        let kept: Option<String> = con
            .query_row(
                "SELECT rel_path FROM locations WHERE file_id=? ORDER BY volume_id LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        places.push(json!({"file": f, "kept": kept, "places": [], "from": from}));
    }
    Ok(json!({
        "totals": totals,
        "proposed": proposed,
        "agreed": agreed,
        "deleted": deleted,
        "bytes": bytes,
        "agreed_bytes": agreed_bytes,
        "bin_bytes": bin_bytes,
        "same_bytes": same_bytes,
        "similar_bytes": similar_bytes,
        "places": places,
    }))
}
