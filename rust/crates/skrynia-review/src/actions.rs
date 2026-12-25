//! The user's own actions on files and labels (Python: the action methods of `web.App`).
//!
//! Each runs inside one writer job at user priority. A mark the user sets is solid: the archive never
//! overwrites it. Work these actions make for the archive (regrouping events, rechecking suggestions)
//! only goes to the background queue.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_store::labels::{assign, label_id, Assign, Scope};

use crate::decisions::Capture;
use crate::{
    file_extra, file_ids, log, recheck_later, refuse, regroup_later, reindex,
    set_label_extra, uncertain, visible_label, weight, Error, Result, SENSITIVE,
};

/// `[[Назва|Аліас]]` or a plain name → (name, alias) (`label_links_text.parse`).
pub fn parse_link(text: &str) -> Result<(String, Option<String>)> {
    let mut t = text.trim();
    if t.starts_with("[[") || t.ends_with("]]") {
        if !(t.starts_with("[[") && t.ends_with("]]") && t.len() >= 4) {
            return refuse("Незавершене посилання на мітку.");
        }
        t = &t[2..t.len() - 2];
    }
    let parts: Vec<&str> = t.split('|').map(str::trim).collect();
    let bad =
        |p: &&str| p.is_empty() || p.chars().count() > 80 || p.contains(['[', ']', '\r', '\n']);
    if parts.len() > 2 || parts.iter().any(bad) {
        return refuse("Введи назву або посилання у вигляді [[Назва|Аліас]].");
    }
    Ok((parts[0].to_owned(), parts.get(1).map(|s| (*s).to_owned())))
}

/// A label name is a short phrase, not a file path that slipped into the field (`web.valid_name`).
pub fn valid_name(name: &str) -> bool {
    if name.chars().count() > 80 || name.matches('/').count() >= 2 || name.contains('\\') {
        return false;
    }
    let lower = name.to_lowercase();
    ![
        ".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".pdf", ".doc", ".docx", ".xls",
        ".xlsx", ".mp4", ".mov", ".txt",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// A label by its name or alias (`web.find_label`): the user's own kinds only, `typ` first.
pub fn find_label(con: &Connection, text: &str, typ: &str) -> Result<Option<String>> {
    let (name, _) = parse_link(text)?;
    let found: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1)
             AND type IN ('event','tag','collection','entity')
             ORDER BY CASE type WHEN ? THEN 0 ELSE 1 END, parent_id LIMIT 1",
            params![name, typ],
            |r| r.get(0),
        )
        .optional()?;
    if found.is_some() {
        return Ok(found);
    }
    let mut st = con.prepare(
        "SELECT a.label_id FROM label_aliases a JOIN labels l ON l.id=a.label_id
         WHERE a.user_id=1 AND a.folded=? AND (l.level='shared' OR l.author IS NULL OR l.author=1) LIMIT 2",
    )?;
    let ids: Vec<String> = st
        .query_map([caseless_fold(&name)], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if ids.len() > 1 {
        return refuse("Цей аліас мають кілька міток. Введи основну назву.");
    }
    Ok(ids.into_iter().next())
}

/// The label a mark by name goes to. When several labels share the name (the page «Мітки з однаковою
/// назвою» lists them until the user merges or keeps them), the one these files already carry wins: a
/// label of the archive, its question or its proposal on them. Otherwise [`find_label`] decides. Without
/// this a label put on many files by name could land on a twin while the archive's question about the
/// other one stayed on the files (the user, 2026-12-14).
pub fn pick_label(con: &Connection, text: &str, typ: &str, fids: &[String]) -> Result<Option<String>> {
    let (name, _) = parse_link(text)?;
    let first = find_label(con, text, typ)?;
    let twins: Vec<String> = {
        let mut st = con.prepare(
            "SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1)
             AND type IN ('event','tag','collection','entity')",
        )?;
        let rows = st
            .query_map([&name], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    if twins.len() < 2 || fids.is_empty() {
        return Ok(first);
    }
    let unsure = uncertain(con)?;
    let mut best: Option<(i64, String)> = None;
    for lid in &twins {
        let mut n = 0i64;
        for fid in fids {
            let carries: bool = con.query_row(
                "SELECT EXISTS(SELECT 1 FROM file_labels WHERE file_id=?1 AND label_id=?2 AND value>0)
                     OR EXISTS(SELECT 1 FROM file_labels WHERE file_id=?1 AND label_id=?3
                               AND json_extract(properties,'$.мітка')=?2)
                     OR EXISTS(SELECT 1 FROM label_suggestions WHERE file_id=?1 AND label_id=?2 AND sign>0)",
                params![fid, lid, unsure],
                |r| r.get(0),
            )?;
            n += carries as i64;
        }
        let better = match &best {
            None => true,
            Some((m, b)) => n > *m || (n == *m && Some(lid) == first.as_ref() && Some(b) != first.as_ref()),
        };
        if better {
            best = Some((n, lid.clone()));
        }
    }
    Ok(match best {
        Some((n, lid)) if n > 0 => Some(lid),
        _ => first,
    })
}

/// Python's `str.casefold` for the alias lookup (the store keeps aliases folded this way).
fn caseless_fold(s: &str) -> String {
    caseless::default_case_fold_str(s)
}

/// Which label a mark goes to: one by id, or a name (created as the user's tag when new).
pub enum Target<'a> {
    Id(&'a str),
    Name(&'a str),
}

/// The user's mark on files: «так» (`sign` 1) or «точно ні» (−1) (`web.mark`). `review_old` answers the
/// archive's proposal (recorded as «confirm»). Returns the label.
pub fn mark(
    con: &Connection,
    session: Option<&str>,
    files: &[String],
    target: Target,
    typ: &str,
    sign: i32,
    review_old: bool,
) -> Result<String> {
    let fids = file_ids(files);
    if fids.is_empty() {
        return refuse("Не вибрано жодного файлу.");
    }
    let sign = if sign < 0 { -1 } else { 1 };
    let typ = if ["tag", "entity", "event", "collection"].contains(&typ) {
        typ
    } else {
        "tag"
    };
    let mut alias = None;
    let lid = match target {
        Target::Name(text) => {
            let (name, a) = parse_link(text)?;
            if !valid_name(&name) {
                return refuse("Назва мітки — коротка фраза, не шлях до файлу.");
            }
            alias = a;
            match pick_label(con, text, typ, &fids)? {
                Some(id) => id,
                None => label_id(con, typ, &name, None, None, Some(1), Scope::Own)?,
            }
        }
        Target::Id(id) => id.to_owned(),
    };
    let Some(lab) = visible_label(con, &lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    if let Some(a) = alias {
        skrynia_store::upgrade::add_alias(con, &lid, &a, 1)?;
    }
    let mut capture = Capture::new(con, session)?;
    let w = weight(con, &lid)?;
    let unsure = uncertain(con)?;
    let sensitive = lab.kind == "service" && lab.name == SENSITIVE;
    for fid in &fids {
        let action = capture.record(
            if sign == -1 {
                "reject"
            } else if review_old {
                "confirm"
            } else {
                "set"
            },
            std::slice::from_ref(fid),
            std::slice::from_ref(&lid),
            json!({"sign": sign}),
            Some("membership"),
        )?;
        if sensitive {
            let mut fx = file_extra(con, fid)?;
            fx.insert("sensitive_user".into(), json!(sign == 1));
            con.execute(
                "UPDATE files SET sensitive=?, extra=? WHERE id=?",
                params![sign == 1, skrynia_store::dumps(&Value::Object(fx)), fid],
            )?;
        }
        assign(
            con,
            fid,
            &lid,
            "user",
            &Assign {
                sign,
                confidence: w,
                statement_source: Some(if action == "confirm" {
                    "confirmed"
                } else {
                    "set"
                }),
                attribution: Some("user"),
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=? WHERE file_id=? AND label_id=? AND source='user'",
            params![sign, fid, lid],
        )?;
        log(
            con,
            "mark",
            "file",
            fid,
            json!({"label": lid, "sign": sign}),
        )?;
        answered(con, fid, &lid, &unsure)?;
        if sign == -1 {
            con.execute(
                "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='model'
                 AND model IN ('suggest','clip-suggest')",
                params![fid, lid],
            )?;
        }
        if sensitive {
            con.execute(
                "DELETE FROM label_statements WHERE file_id=? AND source='model' AND model='secrets' AND label_id=?",
                params![fid, unsure],
            )?;
        }
        reindex(con, fid)?;
    }
    crate::derive::derive(con, Some(&fids))?;
    if lab.kind == "event" {
        regroup_later(con)?;
    }
    recheck_later(con, Some(&lid))?;
    Ok(lid)
}

/// The user answered about `lid` on `fid`: whatever the archive still asks or proposes about it there is
/// gone at once — its question («Невпевнено» about this label), its proposal on «Знахідки» and its
/// suggestion. The archive's own guesses (labels it applied itself) stay in its layer under the answer.
fn answered(con: &Connection, fid: &str, lid: &str, unsure: &str) -> Result<()> {
    con.execute(
        "DELETE FROM file_labels WHERE file_id=? AND label_id=? AND provenance='model'
         AND json_extract(properties,'$.мітка')=?",
        params![fid, unsure, lid],
    )?;
    con.execute(
        "DELETE FROM file_labels WHERE file_id=? AND label_id=? AND provenance='model' AND source='proposal'",
        params![fid, lid],
    )?;
    con.execute(
        "DELETE FROM label_suggestions WHERE file_id=? AND label_id=?",
        params![fid, lid],
    )?;
    Ok(())
}

/// Take back the user's own mark: the decision is the archive's again (`web.unmark`).
pub fn unmark(con: &Connection, session: Option<&str>, files: &[String], lid: &str) -> Result<()> {
    let fids = file_ids(files);
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let mut capture = Capture::new(con, session)?;
    let lid = lab.id.clone();
    for fid in &fids {
        capture.record(
            "remove",
            std::slice::from_ref(fid),
            std::slice::from_ref(&lid),
            json!({}),
            None,
        )?;
        con.execute(
            "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='user'",
            params![fid, lid],
        )?;
        log(con, "unmark", "file", fid, json!({"label": lid}))?;
        reindex(con, fid)?;
    }
    crate::derive::derive(con, Some(&fids))?;
    if lab.kind == "event" {
        regroup_later(con)?;
    }
    recheck_later(con, Some(&lid))?;
    Ok(())
}

/// What [`drop`] did, for its «Повернути».
#[derive(Debug, Clone, PartialEq)]
pub struct Dropped {
    pub label: String,
    /// The user's own «так» was there before.
    pub was: bool,
}

/// «Тут не треба»: the label off the files; the archive remembers it and does not put it back
/// (`web.drop`).
pub fn drop(
    con: &Connection,
    session: Option<&str>,
    files: &[String],
    target: Target,
) -> Result<Dropped> {
    let fids = file_ids(files);
    let lid = match target {
        Target::Id(id) => Some(id.to_owned()),
        Target::Name(n) => find_label(con, n, "tag")?,
    };
    let Some(lab) = (match lid {
        Some(l) if !fids.is_empty() => visible_label(con, &l)?,
        _ => None,
    }) else {
        return refuse("Такої мітки на цих файлах немає.");
    };
    let lid = lab.id.clone();
    let mut capture = Capture::new(con, session)?;
    let w = weight(con, &lid)?;
    let mut was = false;
    for fid in &fids {
        capture.record(
            "reject",
            std::slice::from_ref(fid),
            std::slice::from_ref(&lid),
            json!({}),
            Some("membership"),
        )?;
        let prev: Option<i64> = con
            .query_row(
                "SELECT sign FROM applied_statements WHERE file_id=? AND label_id=? AND source='user'",
                params![fid, lid],
                |r| r.get(0),
            )
            .optional()?;
        was = prev == Some(1);
        if ["tag", "entity", "collection"].contains(&lab.kind.as_str()) {
            con.execute(
                "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source<>'user'",
                params![fid, lid],
            )?;
        }
        assign(
            con,
            fid,
            &lid,
            "user",
            &Assign {
                sign: -1,
                confidence: w,
                statement_source: Some("set"),
                attribution: Some("user"),
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=-1 WHERE file_id=? AND label_id=? AND source='user'",
            params![fid, lid],
        )?;
        for why in [
            format!("suggest:{lid}"),
            format!("events:{lid}"),
            format!("user:{lid}"),
        ] {
            skrynia_store::labels::clear_uncertain(con, fid, &why)?;
        }
        reindex(con, fid)?;
        log(
            con,
            "drop",
            "file",
            fid,
            json!({"label": lid, "name": lab.name, "was": was as i64}),
        )?;
    }
    crate::derive::derive(con, Some(&fids))?;
    recheck_later(con, Some(&lid))?;
    if lab.kind == "event" {
        regroup_later(con)?;
    }
    Ok(Dropped { label: lid, was })
}

/// «Повернути» after [`drop`]: the label is on the file again as it was (`web.undrop`).
pub fn undrop(
    con: &Connection,
    session: Option<&str>,
    fid: &str,
    lid: &str,
    was: bool,
) -> Result<()> {
    if !crate::is_file_id(fid) || visible_label(con, lid)?.is_none() {
        return refuse("Немає що повертати.");
    }
    let mut prior: Option<Value> = None;
    if was {
        let row: Option<String> = con
            .query_row(
                "SELECT evidence FROM decisions d WHERE action='reject'
                 AND EXISTS (SELECT 1 FROM json_each(d.files) WHERE value=?)
                 AND EXISTS (SELECT 1 FROM json_each(d.label_uuids) WHERE value=?)
                 ORDER BY id DESC LIMIT 1",
                params![fid, lid],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(ev) = row.and_then(|r| serde_json::from_str::<Value>(&r).ok()) {
            prior = ev["files"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|item| item["before"].as_array().cloned().unwrap_or_default())
                .find(|e| e["source"] == "user" && e["sign"] == 1);
        }
    }
    let fid = fid.to_owned();
    let lid = lid.to_owned();
    Capture::new(con, session)?.record(
        if was { "set" } else { "remove" },
        std::slice::from_ref(&fid),
        std::slice::from_ref(&lid),
        json!({"undo": "reject"}),
        None,
    )?;
    if was {
        let confidence = match prior.as_ref().and_then(|p| p["confidence"].as_f64()) {
            Some(c) => c,
            None => weight(con, &lid)?,
        };
        let source = prior
            .as_ref()
            .and_then(|p| p["statement_source"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "set".into());
        let attribution = prior
            .as_ref()
            .and_then(|p| p["attribution"].as_str().map(str::to_owned))
            .unwrap_or_else(|| "historical".into());
        assign(
            con,
            &fid,
            &lid,
            "user",
            &Assign {
                confidence,
                statement_source: Some(&source),
                attribution: Some(&attribution),
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'",
            params![fid, lid],
        )?;
    } else {
        con.execute(
            "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='user'",
            params![fid, lid],
        )?;
    }
    reindex(con, &fid)?;
    log(con, "undrop", "file", &fid, json!({"label": lid}))?;
    crate::derive::derive(con, Some(std::slice::from_ref(&fid)))?;
    recheck_later(con, Some(&lid))?;
    regroup_later(con)?;
    Ok(())
}

/// Files into the bin or back (`web.trash`). Nothing is deleted here: the bin empties itself later
/// (`skrynia_import::emptying`).
/// A file in the bin moves into the hidden `.trash` folder of the space and back to where it lay when
/// restored; if the action fails, every file that moved goes back. A file brought back is kept (no
/// longer offered as a duplicate to remove). A file the user puts in the bin from a group of duplicates
/// stays in that group (marked «ти обрав інший кадр»), so the group shows it under «Видалені».
pub fn trash(con: &Connection, files: &[String], restore: bool) -> Result<usize> {
    trash_how(con, files, restore, "")
}

/// What he is told when the bytes of a file are gone.
const NOT_THERE: &str = "Цього файлу вже немає: його стерто з кошика або з теки.";

/// [`trash`] that also writes in the journal how the user did it (`key` for the Delete key, `button`
/// for «У кошик», `dups` from a group of duplicates), so the bin can tell him later who put a file
/// there and how.
pub fn trash_how(con: &Connection, files: &[String], restore: bool, how: &str) -> Result<usize> {
    let mut moved = skrynia_import::trash::Moved::new();
    let r = trash_moving(con, files, restore, how, &mut moved);
    if r.is_err() {
        moved.undo();
    }
    r
}

fn trash_moving(
    con: &Connection,
    files: &[String],
    restore: bool,
    how: &str,
    moved: &mut skrynia_import::trash::Moved,
) -> Result<usize> {
    let fids = file_ids(files);
    let now = skrynia_store::now();
    let mut gone = 0;
    for fid in &fids {
        let was: Option<(Option<String>, bool)> = con
            .query_row("SELECT trashed_at, json_extract(extra,'$.gone') IS NOT NULL FROM files WHERE id=?", [fid], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?;
        let Some((was, lost)) = was else { continue };
        if lost {
            // erased from the bin, or missing from the folder: there is nothing to move
            gone += 1;
            continue;
        }
        if restore {
            if was.is_some() {
                skrynia_import::trash::take_out(con, fid, moved)?;
            }
            con.execute("UPDATE files SET trashed_at=NULL WHERE id=?", [fid])?;
            skrynia_import::dups::keep_flag(con, fid)?;
            // its links come back with it (docs/decisions.md, «Links when the file itself goes to the bin»)
            if was.is_some() && !skrynia_import::places::links_of(con, fid)?.is_empty() {
                let (vid, root) = skrynia_import::import::volume_path(con, None)?;
                skrynia_import::places::show_links(con, vid, &root, fid)?;
            }
        } else {
            if was.is_none() {
                skrynia_import::trash::put_in(con, fid, moved)?;
                in_group_by_choice(con, fid, &now)?;
                // its links go with it; the window asks first, file by file
                if !skrynia_import::places::links_of(con, fid)?.is_empty() {
                    let (_, root) = skrynia_import::import::volume_path(con, None)?;
                    skrynia_import::places::hide_links(con, &root, fid)?;
                }
            }
            con.execute(
                "UPDATE files SET trashed_at=coalesce(trashed_at, ?) WHERE id=?",
                params![now, fid],
            )?;
        }
        log(
            con,
            if restore { "restore" } else { "trash" },
            "file",
            fid,
            if how.is_empty() {
                json!({})
            } else {
                json!({ "how": how })
            },
        )?;
    }
    if gone > 0 && gone == fids.len() {
        return refuse(NOT_THERE);
    }
    if !fids.is_empty() {
        regroup_later(con)?;
    }
    Ok(fids.len() - gone)
}

/// A member of a group of duplicates the user puts in the bin himself stays in the group, as one he
/// chose against (the same mark the Python app gives it).
fn in_group_by_choice(con: &Connection, fid: &str, now: &str) -> Result<()> {
    let grouped = con
        .query_row(
            "SELECT 1 FROM label_statements s JOIN label_details d ON d.id=s.label_id
             WHERE s.file_id=? AND d.type IN ('copies','similar') LIMIT 1",
            [fid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if grouped {
        let mut ex = file_extra(con, fid)?;
        if !ex.contains_key("dedupe") {
            ex.insert(
                "dedupe".into(),
                json!({"чому": "ти обрав інший кадр", "коли": now}),
            );
            con.execute(
                "UPDATE files SET extra=? WHERE id=?",
                params![skrynia_store::dumps(&Value::Object(ex)), fid],
            )?;
        }
    }
    Ok(())
}

/// The user's date of a file, above EXIF and the name (`web.set_date`): `use_` is `exif`, `filename`
/// (the date read from there), `custom` (`raw`) or `clear`. The file is read again in the background.
pub fn set_date(con: &Connection, fid: &str, use_: &str, raw: &str) -> Result<Option<String>> {
    if !crate::is_file_id(fid) {
        return refuse("Немає такого файлу.");
    }
    let mut ex = file_extra(con, fid)?;
    if use_ == "clear" {
        ex.shift_remove("date_user");
    } else {
        let value = if use_ == "exif" || use_ == "filename" {
            ex.get(&format!("date_{use_}"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        } else {
            raw.trim().to_owned()
        };
        let Some(date) = iso_date(&value) else {
            return refuse("Дата має бути у вигляді 2024-05-31 або 2024-05-31T14:30.");
        };
        ex.insert("date_user".into(), json!(date));
        con.execute(
            "UPDATE files SET taken_at=?, date_source='user' WHERE id=?",
            params![date, fid],
        )?;
    }
    let date = ex
        .get("date_user")
        .and_then(Value::as_str)
        .map(str::to_owned);
    con.execute(
        "UPDATE files SET extra=? WHERE id=?",
        params![skrynia_store::dumps(&Value::Object(ex)), fid],
    )?;
    log(con, "set-date", "file", fid, json!({"date": date}))?;
    skrynia_store::queue::enqueue(con, "parse", fid, None, 5)?;
    Ok(date)
}

/// Python's `datetime.fromisoformat(v).isoformat()` for the forms a person types.
pub fn iso_date(v: &str) -> Option<String> {
    use chrono::{NaiveDate, NaiveDateTime};
    let v = v.trim().replace(' ', "T");
    for f in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(&v, f) {
            return Some(t.format("%Y-%m-%dT%H:%M:%S").to_string());
        }
    }
    NaiveDate::parse_from_str(&v, "%Y-%m-%d")
        .ok()
        .map(|d| d.format("%Y-%m-%dT00:00:00").to_string())
}

/// A new name for a label (`web.rename`): a shared label gets the user's own name for it; a
/// `[[Назва|Аліас]]` also adds the alias.
pub fn rename(con: &Connection, session: Option<&str>, lid: &str, text: &str) -> Result<()> {
    let (name, alias) = parse_link(text)?;
    let name: String = name.chars().take(200).collect();
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let taken: bool = con
        .query_row(
            "SELECT 1 FROM label_details WHERE type=? AND CAST(parent_id AS TEXT)=? AND name=? AND id<>?",
            params![lab.kind, lab.parent, name, lid],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if taken {
        return refuse("Мітка з такою назвою вже є. Щоб злити їх, скористайся «Об'єднати».");
    }
    if let Some(a) = alias {
        skrynia_store::upgrade::add_alias(con, lid, &a, 1)?;
        if lab.name == name {
            return Ok(());
        }
    }
    Capture::new(con, session)?.record(
        "rename",
        &[],
        &[lid.to_owned()],
        json!({"name": name}),
        None,
    )?;
    if lab.level == "shared" {
        skrynia_store::labels::set_personal_name(con, lid, 1, &name)?;
    } else {
        let mut ex = lab.extra;
        ex.insert("renamed".into(), json!(true));
        con.execute(
            "UPDATE label_details SET name=?, extra=? WHERE id=?",
            params![name, skrynia_store::dumps(&Value::Object(ex)), lid],
        )?;
    }
    log(con, "rename", "label", lid, json!({"name": name}))?;
    Ok(())
}

/// Hide the files of a label everywhere until the user shows them again (or show them). Returns hidden.
pub fn toggle_hidden(con: &Connection, lid: &str) -> Result<bool> {
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let mut ex = lab.extra;
    let hidden = ex.get("hidden").is_some_and(crate::actions::truthy);
    if hidden {
        ex.shift_remove("hidden");
    } else {
        ex.insert("hidden".into(), json!(1));
    }
    set_label_extra(con, lid, &ex)?;
    log(con, "hide-label", "label", lid, json!({"hidden": !hidden}))?;
    Ok(!hidden)
}

/// Set a label's «Чутливе» (`sensitive`) or «18+» (`nsfw`) on or off. Returns the new state.
pub fn set_flag(con: &Connection, lid: &str, flag: &str, on: bool) -> Result<bool> {
    if !["sensitive", "nsfw"].contains(&flag) {
        return refuse("Такого перемикача мітки немає.");
    }
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let mut ex = lab.extra;
    if on {
        ex.insert(flag.into(), json!(1));
    } else {
        ex.shift_remove(flag);
    }
    set_label_extra(con, lid, &ex)?;
    log(
        con,
        "label-flag",
        "label",
        lid,
        json!({"flag": flag, "on": on}),
    )?;
    Ok(on)
}

pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Make an automatic label the user's own: all its files get his tag with the same name (`web.adopt`).
pub fn adopt(con: &Connection, session: Option<&str>, lid: &str) -> Result<String> {
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    let existing: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE type='tag' AND parent_id=0 AND name=?",
            [&lab.name],
            |r| r.get(0),
        )
        .optional()?;
    let new = match existing {
        Some(id) => id,
        None => label_id(con, "tag", &lab.name, None, None, Some(1), Scope::Own)?,
    };
    let fids: Vec<String> = con
        .prepare("SELECT DISTINCT file_id FROM applied_statements WHERE label_id=? AND sign=1")?
        .query_map([lid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut capture = Capture::new(con, session)?;
    for fid in &fids {
        capture.record(
            "set",
            std::slice::from_ref(fid),
            std::slice::from_ref(&new),
            json!({"adopted_from": lid}),
            None,
        )?;
        let w = weight(con, &new)?;
        assign(
            con,
            fid,
            &new,
            "user",
            &Assign {
                confidence: w,
                statement_source: Some("set"),
                attribution: Some("user"),
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'",
            params![fid, new],
        )?;
        reindex(con, fid)?;
    }
    log(
        con,
        "adopt",
        "label",
        &new,
        json!({"from": lid, "files": fids.len()}),
    )?;
    recheck_later(con, Some(&new))?;
    Ok(new)
}

/// «Так, проєкт» / «Ні, просто папка» on a folder found as a project (`structure.confirm`,
/// `structure.not_project`).
pub fn project(con: &Connection, session: Option<&str>, lid: &str, yes: bool) -> Result<()> {
    let Some(lab) = visible_label(con, lid)? else {
        return refuse("Такої мітки вже немає.");
    };
    Capture::new(con, session)?.record(
        if yes { "confirm" } else { "reject" },
        &[],
        &[lid.to_owned()],
        json!({}),
        Some("project"),
    )?;
    let mut ex = lab.extra;
    if yes {
        ex.insert("sure".into(), json!(true));
        set_label_extra(con, lid, &ex)?;
        con.execute(
            "UPDATE label_statements SET confidence=1.0 WHERE label_id=? AND model='project'",
            [lid],
        )?;
        log(con, "project", "label", lid, json!({"так": true}))?;
    } else {
        let root = ex.get("project_root").cloned();
        if let Some(Value::String(r)) = &root {
            let mut no: Vec<String> = crate::meta(con, "not_projects")?
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            if !no.contains(r) {
                no.push(r.clone());
            }
            no.sort();
            crate::set_meta(con, "not_projects", &json!(no))?;
            // its files were kept out of the grouping as a project's: they are read again as ordinary ones
            let files: Vec<String> = con
                .prepare("SELECT id FROM files WHERE json_extract(extra,'$.project')=? AND trashed_at IS NULL")?
                .query_map([r], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for f in files {
                skrynia_store::queue::enqueue(con, "parse", &f, None, 40)?;
            }
        }
        con.execute("DELETE FROM label_statements WHERE label_id=?", [lid])?;
        con.execute("DELETE FROM label_details WHERE id=?", [lid])?;
        log(con, "not-project", "label", lid, json!({"папка": root}))?;
    }
    Ok(())
}

/// «Лишити всі» in a group of copies: none of them is offered for removal any more.
pub fn keep_all(con: &Connection, group: &str) -> Result<()> {
    skrynia_import::dups::keep_all(con, group)?;
    log(con, "keep-all", "label", group, json!({}))?;
    Ok(())
}

/// Undo one journal entry (`web.undo`): what the user changed after it is left as it is. Returns how
/// many files were skipped for that reason.
pub fn undo(con: &Connection, session: Option<&str>, jid: i64) -> Result<i64> {
    let row: Option<(String, String, String, String)> = con
        .query_row(
            "SELECT action, entity_id, data, at FROM journal WHERE id=?",
            [jid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((action, entity, data, at)) = row else {
        return refuse("Такого запису в журналі немає.");
    };
    let mut d = crate::object(Some(data));
    if d.contains_key("скасовано") {
        return refuse("Цю дію вже повернуто.");
    }
    let mut skipped = 0i64;
    match action.as_str() {
        "spread" => {
            let lid = entity.clone();
            if visible_label(con, &lid)?.is_none() {
                return refuse("Цієї мітки вже немає.");
            }
            let mut capture = Capture::new(con, session)?;
            let files: Vec<String> = d
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            for f in files {
                let later = con
                    .query_row(
                        "SELECT 1 FROM applied_statements WHERE file_id=? AND label_id=? AND source='user' AND updated_at > ?",
                        params![f, lid, at],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                if later {
                    skipped += 1;
                    continue;
                }
                capture.record(
                    "reject",
                    std::slice::from_ref(&f),
                    std::slice::from_ref(&lid),
                    json!({"journal": jid}),
                    None,
                )?;
                con.execute(
                    "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND model='spread'",
                    params![f, lid],
                )?;
                let w = weight(con, &lid)?;
                assign(
                    con,
                    &f,
                    &lid,
                    "user",
                    &Assign {
                        sign: -1,
                        confidence: w,
                        statement_source: Some("set"),
                        attribution: Some("user"),
                        ..Default::default()
                    },
                )?;
                con.execute(
                    "UPDATE label_statements SET solid=1, sign=-1 WHERE file_id=? AND label_id=? AND source='user'",
                    params![f, lid],
                )?;
                reindex(con, &f)?;
            }
        }
        "forget-folder" => skipped = crate::folders::unforget(con, &Value::Object(d.clone()))?,
        "merge-auto" => {
            Capture::new(con, session)?.record(
                "split",
                &[],
                std::slice::from_ref(&entity),
                json!({"journal": jid}),
                None,
            )?;
            crate::labelops::unmerge(con, &entity, &Value::Object(d.clone()))?;
        }
        "trash" => {
            let trashed: Option<(Option<String>, bool)> = con
                .query_row(
                    "SELECT trashed_at, json_extract(extra,'$.gone') IS NOT NULL FROM files WHERE id=?",
                    [&entity],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if trashed.as_ref().is_some_and(|t| t.1) {
                return refuse(NOT_THERE);
            }
            if trashed.is_some_and(|t| t.0.is_some()) {
                let mut moved = skrynia_import::trash::Moved::new();
                if let Err(e) = skrynia_import::trash::take_out(con, &entity, &mut moved) {
                    moved.undo();
                    return Err(e.into());
                }
                con.execute("UPDATE files SET trashed_at=NULL WHERE id=?", [&entity])?;
                skrynia_import::dups::keep_flag(con, &entity)?;
                regroup_later(con)?;
            } else {
                skipped = 1;
            }
        }
        _ => return refuse("Цю дію не можна повернути з журналу."),
    }
    d.insert(
        "скасовано".into(),
        json!({"коли": skrynia_store::now(), "пропущено": skipped}),
    );
    con.execute(
        "UPDATE journal SET data=? WHERE id=?",
        params![skrynia_store::dumps(&Value::Object(d)), jid],
    )?;
    log(
        con,
        "undo",
        "journal",
        &jid.to_string(),
        json!({"дія": action, "пропущено": skipped}),
    )?;
    Ok(skipped)
}

/// A finding confirmed or rejected as a whole or in part (`/review-label-finding`): `files` must be
/// members of the proposal shown.
pub fn review_finding(
    con: &Connection,
    session: Option<&str>,
    key: &str,
    act: &str,
    files: &[String],
) -> Result<String> {
    let groups = crate::findings::collect(con, &crate::findings::hidden(con)?)?;
    let Some(group) = groups.groups.get(key) else {
        return refuse("Склад пропозиції змінився. Відкрий її знову.");
    };
    let Some(label) = group.proposed_label.clone() else {
        return refuse("Це не пропозиція мітки.");
    };
    let chosen: Vec<String> = if act == "selected" {
        files.to_vec()
    } else {
        group.members.clone()
    };
    let members: std::collections::HashSet<&String> = group.members.iter().collect();
    if !["selected", "all", "reject"].contains(&act)
        || chosen.is_empty()
        || !chosen.iter().all(|f| members.contains(f))
    {
        return refuse("Вибери файли цієї пропозиції.");
    }
    let sign = if act == "reject" { -1 } else { 1 };
    // a card made of several event proposals about the same files: «так» puts the first label on all
    // of them and answers «ні» for the rest (they were the same event); «ні» answers every label
    for other in &group.also {
        let theirs: Vec<String> = con
            .prepare("SELECT file_id FROM finding_candidates WHERE label_id=?")?
            .query_map([other], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|f| chosen.contains(f))
            .collect();
        if !theirs.is_empty() {
            mark(con, session, &theirs, Target::Id(other), "tag", -1, true)?;
        }
    }
    let lid = mark(con, session, &chosen, Target::Id(&label), "tag", sign, true)?;
    if sign > 0 && group.kind == crate::findings::Kind::Event {
        // the label keeps the card's short name, without the date: «Шрайк», not «Шрайк · 2–8 березня»
        let short = &group.name;
        let current: Option<String> = con
            .query_row("SELECT name FROM label_details WHERE id=?", [&lid], |r| {
                r.get(0)
            })
            .optional()?;
        if !short.is_empty() && current.as_deref() != Some(short.as_str()) {
            match rename(con, session, &lid, short) {
                Ok(()) | Err(Error::Refused(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(lid)
}

/// A name for a found group (`/name-finding`): the label goes on all its files; a named series is not
/// offered again.
pub fn name_finding(
    con: &Connection,
    session: Option<&str>,
    key: &str,
    name: &str,
) -> Result<String> {
    let (plain, _) = parse_link(name)?;
    if name.trim().is_empty() || !valid_name(&plain) {
        return refuse("Введи коротку назву мітки.");
    }
    let groups = crate::findings::collect(con, &crate::findings::hidden(con)?)?;
    let Some(group) = groups.groups.get(key) else {
        return refuse("Склад групи змінився. Відкрий її знову.");
    };
    if group.proposed_label.is_some() || group.label.is_some() {
        return refuse("Ця група вже має мітку.");
    }
    if !group.visits.is_empty() {
        con.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![format!("named_series:{key}"), name],
        )?;
    }
    let members = group.members.clone();
    mark(con, session, &members, Target::Name(name), "tag", 1, false)
}

/// The one answer to a finding, as the window asks it: «Так» puts the label `name` (as the user left it)
/// on the files (all of them, or `files`), «Ні» changes nothing and the finding is not offered again.
/// When the user changed the proposed label's name, his name is what goes on the files (an existing
/// label of that name is reused) and the archive's own proposal is answered «ні» for those files.
pub fn answer_finding(
    con: &Connection,
    session: Option<&str>,
    key: &str,
    yes: bool,
    name: &str,
    names: &[String],
    files: &[String],
) -> Result<String> {
    let groups = crate::findings::collect(con, &crate::findings::hidden(con)?)?;
    let Some(group) = groups.groups.get(key) else {
        return refuse("Склад пропозиції змінився. Відкрий її знову.");
    };
    let part = if files.is_empty() { "all" } else { "selected" };
    let chosen = |group: &crate::findings::Group| -> Result<Vec<String>> {
        let members: std::collections::HashSet<&String> = group.members.iter().collect();
        if !files.iter().all(|f| members.contains(f)) {
            return refuse("Вибери файли цієї пропозиції.");
        }
        Ok(if files.is_empty() {
            group.members.clone()
        } else {
            files.to_vec()
        })
    };
    use crate::findings::Kind;
    use skrynia_graphs::labelcheck;
    // every answer also teaches the graphs which files belong together (skrynia_graphs::weigh)
    let carriers = |label: &str| -> Result<Vec<String>> {
        let mut st = con.prepare(
            "SELECT DISTINCT file_id FROM trusted_label_statements
             WHERE label_id=? AND user_id=1 AND value>0 LIMIT 40",
        )?;
        let rows = st.query_map([label], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    };
    let learned: Vec<skrynia_graphs::weigh::Answer> = match (
        &group.kind,
        group.label.as_deref(),
        group.proposed_label.as_deref(),
    ) {
        (Kind::Extra, Some(l), _) => {
            skrynia_graphs::weigh::answers_between(&chosen(group)?, &carriers(l)?, !yes)
        }
        (Kind::Merge | Kind::Split, _, _) => Vec::new(),
        (_, _, Some(l)) => {
            skrynia_graphs::weigh::answers_between(&chosen(group)?, &carriers(l)?, yes)
        }
        (_, _, None) if yes => skrynia_graphs::weigh::answers_within(&chosen(group)?, true),
        _ => Vec::new(),
    };
    skrynia_graphs::weigh::remember(con, &learned)?;
    if matches!(group.kind, Kind::Extra | Kind::Merge | Kind::Split) {
        let label = group.label.clone().unwrap_or_default();
        labelcheck::count_answer(con, group.ask, yes)?;
        return match (&group.kind, yes) {
            // «Так»: the label comes off these files
            (Kind::Extra, true) => {
                mark(
                    con,
                    session,
                    &chosen(group)?,
                    Target::Id(&label),
                    "tag",
                    -1,
                    true,
                )?;
                Ok(label)
            }
            // «Ні»: it stays, and these files are not asked about again
            (Kind::Extra, false) => {
                labelcheck::remember(con, "label_checks_kept", &label, &chosen(group)?)?;
                Ok(String::new())
            }
            // «Так»: one label; the larger one stays, under his name if he wrote one
            (Kind::Merge, true) => {
                let other = group.other.clone().unwrap_or_default();
                let size = |l: &str| -> Result<i64> {
                    Ok(con.query_row(
                        "SELECT COUNT(DISTINCT file_id) FROM trusted_label_statements
                         WHERE label_id=? AND user_id=1 AND value>0",
                        [l],
                        |r| r.get(0),
                    )?)
                };
                let (src, tgt) = if size(&label)? >= size(&other)? {
                    (other, label)
                } else {
                    (label, other)
                };
                let name = name.trim();
                if name.is_empty() {
                    return refuse("Введи назву спільної мітки або вибери одну з двох.");
                }
                let (kept, _) =
                    crate::labelops::merge(con, &src, &tgt, (!name.is_empty()).then_some(name))?;
                Ok(kept)
            }
            // «Ні»: two different labels, never asked again
            (Kind::Merge, false) => {
                crate::labelops::mark_distinct(con, &label, group.other.as_deref().unwrap_or(""))?;
                Ok(String::new())
            }
            // «Так»: each part keeps the label or gets the name he gave it (`names`: the part that stays
            // first, the new part second; a lone `name` names the new part)
            (Kind::Split, true) => {
                let old = label_name(con, &label)?;
                let wanted: [String; 2] = match names {
                    [a, b, ..] => [a.trim().to_owned(), b.trim().to_owned()],
                    _ => [old.clone(), name.trim().to_owned()],
                };
                let renames: Vec<bool> =
                    wanted.iter().map(|n| !n.is_empty() && *n != old).collect();
                if !renames.iter().any(|r| *r) {
                    return refuse("Введи назву для нової частини.");
                }
                for n in wanted.iter().filter(|n| !n.is_empty()) {
                    let (plain, _) = parse_link(n)?;
                    if !valid_name(&plain) {
                        return refuse("Введи коротку назву мітки.");
                    }
                }
                let picked: std::collections::HashSet<String> =
                    chosen(group)?.into_iter().collect();
                let mut last = label.clone();
                for (i, part) in group.sets.iter().enumerate().take(2) {
                    if !renames[i] {
                        continue;
                    }
                    let part: Vec<String> = part
                        .iter()
                        .filter(|f| picked.contains(*f))
                        .cloned()
                        .collect();
                    if part.is_empty() {
                        continue;
                    }
                    last = mark(
                        con,
                        session,
                        &part,
                        Target::Name(&wanted[i]),
                        "tag",
                        1,
                        false,
                    )?;
                    mark(con, session, &part, Target::Id(&label), "tag", -1, true)?;
                }
                Ok(last)
            }
            (Kind::Split, false) => {
                let size = group.sets.iter().map(Vec::len).sum();
                labelcheck::keep_whole(con, &label, size)?;
                Ok(String::new())
            }
            _ => unreachable!(),
        };
    }
    if group.ask == "missing" {
        labelcheck::count_answer(con, "missing", yes)?;
    }
    let Some(proposed) = group.proposed_label.clone() else {
        if !yes {
            dismiss_finding(con, key)?;
            return Ok(String::new());
        }
        if files.is_empty() {
            return name_finding(con, session, key, name);
        }
        let (plain, _) = parse_link(name)?;
        if name.trim().is_empty() || !valid_name(&plain) {
            return refuse("Введи коротку назву мітки.");
        }
        let members: std::collections::HashSet<&String> = group.members.iter().collect();
        if !files.iter().all(|f| members.contains(f)) {
            return refuse("Вибери файли цієї пропозиції.");
        }
        return mark(con, session, files, Target::Name(name), "tag", 1, false);
    };
    if !yes {
        return review_finding(con, session, key, "reject", &[]);
    }
    let current: String = con
        .query_row(
            "SELECT name FROM label_details WHERE id=?",
            [&proposed],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let name = name.trim();
    if name.is_empty() || name == current.trim() {
        return review_finding(con, session, key, part, files);
    }
    let (plain, _) = parse_link(name)?;
    if !valid_name(&plain) {
        return refuse("Введи коротку назву мітки.");
    }
    let chosen: Vec<String> = if files.is_empty() {
        group.members.clone()
    } else {
        files.to_vec()
    };
    let lid = mark(con, session, &chosen, Target::Name(name), "tag", 1, false)?;
    review_finding(con, session, key, "reject", &[])?;
    Ok(lid)
}

/// «Ні» on a found group that is not a proposal (the same thing, a series): it is not offered again
/// while its files stay the same.
pub fn dismiss_finding(con: &Connection, key: &str) -> Result<()> {
    let groups = crate::findings::collect(con, &crate::findings::hidden(con)?)?;
    let Some(group) = groups.groups.get(key) else {
        return refuse("Склад групи змінився. Відкрий її знову.");
    };
    if group.proposed_label.is_some() || group.label.is_some() {
        return refuse("Це пропозиція мітки: відповідай на неї «Ні».");
    }
    con.execute(
        "INSERT OR REPLACE INTO meta VALUES(?, datetime('now'))",
        params![format!("dismissed_finding:{key}")],
    )?;
    Ok(())
}

impl From<Error> for String {
    fn from(e: Error) -> String {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{archive, count};

    #[test]
    fn names_and_links() {
        assert_eq!(
            parse_link("[[Шрайк|Shrike]]").unwrap(),
            ("Шрайк".into(), Some("Shrike".into()))
        );
        assert_eq!(parse_link(" Кіт ").unwrap(), ("Кіт".into(), None));
        assert!(parse_link("[[Кіт").is_err());
        assert!(valid_name("Енн/Вуді"));
        assert!(!valid_name("a/b/c"));
        assert!(!valid_name("IMG_1.JPG"));
        assert_eq!(iso_date("2024-05-31").unwrap(), "2024-05-31T00:00:00");
        assert_eq!(iso_date("2024-05-31 14:30").unwrap(), "2024-05-31T14:30:00");
        assert!(iso_date("вчора").is_none());
    }

    /// The user, 2026-12-14: «обирав купу фоток, натискав додати мітку, а потім по цих же фотках ходив, і
    /// ця ж мітка стояла як запропонована». Two labels named «Море» (one the archive asks about on these
    /// files); the batch by name goes to the one on the files, and nothing about it is asked any more.
    #[test]
    fn a_batch_by_name_answers_the_question_on_those_files() {
        use skrynia_store::labels::{assign, label_id, mark_uncertain, Assign, Scope};
        let (_d, mut a, ids) = archive(4);
        let (asked, unsure) = a
            .write(|con| {
                // the twin: the same name made earlier as a label of another kind
                label_id(con, "tag", "Море", None, None, Some(1), Scope::Own)?;
                let asked = label_id(con, "event", "Море", None, None, Some(1), Scope::Own)?;
                for fid in &ids[..3] {
                    assign(con, fid, &asked, "model", &Assign { model: "events", sign: 1, confidence: 0.6, ..Default::default() })?;
                    mark_uncertain(con, fid, &format!("events:{asked}"), "схоже на інші", 0.6, Some(&asked))?;
                    con.execute(
                        "INSERT INTO label_suggestions VALUES(?,?,1,.7,.5,.1,'[]')",
                        params![fid, asked],
                    )?;
                }
                Ok((asked, crate::uncertain(con).unwrap()))
            })
            .unwrap();
        let lid = a
            .write(|con| {
                Ok(mark(con, Some("s"), &ids[..3], Target::Name("Море"), "tag", 1, false).map_err(|e| match e {
                    Error::Store(e) => e,
                    Error::Refused(m) => panic!("{m}"),
                })?)
            })
            .unwrap();
        assert_eq!(lid, asked, "the label the files carry, not its twin");
        let con = a.connection();
        let q = |sql: &str| con.query_row(sql, params![asked, unsure], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(q("SELECT COUNT(*) FROM trusted_label_statements WHERE label_id=?1 AND ?2 IS NOT NULL"), 3);
        assert_eq!(q("SELECT COUNT(*) FROM file_labels WHERE label_id=?2 AND json_extract(properties,'$.мітка')=?1"), 0);
        assert_eq!(q("SELECT COUNT(*) FROM label_suggestions WHERE label_id=?1 AND ?2 IS NOT NULL"), 0);
    }

    #[test]
    fn mark_drop_undrop_and_undo() {
        let (_d, mut a, ids) = archive(3);
        let lid = a
            .write(|con| {
                let lid = mark(
                    con,
                    Some("s"),
                    &ids[..2],
                    Target::Name("[[Кіт|Cat]]"),
                    "tag",
                    1,
                    false,
                )
                .map_err(|e| match e {
                    Error::Store(e) => e,
                    Error::Refused(m) => panic!("{m}"),
                })?;
                Ok(lid)
            })
            .unwrap();
        let con = a.connection();
        assert_eq!(count(con, "SELECT COUNT(*) FROM applied_statements WHERE sign=1 AND source='user' AND solid=1"), 2);
        assert_eq!(
            count(con, "SELECT COUNT(*) FROM label_aliases WHERE alias='Cat'"),
            1
        );
        assert_eq!(
            count(con, "SELECT COUNT(*) FROM decisions WHERE action='set'"),
            2
        );
        assert_eq!(
            count(con, "SELECT COUNT(*) FROM tasks WHERE kind='recheck'"),
            1
        );
        let dropped = a
            .write(|con| Ok(drop(con, None, &ids[..1], Target::Id(&lid)).unwrap()))
            .unwrap();
        assert!(dropped.was);
        let con = a.connection();
        assert_eq!(
            count(
                con,
                "SELECT COUNT(*) FROM label_statements WHERE sign=-1 AND source='user'"
            ),
            1
        );
        a.write(|con| {
            undrop(con, None, &ids[0], &lid, true).unwrap();
            Ok(())
        })
        .unwrap();
        let con = a.connection();
        assert_eq!(
            count(
                con,
                "SELECT COUNT(*) FROM applied_statements WHERE sign=1 AND source='user'"
            ),
            2
        );
        a.write(|con| Ok(trash(con, &ids[2..], false).unwrap()))
            .unwrap();
        let jid = count(
            a.connection(),
            "SELECT MAX(id) FROM journal WHERE action='trash'",
        );
        a.write(|con| Ok(undo(con, None, jid).unwrap())).unwrap();
        let con = a.connection();
        assert_eq!(
            count(
                con,
                "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL"
            ),
            0
        );
        assert!(
            a.write(|con| Ok(undo(con, None, jid).is_err())).unwrap(),
            "undone once"
        );
    }

    #[test]
    fn rename_hide_and_dates() {
        let (_d, mut a, ids) = archive(1);
        a.write(|con| {
            let lid = mark(con, None, &ids, Target::Name("Кіт"), "tag", 1, false).unwrap();
            rename(con, None, &lid, "Мурчик").unwrap();
            assert!(toggle_hidden(con, &lid).unwrap());
            assert!(!toggle_hidden(con, &lid).unwrap());
            set_date(con, &ids[0], "custom", "2020-02-03 04:05").unwrap();
            Ok(())
        })
        .unwrap();
        let con = a.connection();
        assert_eq!(count(con, "SELECT COUNT(*) FROM labels WHERE name='Мурчик'"), 1);
        assert_eq!(count(con, "SELECT COUNT(*) FROM files WHERE taken_at='2020-02-03T04:05:00' AND date_source='user'"), 1);
    }
}

/// A label's name as he sees it (his own name for it first).
fn label_name(con: &Connection, id: &str) -> Result<String> {
    Ok(con
        .query_row(
            "SELECT coalesce(pn.name, l.name) FROM labels l
             LEFT JOIN personal_label_names pn ON pn.label_id = l.id AND pn.user_id = 1
             WHERE l.id = ?1",
            [id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default())
}
