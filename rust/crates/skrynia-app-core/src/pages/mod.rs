//! The review pages of the window (the old app's menu): «Знахідки», «Усі мітки», «Невпевнено», «Вміст не
//! розібрано», «Журнал», «Папки», «Кошик», the label page, duplicates and the graph pages. Reading is on
//! a reading connection of its own; every change is the user's, through the writer's user line, and
//! asks the background grouping to look again (it never confirms anything by itself).
//!
//! The shell has two commands for all of it: `page(name, args)` reads, `act(name, args)` changes.

use std::collections::HashMap;
use std::sync::OnceLock;

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_review::{actions, findings, job, labelops};

mod file;
mod graphs;
mod labels;
mod map;
mod records;
use skrynia_store::Priority;

use skrynia_import::dupmodel::Model;
use skrynia_import::dups;

use crate::browse::{hit, HIT};
use crate::{err, Core, Res};

/// Decisions made in one run of the window belong together (the old app's browser session).
fn session() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| format!("window-{}", skrynia_store::now()))
}

fn s<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

fn n(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .map_or(default, |v| v as usize)
}

fn strings(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Files as the window shows them, in the order given.
pub fn hits(con: &Connection, ids: &[String]) -> Res<Vec<Value>> {
    let list = skrynia_store::dumps(&json!(ids));
    let mut st = con
        .prepare(&format!(
            "{HIT} WHERE f.id IN (SELECT value FROM json_each(?))"
        ))
        .map_err(err)?;
    let mut by_id: HashMap<String, Value> = HashMap::new();
    let rows = st.query_map([&list], |r| hit(con, r)).map_err(err)?;
    for v in rows {
        let v = v.map_err(err)?;
        by_id.insert(v["id"].as_str().unwrap_or("").to_owned(), v);
    }
    Ok(ids.iter().filter_map(|i| by_id.remove(i)).collect())
}

/// A user's change through the writer's user line: a refusal comes back as the user's message.
/// One answer at a time reads and writes the duplicate model.
static DUP_MODEL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn all_pairs(ids: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for i in 0..ids.len() {
        for j in i + 1..ids.len() {
            out.push((ids[i].clone(), ids[j].clone()));
        }
    }
    out
}

/// Teach the duplicate model one answer about these pairs (1: copies, 0: different) and train it again.
/// Learning only helps: a failure here never fails what the user did.
fn learn_dups(core: &Core, pairs: &[(String, String)], y: f64) {
    if pairs.is_empty() {
        return;
    }
    let Ok(con) = core.reader() else {
        return;
    };
    let ids: Vec<String> = pairs
        .iter()
        .flat_map(|(a, b)| [a.clone(), b.clone()])
        .collect();
    let Ok(infos) = skrynia_import::dupmodel::infos(&con, &ids) else {
        return;
    };
    let with: Vec<_> = pairs
        .iter()
        .filter_map(|(a, b)| {
            Some((
                a.clone(),
                b.clone(),
                skrynia_import::dupmodel::features(infos.get(a)?, infos.get(b)?),
            ))
        })
        .collect();
    let _lock = DUP_MODEL.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = Model::load(&core.data);
    m.answer(&with, y);
    let _ = m.save(&core.data);
}

fn write<T: Send + 'static>(
    core: &Core,
    f: impl FnOnce(&Connection) -> skrynia_review::Result<T> + Send + 'static,
) -> Res<T> {
    core.writer()
        .submit(Priority::User, move |con| job(f(con)))
        .wait()
        .map_err(err)?
}

// ---------------------------------------------------------------- «Знахідки»

const PER_PAGE: usize = 24;
const SHOWN: usize = 1500;

fn findings_page(core: &Core, args: &Value) -> Res<Value> {
    let con = core.reader()?;
    let f = core.findings()?;
    let order = match s(args, "sort") {
        "large" => "large",
        "small" => "small",
        "recent" => "recent",
        _ => "date",
    };
    // «Знахідки» shows what waits for the user's answer; labels they already have live on «Мітки».
    // Cards that take a label off, merge two or split one show only to a window that draws them
    // (`checks: true`), so an older window never answers them as «поставити мітку».
    let checks = args.get("checks").and_then(Value::as_bool).unwrap_or(false);
    let ranked: Vec<_> = findings::ranked(&f, order)
        .into_iter()
        .filter(|g| g.kind != findings::Kind::Label)
        .filter(|g| checks || !is_check(g))
        .collect();
    let pages = ranked.len().div_ceil(PER_PAGE).max(1);
    let page = n(args, "page", 1).clamp(1, pages);
    let mut cards = Vec::new();
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    for g in ranked.iter().skip((page - 1) * PER_PAGE).take(PER_PAGE) {
        let count = g.members.len();
        let k = count.min(4);
        let samples: Vec<String> = (0..k)
            .map(|i| g.members[i * (count - 1) / (k.max(2) - 1)].clone())
            .collect();
        let samples: Vec<Value> = samples
            .iter()
            .map(|fid| {
                json!({"id": fid, "thumb": crate::browse::thumb(&con, fid),
                       "ext": f.files.get(fid).map(|r| r.ext.trim_start_matches('.').to_uppercase())})
            })
            .collect();
        let day = |m: Option<&String>| {
            m.and_then(|m| f.files.get(m))
                .filter(|r| !r.mtime_date)
                .and_then(|r| r.taken_at.as_deref().map(|t| t.chars().take(10).collect::<String>()))
        };
        // «та сама річ» gets a name one can tell apart: the label most of its files already have, or
        // what its file names share; that label is what «Так» puts on all of them
        let (name, hint) = if g.kind == findings::Kind::Same {
            same_name(&con, &g.members)
        } else {
            (g.name.clone(), None)
        };
        // two cards never share a title: a later one with the same name says when it was
        let (from, to) = (day(g.members.first()), day(g.members.last()));
        let when = period(from.as_deref(), to.as_deref());
        let name = match seen.get(&name) {
            Some(first) if when.is_some() && *first != when => {
                format!("{name} · {}", when.clone().unwrap_or_default())
            }
            _ => name,
        };
        seen.entry(name.clone()).or_insert(when);
        let mut card = json!({"key": g.key, "name": name, "hint": hint, "reason": g.reason, "updated": g.updated,
                   "count": count, "kind": g.kind.as_str(), "samples": samples,
                   "from": from, "to": to,
                   "proposal": g.proposed_label.is_some(), "label": if is_check(g) { None } else { g.label.clone() },
                   "suggest": suggest_name(&con, g)});
        add_ask(&con, &mut card, g, |set| {
            let k = set.len().min(4);
            set.iter()
                .take(k)
                .map(|fid| json!({"id": fid, "thumb": crate::browse::thumb(&con, fid)}))
                .collect::<Vec<_>>()
                .into()
        });
        cards.push(card);
    }
    Ok(json!({"sort": order, "page": page, "pages": pages, "total": ranked.len(), "groups": cards}))
}

/// «березень 2025», «березень–травень 2025» or «2023–2026» for days given as yyyy-mm-dd.
fn period(from: Option<&str>, to: Option<&str>) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "січень", "лютий", "березень", "квітень", "травень", "червень",
        "липень", "серпень", "вересень", "жовтень", "листопад", "грудень",
    ];
    let parse = |d: &str| -> Option<(String, usize)> {
        let y = d.get(0..4)?.to_owned();
        let m: usize = d.get(5..7)?.parse().ok()?;
        (1..=12).contains(&m).then_some((y, m))
    };
    let (a, b) = (parse(from?)?, parse(to.or(from)?)?);
    let (a, b) = if (a.0.as_str(), a.1) <= (b.0.as_str(), b.1) { (a, b) } else { (b, a) };
    Some(if a == b {
        format!("{} {}", MONTHS[a.1 - 1], a.0)
    } else if a.0 == b.0 {
        format!("{}–{} {}", MONTHS[a.1 - 1], MONTHS[b.1 - 1], a.0)
    } else {
        format!("{}–{}", a.0, b.0)
    })
}

/// A name for a «та сама річ» group and the label to offer: the label at least half its files have
/// (most files first), else the stem its file names share («shrike-03.jpg», «shrike-07.jpg» → «shrike»).
/// The short label name a finding offers, which the user can change before «Так»: a label most of its
/// files already carry (so the next set of the same thing gets the same label, never «…2»), else the
/// proposed label's name without numbers and dates, else what the file names share; empty when there
/// is nothing sensible, and the user types one.
fn suggest_name(con: &Connection, g: &findings::Group) -> String {
    let (existing, _) = same_name(con, &g.members);
    let real = !existing.is_empty();
    if g.proposed_label.is_some() {
        let own = findings::short_name(&g.name);
        // «Рюкзак 2» is «Рюкзак»: the next set of the same thing gets the same label
        let own = own.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end().to_owned();
        // an existing label of these files wins over a new name of the archive's
        if real && label_exists(con, &existing) {
            return existing;
        }
        return own;
    }
    if real { existing } else { String::new() }
}

/// A card of the label checks that is not «поставити мітку»: take one off, merge two, split one.
fn is_check(g: &findings::Group) -> bool {
    matches!(g.kind, findings::Kind::Extra | findings::Kind::Merge | findings::Kind::Split)
}

/// A label's name as he sees it.
fn label_name(con: &Connection, id: &str) -> String {
    con.query_row(
        "SELECT coalesce(pn.name, l.name, '') FROM labels l
         LEFT JOIN personal_label_names pn ON pn.label_id = l.id AND pn.user_id = 1 WHERE l.id = ?",
        [id],
        |r| r.get(0),
    )
    .unwrap_or_default()
}

/// What a card asks and about which labels (docs/decisions.md, the four label checks): `ask` is add,
/// missing, extra, merge or split; `about` the label it is about, `other` the second label (merge; for
/// extra, the label the files look like); `sets` the file sets to show side by side, each with its
/// caption. `files` gives each set's files (thumbnails on the list, all files on the card).
fn add_ask(con: &Connection, card: &mut Value, g: &findings::Group, files: impl Fn(&[String]) -> Value) {
    let about = g.proposed_label.as_ref().or(g.label.as_ref()).map(|id| {
        let name = if g.kind == findings::Kind::Event { g.name.clone() } else { label_name(con, id) };
        json!({"id": id, "name": name})
    });
    let other = g.other.as_ref().map(|id| json!({"id": id, "name": label_name(con, id)}));
    let name_of = |v: &Option<Value>| v.as_ref().and_then(|x| x["name"].as_str()).unwrap_or("").to_owned();
    let (a, b) = (name_of(&about), name_of(&other));
    let set = |caption: &str, list: &[String]| json!({"caption": caption, "count": list.len(), "files": files(list)});
    let sets: Vec<Value> = match g.kind {
        // the two labels as they are; «Так» makes them one
        findings::Kind::Merge if g.sets.len() == 2 => vec![set(&a, &g.sets[0]), set(&b, &g.sets[1])],
        // the label as it stays and the part that would get its own name
        findings::Kind::Split if g.sets.len() == 2 => vec![set(&a, &g.sets[0]), set("", &g.sets[1])],
        // the label's own files and the ones it seems not to fit
        findings::Kind::Extra if g.sets.len() == 2 => vec![set(&a, &g.sets[0]), set(&format!("схожі на «{b}»"), &g.sets[1])],
        _ => Vec::new(),
    };
    // the same, as before / after (the window marks a file on one side by its id)
    let union = |sets: &[Vec<String>]| -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        sets.iter().flatten().filter(|f| seen.insert(f.as_str())).cloned().collect()
    };
    let side = |id: Option<&String>, name: &str, list: &[String]| {
        json!({"label_id": id, "name": name, "count": list.len(), "files": files(list)})
    };
    match g.kind {
        findings::Kind::Merge if g.sets.len() == 2 => {
            let (na, nb) = (g.sets[0].len(), g.sets[1].len());
            let kept = if na >= nb { a.clone() } else { b.clone() };
            card["before"] = json!([side(g.label.as_ref(), &a, &g.sets[0]), side(g.other.as_ref(), &b, &g.sets[1])]);
            card["after"] = json!([side(None, &kept, &union(&g.sets))]);
        }
        findings::Kind::Split if g.sets.len() == 2 => {
            card["before"] = json!([side(g.label.as_ref(), &a, &union(&g.sets))]);
            card["after"] = json!([side(g.label.as_ref(), &a, &g.sets[0]), side(None, "", &g.sets[1])]);
            card["names"] = json!([a.clone(), ""]);
        }
        _ => {}
    }
    card["ask"] = json!(g.ask);
    card["about"] = about.unwrap_or(Value::Null);
    card["other"] = other.unwrap_or(Value::Null);
    card["sets"] = json!(sets);
    if g.kind == findings::Kind::Merge {
        // the name that stays: the label with more files (he can pick the other one)
        let (na, nb) = (g.sets.first().map_or(0, Vec::len), g.sets.get(1).map_or(0, Vec::len));
        card["suggest"] = json!(if na >= nb { a } else { b });
    } else if is_check(g) {
        card["suggest"] = json!("");
    } else if g.ask == "missing" {
        // the label it lacks, never another label the files happen to share
        card["suggest"] = json!(a);
    }
    if is_check(g) {
        card["can_name"] = json!(false);
    }
}

fn label_exists(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM label_details d JOIN labels l ON l.id=d.id WHERE d.name=?1 AND l.service=0 LIMIT 1",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

fn same_name(con: &Connection, members: &[String]) -> (String, Option<String>) {
    let ids = Value::from(members.to_vec()).to_string();
    // Only names a person would give: own tags, events and folder names.
    // A label must cover at least half of the group and be mostly about it
    // (a broad import folder that also holds other things is no name).
    let mut st = match con.prepare(
        "SELECT l.name, count(DISTINCT s.file_id) n,
                (SELECT count(DISTINCT s2.file_id) FROM applied_statements s2
                  WHERE s2.label_id=l.id AND s2.sign=1) total
         FROM applied_statements s
         JOIN label_details l ON l.id=s.label_id
         LEFT JOIN label_details p ON p.id=l.parent_id
         WHERE s.sign=1 AND s.file_id IN (SELECT value FROM json_each(?1))
           AND (l.type IN ('tag','event') OR (l.type='facet' AND p.name='Папка'))
         GROUP BY l.id",
    ) {
        Ok(st) => st,
        Err(_) => return (String::new(), None),
    };
    let mut best: Option<(String, i64, f64)> = None;
    if let Ok(rows) = st.query_map([&ids], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
    }) {
        for (name, n, total) in rows.flatten() {
            let n_us = n as usize;
            if n_us * 2 < members.len() || n * 2 < total.max(1) {
                continue;
            }
            let score = (n * n) as f64 / total.max(1) as f64;
            if best.as_ref().map_or(true, |b| score > b.2 || (score == b.2 && name < b.0)) {
                best = Some((name, n, score));
            }
        }
    }
    drop(st);
    if let Some((label, n, _)) = best {
        // Offer to put it on all only when some files still lack it.
        let hint = ((n as usize) < members.len()).then(|| label.clone());
        return (label, hint);
    }
    let mut stems: HashMap<String, usize> = HashMap::new();
    for fid in members {
        let rel: Option<String> = con
            .query_row(
                "SELECT rel_path FROM locations WHERE file_id=?1 ORDER BY rel_path LIMIT 1",
                [fid],
                |r| r.get(0),
            )
            .ok();
        if let Some(rel) = rel {
            let file = rel.rsplit(['/', '\\']).next().unwrap_or(&rel);
            let base = file.rsplit_once('.').map(|(b, _)| b).unwrap_or(file);
            let stem = base.trim_end_matches(|c: char| c.is_ascii_digit() || " -_()".contains(c));
            if stem.chars().count() >= 3 {
                *stems.entry(stem.to_owned()).or_default() += 1;
            }
        }
    }
    match stems.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))) {
        Some((stem, n)) if n * 2 >= members.len() => (stem, None),
        _ => (String::new(), None),
    }
}

fn finding(core: &Core, args: &Value) -> Res<Value> {
    let con = core.reader()?;
    let f = core.findings()?;
    let Some(g) = f.groups.get(s(args, "key")) else {
        return Err("Склад цієї групи змінився. Повернись до знахідок.".into());
    };
    // one gallery: what «Так» writes is exactly what shows (no parts the user cannot change)
    let shown: Vec<String> = g.members.iter().take(SHOWN).cloned().collect();
    let day = |m: Option<&String>| {
        m.and_then(|m| f.files.get(m))
            .filter(|r| !r.mtime_date)
            .and_then(|r| r.taken_at.as_deref().map(|t| t.chars().take(10).collect::<String>()))
    };
    let mut card = json!({
        "from": day(g.members.first()), "to": day(g.members.last()),
        "key": g.key, "name": g.name, "reason": g.reason, "kind": g.kind.as_str(), "count": g.members.len(),
        "proposal": g.proposed_label.is_some(), "label": if is_check(g) { None } else { g.label.clone() },
        "can_name": g.proposed_label.is_none() && g.label.is_none(),
        "suggest": suggest_name(&con, g),
        "files": hits(&con, &shown)?,
        "visits": [],
    });
    add_ask(&con, &mut card, g, |set| {
        let shown: Vec<String> = set.iter().take(SHOWN).cloned().collect();
        hits(&con, &shown).map(Value::from).unwrap_or(Value::Null)
    });
    Ok(card)
}

// ---------------------------------------------------------------- the setup step

/// Install one part of the setup step from the files the user downloaded (`values`: field → path). The
/// caller tells the background work, so files read before it get the new step.
pub fn setup_install(core: &Core, part: &str, values: &Value) -> Res<String> {
    let values: HashMap<String, String> = values
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
        .collect();
    let _moving = core.place.models_settled();
    skrynia_setup::install(&core.tools(), part, &values)
}

// ---------------------------------------------------------------- the two commands

/// Read one page. Pages read from the archive alone are kept until the archive changes
/// ([`Core::memo`]), so opening one again, or the window preparing it while idle, costs nothing. In the bin the days
/// go by though nothing changes.
pub fn page(core: &Core, name: &str, args: &Value) -> Res<Value> {
    if matches!(name, "setup" | "trash" | "emptying") {
        return read_page(core, name, args);
    }
    core.memo(&format!("page:{name}:{args}"), || read_page(core, name, args))
}

fn read_page(core: &Core, name: &str, args: &Value) -> Res<Value> {
    match name {
        "findings" => findings_page(core, args),
        "finding" => finding(core, args),
        "labels" => labels::labels(core),
        "albums" => labels::albums(core),
        "selection_labels" => labels::selection_labels(core, &strings(args, "files")),
        "label" => labels::label(core, args),
        "unsure" => labels::unsure_page(core),
        "service" => records::service(core, args),
        "journal" => records::journal(core),
        "folder" => records::folder(core, args),
        "trash" => records::trash(core, args),
        "dups" => records::dups(core),
        "links_of" => crate::conflicts::links_of(core, &strings(args, "files")),
        "notes" => notes_page(core),
        "hide_adult" => Ok(json!({"on": crate::slices::hide_adult(&core.reader()?)})),
        "emptying" => crate::emptying::state(core),
        "file_card" => file::card(core, args),
        "similar" => file::similar(core, args),
        "stats" => graphs::stats(core),
        "votes" => graphs::votes(core, args),
        "votes_part" => graphs::votes_part(core, args),
        "graph_map" => map::page(core, args),
        "setup" => Ok(
            json!({"parts": skrynia_setup::parts_json(&core.tools()), "data": core.data.display().to_string()}),
        ),
        _ => Err(format!("невідома сторінка: {name}")),
    }
}

/// «Нотатки»: every note, newest first: the ones typed or dictated in Скриня (`<data>/Нотатки`,
/// `<data>/Диктування`, kept as files there) and the archive's own text and Markdown files. Notes in the bin
/// are not listed. A note of Скриня carries its text and `own: true` (the window can change it).
fn notes_page(core: &Core) -> Res<Value> {
    let mut own: Vec<(String, Value)> = Vec::new();
    for dir in [crate::dictate::NOTES, crate::dictate::FOLDER] {
        let Ok(rd) = std::fs::read_dir(core.data.join(dir)) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "txt") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            if text.trim().is_empty() {
                continue;
            }
            let meta = e.metadata().ok();
            let when = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%dT%H:%M:%S").to_string())
                .unwrap_or_default();
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let voice = p.with_extension("wav");
            own.push((
                when.clone(),
                json!({
                    "id": format!("note:{}", p.display()),
                    "own": true,
                    "name": name,
                    "kind": "document",
                    "ext": ".txt",
                    "taken_at": when,
                    "size": meta.map(|m| m.len()),
                    "lines": text.trim().chars().take(320).collect::<String>(),
                    "text": text,
                    "note_path": p.display().to_string(),
                    "voice": voice.exists().then(|| voice.display().to_string()),
                }),
            ));
        }
    }
    let con = core.reader()?;
    let mut st = con
        .prepare(
            "SELECT id, coalesce(added_at, taken_at, '') FROM files WHERE trashed_at IS NULL
             AND lower(ext) IN ('.md','.txt','.markdown')",
        )
        .map_err(err)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let when: HashMap<String, String> = rows.into_iter().collect();
    let mut all: Vec<(String, Value)> = hits(&con, &ids)?
        .into_iter()
        .map(|h| (when.get(h["id"].as_str().unwrap_or("")).cloned().unwrap_or_default(), h))
        .collect();
    all.extend(own);
    all.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(json!({"files": all.into_iter().map(|x| x.1).collect::<Vec<_>>()}))
}

/// One change the user made.
pub fn act(core: &Core, name: &str, args: &Value) -> Res<Value> {
    let a = args.clone();
    let session = session();
    match name {
        "review_finding" => {
            let lid = write(core, move |con| {
                actions::review_finding(
                    con,
                    Some(session),
                    s(&a, "key"),
                    s(&a, "act"),
                    &strings(&a, "files"),
                )
            })?;
            Ok(json!({"label": lid}))
        }
        "answer_finding" => {
            // the one answer to a proposal: «Так» with the label name as the user left it, or «Ні»
            let yes = a.get("yes").and_then(Value::as_bool).unwrap_or(false);
            let lid = write(core, move |con| {
                actions::answer_finding(con, Some(session), s(&a, "key"), yes, s(&a, "name"), &strings(&a, "names"), &strings(&a, "files"))
            })?;
            Ok(json!({"label": lid}))
        }
        "dismiss_finding" => {
            write(core, move |con| actions::dismiss_finding(con, s(&a, "key")))?;
            Ok(json!({}))
        }
        "name_finding" => {
            let lid = write(core, move |con| {
                actions::name_finding(con, Some(session), s(&a, "key"), s(&a, "name"))
            })?;
            Ok(json!({"label": lid}))
        }
        "mark" => {
            // «так» (1) / «точно ні» (−1) on files, by label id or by a typed name
            let lid = write(core, move |con| {
                let sign = if a.get("sign").and_then(Value::as_i64) == Some(-1) {
                    -1
                } else {
                    1
                };
                let target = if s(&a, "label").is_empty() {
                    actions::Target::Name(s(&a, "name"))
                } else {
                    actions::Target::Id(s(&a, "label"))
                };
                let review = a.get("review").and_then(Value::as_bool).unwrap_or(false);
                actions::mark(
                    con,
                    Some(session),
                    &strings(&a, "files"),
                    target,
                    "tag",
                    sign,
                    review,
                )
            })?;
            Ok(json!({"label": lid}))
        }
        "unmark" => {
            write(core, move |con| {
                actions::unmark(con, Some(session), &strings(&a, "files"), s(&a, "label"))
            })?;
            Ok(json!({}))
        }
        "merge" => {
            let lid = write(core, move |con| {
                match a.get("into_id").and_then(|v| v.as_str()) {
                    Some(t) => labelops::merge_with(con, Some(session), s(&a, "id"), t),
                    None => labelops::merge_into(con, Some(session), s(&a, "id"), s(&a, "into")),
                }
            })?;
            Ok(json!({"label": lid}))
        }
        "undo_merge" => {
            // «Повернути» in the toast after a merge: both labels exactly as they were before it
            let lid = write(core, move |con| labelops::undo_merge(con, &strings(&a, "labels")))?;
            Ok(json!({"label": lid}))
        }
        "delete_label" => {
            let kind = write(core, move |con| {
                labelops::delete(con, Some(session), s(&a, "id"))
            })?;
            Ok(json!({"type": kind}))
        }
        "rename" => {
            write(core, move |con| {
                actions::rename(con, Some(session), s(&a, "id"), s(&a, "name"))
            })?;
            Ok(json!({}))
        }
        "hide_label" => {
            let hidden = write(core, move |con| actions::toggle_hidden(con, s(&a, "id")))?;
            Ok(json!({"hidden": hidden}))
        }
        "label_flag" => {
            let on = a.get("on").and_then(Value::as_bool).unwrap_or(false);
            let on = write(core, move |con| actions::set_flag(con, s(&a, "id"), s(&a, "flag"), on))?;
            Ok(json!({"on": on}))
        }
        "hide_adult" => {
            let on = a.get("on").and_then(Value::as_bool).unwrap_or(true);
            write(core, move |con| {
                con.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
                    [crate::slices::HIDE_ADULT_KEY, if on { "1" } else { "0" }],
                )
                .map(|_| ())
                .map_err(Into::into)
            })?;
            Ok(json!({"on": on}))
        }
        "emptying" => {
            // when files leave the bin for good: his choice, asked about first when it would erase some at once
            let n = |k: &str| a.get(k).and_then(Value::as_i64).unwrap_or(-1);
            let rule = skrynia_import::emptying::Rule { days: n("days"), gb: n("gb") };
            crate::emptying::choose(core, rule, a.get("sure").and_then(Value::as_bool).unwrap_or(false))
        }
        "kind" => {
            let lid = write(core, move |con| {
                labelops::set_kind(con, s(&a, "id"), s(&a, "kind"))
            })?;
            Ok(json!({"label": lid}))
        }
        "adopt" => {
            let lid = write(core, move |con| {
                actions::adopt(con, Some(session), s(&a, "id"))
            })?;
            Ok(json!({"label": lid}))
        }
        "project" => {
            write(core, move |con| {
                actions::project(
                    con,
                    Some(session),
                    s(&a, "id"),
                    a.get("yes").and_then(Value::as_bool).unwrap_or(false),
                )
            })?;
            Ok(json!({}))
        }
        "label_pair" => {
            write(core, move |con| {
                labelops::answer_pair(con, Some(session), s(&a, "a"), s(&a, "b"), s(&a, "act"), s(&a, "name"))
            })?;
            Ok(json!({}))
        }
        "keep_all" => {
            // «Зберегти дублікати»: these are copies, kept on purpose
            let members = dups::active_members(&core.reader()?, s(&a, "group")).map_err(err)?;
            write(core, move |con| actions::keep_all(con, s(&a, "group")))?;
            learn_dups(core, &all_pairs(&members), 1.0);
            Ok(json!({}))
        }
        "not_dups" => {
            // «Це не дублікати»: the detector was wrong; the files stay as they are
            let members = write(core, move |con| {
                Ok(dups::not_dups(con, s(&a, "group"))?)
            })?;
            learn_dups(core, &all_pairs(&members), 0.0);
            Ok(json!({"files": members.len()}))
        }
        "dups_again" => {
            // «Знову шукати дублі»: take back «Це не дублікати» for this file (or these files)
            let mut files = strings(&a, "files");
            if !s(&a, "file").is_empty() {
                files.push(s(&a, "file").to_owned());
            }
            let fs = files.clone();
            let changed = write(core, move |con| {
                let mut any = false;
                for f in &fs {
                    any |= dups::search_again(con, f)?;
                }
                Ok(any)
            })?;
            {
                let _lock = DUP_MODEL.lock().unwrap_or_else(|e| e.into_inner());
                let mut m = Model::load(&core.data);
                let mut forgot = false;
                for f in &files {
                    forgot |= m.forget(f, Some(0.0));
                }
                if forgot {
                    let _ = m.save(&core.data);
                }
            }
            if changed {
                dups::refresh(core.writer()).map_err(err)?;
            }
            Ok(json!({"changed": changed}))
        }
        "trash" | "restore" => {
            let restore = name == "restore";
            let files = strings(&a, "files");
            // a file put in the bin from a group of duplicates says the group was copies
            let group = s(&a, "dup_group").to_owned();
            let members = if !restore && !group.is_empty() {
                dups::active_members(&core.reader()?, &group).map_err(err)?
            } else {
                Vec::new()
            };
            let n = write(core, move |con| {
                actions::trash_how(con, &strings(&a, "files"), restore, s(&a, "how"))
            })?;
            let pairs: Vec<(String, String)> = files
                .iter()
                .flat_map(|f| {
                    members
                        .iter()
                        .filter(|o| !files.contains(o))
                        .map(move |o| (f.clone(), o.clone()))
                })
                .collect();
            learn_dups(core, &pairs, 1.0);
            Ok(json!({"files": n}))
        }
        "undo" => {
            let id = a
                .get("id")
                .and_then(Value::as_i64)
                .ok_or("немає такого запису")?;
            let skipped = write(core, move |con| actions::undo(con, Some(session), id))?;
            Ok(json!({"skipped": skipped}))
        }
        "drop" => {
            // «ні» / × on a file: the label off it, remembered as the user's «ні»
            let d = write(core, move |con| {
                actions::drop(
                    con,
                    Some(session),
                    &strings(&a, "files"),
                    actions::Target::Id(s(&a, "label")),
                )
            })?;
            Ok(json!({"label": d.label, "was": d.was}))
        }
        "undrop" => {
            write(core, move |con| {
                actions::undrop(
                    con,
                    Some(session),
                    s(&a, "file"),
                    s(&a, "label"),
                    a.get("was").and_then(Value::as_bool).unwrap_or(false),
                )
            })?;
            Ok(json!({}))
        }
        "set_date" => {
            let date = write(core, move |con| {
                actions::set_date(con, s(&a, "id"), s(&a, "use"), s(&a, "date"))
            })?;
            Ok(json!({"date": date}))
        }
        "regroup" => {
            // «Перерахувати»: the background grouping looks again (it only proposes)
            skrynia_review::background::ask(core.writer()).map_err(err)?;
            Ok(json!({}))
        }
        "forget_folder" => {
            let jid = write(core, move |con| {
                skrynia_review::folders::forget(con, s(&a, "path"))
            })?;
            Ok(json!({"journal": jid}))
        }
        _ => Err(format!("невідома дія: {name}")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rusqlite::params;
    use skrynia_store::labels::{assign, label_id, Assign, Scope};

    /// An archive with `n` photos a minute apart in one folder, and a label proposal on all of them.
    pub fn archive(n: usize) -> (tempfile::TempDir, Core, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        let ids = core
            .writer()
            .submit(Priority::User, move |con| {
                let mut ids = Vec::new();
                for k in 1..=n {
                    let id = format!("{k:064x}");
                    con.execute(
                        "INSERT INTO files(id,size,ext,kind,taken_at,date_source,added_at,extra)
                         VALUES(?,1,'.jpg','image',?,'exif','2026-01-01','{\"date_reliability\": 0.9}')",
                        params![id, format!("2024-05-01T10:{:02}:00", k % 60)],
                    )?;
                    con.execute(
                        "INSERT INTO origins(file_id,path,rel,seen_at) VALUES(?,?,?,'2026-01-01')",
                        params![id, format!("C:/x/{k}.jpg"), format!("Фото/Похід/{k}.jpg")],
                    )?;
                    ids.push(id);
                }
                let lid = label_id(con, "tag", "Ліс", None, None, None, Scope::Own)?;
                for f in &ids {
                    assign(con, f, &lid, "model", &Assign { model: "suggest", confidence: 0.7, ..Default::default() })?;
                }
                Ok(ids)
            })
            .wait()
            .unwrap();
        (dir, core, ids)
    }

    #[test]
    fn findings_review_and_grouping() {
        let (_d, core, ids) = archive(5);
        let stop = std::sync::atomic::AtomicBool::new(false);
        let done = skrynia_review::background::run(core.writer(), &stop).unwrap();
        assert!(done["events"].is_object(), "{done}");
        let list = page(&core, "findings", &json!({"sort": "large"})).unwrap();
        let proposal = list["groups"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["kind"] == "proposal")
            .cloned()
            .unwrap();
        assert_eq!(proposal["count"], 5);
        assert_eq!(proposal["samples"].as_array().unwrap().len(), 4);
        let key = proposal["key"].as_str().unwrap();
        let one = page(&core, "finding", &json!({"key": key})).unwrap();
        assert_eq!(one["files"].as_array().unwrap().len(), 5);
        assert!(act(
            &core,
            "review_finding",
            &json!({"key": key, "act": "selected", "files": ["nope"]})
        )
        .is_err());
        act(
            &core,
            "review_finding",
            &json!({"key": key, "act": "selected", "files": [ids[0]]}),
        )
        .unwrap();
        assert!(
            page(&core, "finding", &json!({"key": key})).is_err(),
            "the group changed"
        );
    }

    #[test]
    fn a_finding_is_answered_with_the_name_the_user_left() {
        let (_d, core, ids) = archive(5);
        let stop = std::sync::atomic::AtomicBool::new(false);
        skrynia_review::background::run(core.writer(), &stop).unwrap();
        let list = page(&core, "findings", &json!({"sort": "large"})).unwrap();
        let g = list["groups"].as_array().unwrap().iter().find(|g| g["kind"] == "proposal").cloned().unwrap();
        // the offered name is short and has no number at its end
        let suggest = g["suggest"].as_str().unwrap();
        assert!(!suggest.is_empty() && !suggest.ends_with(char::is_numeric), "{suggest}");
        let key = g["key"].as_str().unwrap();
        // «Так» with another name: that label goes on all five files, and the finding is gone
        let lid = act(&core, "answer_finding", &json!({"key": key, "yes": true, "name": "Похід", "files": []})).unwrap()["label"]
            .as_str().unwrap().to_owned();
        let con = core.reader().unwrap();
        let n: i64 = con
            .query_row("SELECT count(DISTINCT file_id) FROM applied_statements WHERE label_id=? AND sign=1", [&lid], |r| r.get(0))
            .unwrap();
        assert_eq!(n as usize, ids.len());
        assert!(page(&core, "finding", &json!({"key": key})).is_err());
        let left = page(&core, "findings", &json!({})).unwrap();
        assert!(left["groups"].as_array().unwrap().iter().all(|x| x["key"] != key));
    }

    #[test]
    fn merge_and_split_cards_show_before_and_after() {
        let (_d, core, ids) = archive(6);
        let lab = |files: &[String], name: &str| -> String {
            act(&core, "mark", &json!({"files": files, "name": name, "sign": 1})).unwrap()["label"]
                .as_str().unwrap().to_owned()
        };
        let (left, right) = (ids[..3].to_vec(), ids[3..].to_vec());
        let a = lab(&left, "Шрайк");
        let b = lab(&left, "Shrike");
        let c = lab(&ids, "Нове");
        let checks = json!({"computed": "2026-12-13T16:00:00", "checks": [
            {"ask": "merge", "label": a, "other": b, "files": left, "sets": [left, left], "score": 0.9},
            {"ask": "split", "label": c, "other": null, "files": ids, "sets": [left, right], "score": 0.5},
        ]});
        core.writer()
            .submit(Priority::User, move |con| {
                con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('label_checks',?)", [checks.to_string()])?;
                Ok(())
            })
            .wait()
            .unwrap();
        // the old window does not get them; the new one asks with checks: true
        let old = page(&core, "findings", &json!({})).unwrap();
        assert!(old["groups"].as_array().unwrap().iter().all(|g| g["ask"] != "merge" && g["ask"] != "split"));
        let list = page(&core, "findings", &json!({"checks": true})).unwrap();
        let card = |ask: &str| list["groups"].as_array().unwrap().iter().find(|g| g["ask"] == ask).cloned().unwrap();
        let merge = card("merge");
        assert_eq!(merge["about"]["name"], "Шрайк");
        assert_eq!(merge["other"]["name"], "Shrike");
        let one = page(&core, "finding", &json!({"key": merge["key"]})).unwrap();
        assert_eq!(one["before"].as_array().unwrap().len(), 2);
        assert_eq!(one["before"][0]["label_id"], a);
        assert_eq!(one["after"].as_array().unwrap().len(), 1);
        assert_eq!(one["after"][0]["count"], 3);
        let split = card("split");
        let one = page(&core, "finding", &json!({"key": split["key"]})).unwrap();
        assert_eq!(one["before"][0]["count"], 6);
        assert_eq!(one["after"][0]["count"], 3);
        assert_eq!(one["after"][1]["count"], 3);
        assert_eq!(one["names"], json!(["Нове", ""]));
        // «Так» with two names: each part gets its own, the old label comes off both
        assert!(act(&core, "answer_finding", &json!({"key": split["key"], "yes": true, "names": ["Нове", ""]})).is_err());
        act(&core, "answer_finding", &json!({"key": split["key"], "yes": true, "names": ["Чорні", "Руді"]})).unwrap();
        let con = core.reader().unwrap();
        let count = |name: &str| -> i64 {
            con.query_row(
                "SELECT count(DISTINCT s.file_id) FROM applied_statements s JOIN labels l ON l.id=s.label_id
                 WHERE l.name=? AND s.sign=1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!((count("Чорні"), count("Руді"), count("Нове")), (3, 3, 0));
        drop(con);
        // «Так» on the merge card, then «Повернути» in its toast: both labels are back
        let kept = act(&core, "answer_finding", &json!({"key": merge["key"], "yes": true, "name": "Шрайк"})).unwrap()["label"]
            .as_str().unwrap().to_owned();
        assert_eq!(count2(&core, "Shrike") + count2(&core, "Шрайк"), 3);
        act(&core, "undo_merge", &json!({"labels": [kept]})).unwrap();
        assert!(count2(&core, "Shrike") > 0 && count2(&core, "Шрайк") > 0);
    }

    fn count2(core: &Core, name: &str) -> i64 {
        core.reader().unwrap()
            .query_row(
                "SELECT count(DISTINCT s.file_id) FROM applied_statements s JOIN labels l ON l.id=s.label_id
                 WHERE l.name=? AND s.sign=1",
                [name],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn labels_label_page_and_unsure() {
        let (_d, core, ids) = archive(4);
        let first = vec![ids[0].clone(), ids[1].clone()];
        let lid = act(
            &core,
            "mark",
            &json!({"files": first, "name": "Кіт", "sign": 1}),
        )
        .unwrap()["label"]
            .as_str()
            .unwrap()
            .to_owned();
        let tree = page(&core, "labels", &json!({})).unwrap();
        let names: Vec<String> = tree["branches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|b| b["subs"].as_array().unwrap().clone())
            .flat_map(|s| s["labels"].as_array().unwrap().clone())
            .map(|l| l["name"].as_str().unwrap().to_owned())
            .collect();
        assert!(names.contains(&"Кіт".to_owned()), "{tree}");
        let one = page(&core, "label", &json!({"id": lid})).unwrap();
        assert_eq!(one["count"], 2);
        assert_eq!(one["delete"], "Видалити мітку");
        act(
            &core,
            "mark",
            &json!({"files": [ids[2]], "label": lid, "sign": -1}),
        )
        .unwrap();
        let one = page(&core, "label", &json!({"id": lid})).unwrap();
        assert_eq!(one["vetoed"].as_array().unwrap().len(), 1);
        act(&core, "rename", &json!({"id": lid, "name": "Кицька"})).unwrap();
        assert_eq!(
            page(&core, "label", &json!({"id": lid})).unwrap()["name"],
            "Кицька"
        );
        assert_eq!(
            act(&core, "hide_label", &json!({"id": lid})).unwrap()["hidden"],
            true
        );
        act(&core, "merge", &json!({"id": lid, "into": "Ліс"})).unwrap();
        let u = page(&core, "unsure", &json!({})).unwrap();
        assert!(u["questions"].is_array() && u["labels"].is_array(), "{u}");
        act(&core, "trash", &json!({"files": [ids[3]]})).unwrap();
        act(&core, "restore", &json!({"files": [ids[3]]})).unwrap();
    }

    #[test]
    fn merge_can_be_undone() {
        let (_d, core, ids) = archive(4);
        let (a, b) = (ids[0].clone(), ids[3].clone());
        let sea = act(&core, "mark", &json!({"files": [a], "name": "Море", "sign": 1})).unwrap()["label"]
            .as_str()
            .unwrap()
            .to_owned();
        let forest = core
            .writer()
            .submit(Priority::User, move |con| {
                let l: String = con.query_row("SELECT id FROM labels WHERE name='Ліс'", [], |r| r.get(0))?;
                skrynia_store::upgrade::add_alias(con, &l, "Forest", 1)?;
                con.execute("DELETE FROM file_labels WHERE label_id=? AND file_id=?", params![l, b])?;
                Ok(l)
            })
            .wait()
            .unwrap();
        let before = |core: &Core| {
            let (sea, forest) = (sea.clone(), forest.clone());
            core.writer()
                .submit(Priority::User, move |con| {
                    let mut out = Vec::new();
                    for l in [&sea, &forest] {
                        let name: Option<String> =
                            con.query_row("SELECT name FROM labels WHERE id=?", [l], |r| r.get(0)).ok();
                        let mut st = con.prepare(
                            "SELECT file_id||':'||source||':'||value FROM file_labels WHERE label_id=? ORDER BY 1",
                        )?;
                        let files: Vec<String> =
                            st.query_map([l], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                        let mut st = con.prepare("SELECT alias FROM label_aliases WHERE label_id=? ORDER BY 1")?;
                        let al: Vec<String> = st.query_map([l], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                        out.push((name, files, al));
                    }
                    Ok(out)
                })
                .wait()
                .unwrap()
        };
        let was = before(&core);
        assert_eq!(was[1].2, vec!["Forest".to_owned()]);
        act(&core, "merge", &json!({"id": forest, "into_id": sea})).unwrap();
        let mid = before(&core);
        assert!(mid[1].0.is_none(), "the dropped label is gone after a merge");
        let back = act(&core, "undo_merge", &json!({"labels": [sea]})).unwrap();
        assert_eq!(back["label"], json!(sea));
        assert_eq!(before(&core), was, "both labels come back exactly");
        assert!(act(&core, "undo_merge", &json!({"labels": [sea]})).is_err(), "only once");
        // a later change to the kept label blocks the undo
        act(&core, "merge", &json!({"id": forest, "into_id": sea})).unwrap();
        act(&core, "rename", &json!({"id": sea, "name": "Морe"})).unwrap();
        assert!(act(&core, "undo_merge", &json!({"labels": [sea]})).is_err());
        // «Можливо, одне й те саме» on «Мітки» merges with the name he gives; «Повернути» still brings both back
        let hill = act(&core, "mark", &json!({"files": [ids[1]], "name": "Гора", "sign": 1})).unwrap()["label"]
            .as_str().unwrap().to_owned();
        act(&core, "label_pair", &json!({"a": sea, "b": hill, "act": "merge", "name": "Пейзаж"})).unwrap();
        act(&core, "undo_merge", &json!({"labels": [sea, hill]})).unwrap();
        let names = core.reader().unwrap()
            .prepare("SELECT name FROM labels WHERE id IN (?,?) ORDER BY name").unwrap()
            .query_map([&sea, &hill], |r| r.get::<_, String>(0)).unwrap().flatten().collect::<Vec<_>>();
        assert_eq!(names, vec!["Гора".to_owned(), "Морe".to_owned()]);
    }

    #[test]
    fn journal_undo_and_folders() {
        let (_d, core, ids) = archive(3);
        let root = page(&core, "folder", &json!({})).unwrap();
        assert_eq!(root["subs"][0]["name"], "Фото", "{root}");
        let f = page(&core, "folder", &json!({"path": "Фото/Похід"})).unwrap();
        assert_eq!(f["summary"]["only_here"], 3);
        assert_eq!(f["crumbs"].as_array().unwrap().len(), 2);
        act(&core, "trash", &json!({"files": [ids[0]]})).unwrap();
        let j = page(&core, "journal", &json!({})).unwrap();
        let row = j["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["action"] == "у кошик")
            .cloned()
            .unwrap();
        assert_eq!(row["can_undo"], true, "{j}");
        act(&core, "undo", &json!({"id": row["id"]})).unwrap();
        let j = page(&core, "journal", &json!({})).unwrap();
        let again = j["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == row["id"])
            .cloned()
            .unwrap();
        assert_eq!(again["undone"], true);
        let forgot = act(&core, "forget_folder", &json!({"path": "Фото/Похід"})).unwrap();
        assert!(forgot["journal"].as_i64().is_some());
        let s = page(&core, "service", &json!({})).unwrap();
        assert_eq!(s["total"], 0);
    }

    #[test]
    fn trash_and_duplicates() {
        let (_d, core, ids) = archive(3);
        act(&core, "trash", &json!({"files": [ids[1]]})).unwrap();
        let t = page(&core, "trash", &json!({})).unwrap();
        assert_eq!(t["total"], 1);
        assert_eq!(t["files"][0]["why"], "у кошику");
        assert_eq!(
            page(&core, "trash", &json!({"source": "auto"})).unwrap()["total"],
            0
        );
        let d = page(&core, "dups", &json!({})).unwrap();
        assert!(d["proposed"].is_array() && d["places"].is_array(), "{d}");
    }

    /// One group of duplicates moves between the tabs by what the user does, never by itself:
    /// «Це навмисно» puts it in «Погоджені», a file in the bin shows under «Видалені» too, and a new
    /// file joining the group brings it back to «Пропозиції».
    #[test]
    fn duplicate_tabs() {
        let (_d, core, ids) = archive(4);
        let (ids2, sizes) = (ids.clone(), [300i64, 500, 200, 400]);
        let group = core
            .writer()
            .submit(Priority::User, move |con| {
                for (k, f) in ids2.iter().enumerate() {
                    con.execute(
                        "UPDATE files SET size=?, added_at=? WHERE id=?",
                        params![sizes[k], format!("2026-12-0{}", k + 1), f],
                    )?;
                }
                let lid = label_id(con, "similar", "Схожі · 2024-05-01 10:01", None, None, None, Scope::Own)?;
                for f in &ids2[..3] {
                    assign(con, f, &lid, "model", &Assign {
                        model: "dups", confidence: 1.0, value: Some(json!({"як": "копія"})), ..Default::default()
                    })?;
                }
                Ok(lid)
            })
            .wait()
            .unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["totals"]["proposed"], 1, "{d}");
        let files: Vec<&str> = d["proposed"][0]["files"].as_array().unwrap().iter()
            .map(|f| f["id"].as_str().unwrap()).collect();
        assert_eq!(files, vec![ids[2].as_str(), ids[1].as_str(), ids[0].as_str()], "newest first");
        assert_eq!(d["bytes"], 300 + 200, "all but the largest");
        assert_eq!(d["agreed_bytes"], 0);

        act(&core, "keep_all", &json!({"group": group})).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!((d["totals"]["proposed"].as_i64(), d["totals"]["agreed"].as_i64()), (Some(0), Some(1)), "{d}");
        assert_eq!(d["agreed_bytes"], d["bytes"]);

        // a file put in the bin from an agreed group: the group stays agreed and shows under «Видалені»
        act(&core, "trash", &json!({"files": [ids[2]]})).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["totals"]["agreed"], 1, "{d}");
        assert_eq!(d["totals"]["deleted"], 1);
        let gone: Vec<bool> = d["deleted"][0]["files"].as_array().unwrap().iter()
            .map(|f| f["trashed"].as_bool().unwrap()).collect();
        assert_eq!(gone, vec![true, false, false], "{d}");
        assert_eq!(d["bin_bytes"], 200);

        // a new file in the group: back to «Пропозиції»
        let (g, f) = (group.clone(), ids[3].clone());
        core.writer()
            .submit(Priority::User, move |con| {
                assign(con, &f, &g, "model", &Assign {
                    model: "dups", confidence: 1.0, value: Some(json!({"як": "копія"})), ..Default::default()
                })?;
                Ok(())
            })
            .wait()
            .unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!((d["totals"]["proposed"].as_i64(), d["totals"]["agreed"].as_i64()), (Some(1), Some(0)), "{d}");
        assert_eq!(d["proposed"][0]["files"][0]["id"], ids[3].as_str(), "the new file on top");

        act(&core, "restore", &json!({"files": [ids[2]]})).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["totals"]["deleted"], 0, "{d}");
    }

    /// «Це не дублікати» takes a group away for good (the files stay), a later real copy of one of its
    /// files makes a group with that file only, «Знову шукати дублі» takes the answer back, and every
    /// answer is kept for the model in the service folder.
    #[test]
    fn not_duplicates_and_learning() {
        let (dir, core, ids) = archive(3);
        let ids2 = ids.clone();
        core.writer()
            .submit(Priority::User, move |con| {
                // a and b: close dHash, same proportions (a possible version); c: the very pixels of a
                let px = ["pa", "pb", "pc"];
                let dh = ["0f0f0f0f0f0f0f0f", "0f0f0f0f0f0f0f0e", "f0f0f0f0f0f0f0f0"];
                for (k, f) in ids2.iter().enumerate() {
                    con.execute(
                        "UPDATE files SET pixel_hash=?, dhash=?, width=4000, height=3000 WHERE id=?",
                        params![px[k], dh[k], f],
                    )?;
                }
                Ok(())
            })
            .wait()
            .unwrap();
        skrynia_import::dups::refresh(core.writer()).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["totals"]["proposed"], 1, "{d}");
        let g = d["proposed"][0]["group"].as_str().unwrap().to_owned();
        assert_eq!(d["proposed"][0]["exact"], false);
        assert!(d["proposed"][0]["sure"].as_f64().unwrap() > 0.5, "{d}");

        act(&core, "not_dups", &json!({"group": g})).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!((d["totals"]["proposed"].as_i64(), d["totals"]["agreed"].as_i64()), (Some(0), Some(0)), "{d}");
        assert_eq!(d["bytes"], 0, "not counted as room taken");
        let m = Model::load(dir.path());
        assert_eq!((m.examples.len(), m.examples[0].y), (1, 0.0));
        assert_eq!(crate::browse::file(&core, &ids[1]).unwrap()["apart"], true);
        assert_eq!(crate::browse::file(&core, &ids[2]).unwrap()["apart"], false);
        skrynia_import::dups::refresh(core.writer()).unwrap();
        assert_eq!(page(&core, "dups", &json!({})).unwrap()["totals"]["proposed"], 0);

        // a real copy of a: a group of a and the copy only, which the search cannot have got wrong
        let c = ids[2].clone();
        core.writer()
            .submit(Priority::User, move |con| {
                con.execute(
                    "UPDATE files SET pixel_hash='pa', dhash='0f0f0f0f0f0f0f0f' WHERE id=?",
                    [&c],
                )?;
                Ok(())
            })
            .wait()
            .unwrap();
        skrynia_import::dups::refresh(core.writer()).unwrap();
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["totals"]["proposed"], 1, "{d}");
        let mut got: Vec<&str> = d["proposed"][0]["files"].as_array().unwrap().iter()
            .map(|f| f["id"].as_str().unwrap()).collect();
        got.sort();
        assert_eq!(got, vec![ids[0].as_str(), ids[2].as_str()]);
        // the same pixels, two files: «Схожі» with what differs, never «Дублікати» (the same bytes)
        assert_eq!(d["proposed"][0]["exact"], false);
        assert_eq!(d["proposed"][0]["same_picture"], true);
        assert_eq!(d["proposed"][0]["sure"], 1.0);

        // taking the answer back: all three together again, and the answer forgotten
        let back = act(&core, "dups_again", &json!({"file": ids[1]})).unwrap();
        assert_eq!(back["changed"], true);
        let d = page(&core, "dups", &json!({})).unwrap();
        assert_eq!(d["proposed"][0]["files"].as_array().unwrap().len(), 3, "{d}");
        assert!(Model::load(dir.path()).examples.is_empty());

        // «Зберегти дублікати» and a file put in the bin from a group both say "copies"
        let g = d["proposed"][0]["group"].as_str().unwrap().to_owned();
        act(&core, "trash", &json!({"files": [ids[2]], "dup_group": g})).unwrap();
        act(&core, "keep_all", &json!({"group": g})).unwrap();
        let m = Model::load(dir.path());
        assert_eq!(m.answers(), 2);
        assert!(m.examples.iter().all(|e| e.y == 1.0));
    }

    #[test]
    fn file_card_drop_date_and_similar() {
        let (_d, core, ids) = archive(3);
        let lid = act(
            &core,
            "mark",
            &json!({"files": [ids[0], ids[1]], "name": "Кіт", "sign": 1}),
        )
        .unwrap()["label"]
            .as_str()
            .unwrap()
            .to_owned();
        let c = page(&core, "file_card", &json!({"id": ids[0]})).unwrap();
        let shown: Vec<Value> = c["branches"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|b| b["labels"].as_array().unwrap().clone())
            .collect();
        let cat = shown
            .iter()
            .find(|l| l["id"] == lid.as_str())
            .cloned()
            .unwrap();
        assert_eq!(cat["ctl"], "drop", "{c}");
        assert_eq!(c["origins"][0]["name"], "1.jpg");
        assert_eq!(c["date_source"], "EXIF");
        assert!(
            c["near"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["title"] == "З тими ж мітками"),
            "{c}"
        );
        assert_eq!(c["similar"], false);
        let d = act(&core, "drop", &json!({"files": [ids[0]], "label": lid})).unwrap();
        assert_eq!(d["was"], true);
        let c = page(&core, "file_card", &json!({"id": ids[0]})).unwrap();
        assert!(!c.to_string().contains(&lid), "the label is off: {c}");
        act(
            &core,
            "undrop",
            &json!({"file": ids[0], "label": lid, "was": true}),
        )
        .unwrap();
        let c = page(&core, "file_card", &json!({"id": ids[0]})).unwrap();
        assert!(c.to_string().contains(&lid), "the label is back: {c}");
        assert!(act(
            &core,
            "set_date",
            &json!({"id": ids[0], "use": "custom", "date": "вчора"})
        )
        .is_err());
        let r = act(
            &core,
            "set_date",
            &json!({"id": ids[0], "use": "custom", "date": "2020-02-03T04:05"}),
        )
        .unwrap();
        assert_eq!(r["date"], "2020-02-03T04:05:00");
        let c = page(&core, "file_card", &json!({"id": ids[0]})).unwrap();
        assert_eq!(c["date_user"], true);
        assert_eq!(c["date_source"], "твоя дата");
        assert!(page(&core, "similar", &json!({"id": ids[0]})).is_err());
        core.writer()
            .submit(Priority::User, {
                let ids = ids.clone();
                move |con| {
                    for (k, v) in [[1.0f32, 0.0], [0.6, 0.8], [0.0, 1.0]].iter().enumerate() {
                        let blob: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
                        con.execute(
                            "INSERT INTO embeddings(file_id,model,dim,vec,created_at) VALUES(?,'clip:fake',2,?,'2026-01-01')",
                            params![ids[k], blob],
                        )?;
                    }
                    Ok(())
                }
            })
            .wait()
            .unwrap();
        let sim = page(&core, "similar", &json!({"id": ids[0]})).unwrap();
        let order: Vec<&str> = sim["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["id"].as_str().unwrap())
            .collect();
        assert_eq!(order, [ids[1].as_str(), ids[2].as_str()]);
        assert_eq!(
            page(&core, "file_card", &json!({"id": ids[0]})).unwrap()["similar"],
            true
        );
    }

    #[test]
    fn setup_page_and_install() {
        let (dir, core, _) = archive(1);
        let r = page(&core, "setup", &json!({})).unwrap();
        assert_eq!(r["parts"].as_array().unwrap().len(), 6);
        assert!(r["parts"][0]["installed"].is_null());
        let f = dir.path().join("завантажене.onnx");
        std::fs::write(&f, b"x").unwrap();
        assert!(setup_install(&core, "faces", &json!({"det": f.display().to_string()})).is_err());
        let said =
            setup_install(&core, "voice", &json!({"file": f.display().to_string()})).unwrap();
        assert!(said.contains("завантажене"), "{said}");
        let r = page(&core, "setup", &json!({})).unwrap();
        let voice = r["parts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["key"] == "voice")
            .cloned()
            .unwrap();
        assert!(voice["installed"].is_string(), "{voice}");
    }

    #[test]
    fn graph_map_view_focus_and_pair() {
        let (_d, core, ids) = archive(6);
        let v = page(&core, "graph_map", &json!({})).unwrap();
        let token = v["token"].as_str().unwrap().to_string();
        assert_eq!(v["nodes"].as_array().unwrap().len(), 6, "{v}");
        assert_eq!(v["points"].as_array().unwrap().len(), 6);
        assert_eq!(v["scores"].as_array().unwrap().len(), 6);
        let options: Vec<&str> = v["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["id"].as_str().unwrap())
            .collect();
        assert!(
            options.contains(&"all") && options.iter().any(|o| o.starts_with("raw:")),
            "{v}"
        );
        // the same token gets no nodes again, and the same layout no points
        let again = page(
            &core,
            "graph_map",
            &json!({"token": token, "positions": "all"}),
        )
        .unwrap();
        assert!(again.get("nodes").is_none() && again.get("points").is_none());
        let f = page(
            &core,
            "graph_map",
            &json!({"action": "focus", "token": token, "anchor": ids[0]}),
        )
        .unwrap();
        assert_eq!(f["scores"].as_array().unwrap().len(), 6, "{f}");
        assert!(f["scores"][0].is_null());
        let p = page(
            &core,
            "graph_map",
            &json!({"action": "pair", "token": token, "anchor": ids[0], "target": ids[1]}),
        )
        .unwrap();
        assert!(p["signals"].as_array().unwrap().len() > 5, "{p}");
        assert!(p["scores"].get("all").is_some());
        let stale = page(
            &core,
            "graph_map",
            &json!({"action": "focus", "token": "old", "anchor": ids[0]}),
        )
        .unwrap();
        assert_eq!(stale["changed"], true);
        assert!(page(&core, "graph_map", &json!({"view": "nope"})).is_err());
        let pre = page(
            &core,
            "graph_map",
            &json!({"action": "preview", "file": ids[2]}),
        )
        .unwrap();
        assert_eq!(pre["id"], ids[2], "{pre}");
    }

    #[test]
    fn stats_and_graph_votes() {
        let (_d, core, ids) = archive(6);
        let st = page(&core, "stats", &json!({})).unwrap();
        assert_eq!(st["cards"][0]["value"], 6, "{st}");
        assert_eq!(page(&core, "votes", &json!({})).unwrap()["empty"], true);
        act(&core, "regroup", &json!({})).unwrap();
        assert_eq!(page(&core, "votes", &json!({})).unwrap()["asked"], true);
        let stop = std::sync::atomic::AtomicBool::new(false);
        skrynia_review::background::run(core.writer(), &stop).unwrap();
        let v = page(&core, "votes", &json!({})).unwrap();
        assert!(v["weights"].as_array().unwrap().len() > 3, "{v}");
        assert!(v["weights"].as_array().unwrap().len() > 3, "{v}");
        // these photos have no camera, so the votes keep them apart; put two parts in by hand
        let ids2 = ids.clone();
        core.writer()
            .submit(Priority::User, move |con| {
                let raw: String = con.query_row(
                    "SELECT value FROM meta WHERE key='fusion_events'",
                    [],
                    |r| r.get(0),
                )?;
                let mut res: Value = serde_json::from_str(&raw).unwrap();
                res["groups"] = json!([[ids2[0], ids2[1], ids2[2]], [ids2[3], ids2[4]]]);
                res["sessions"] = json!([[0, 1]]);
                con.execute(
                    "UPDATE meta SET value=? WHERE key='fusion_events'",
                    [skrynia_store::dumps(&res)],
                )?;
                Ok(())
            })
            .wait()
            .unwrap();
        let v = page(&core, "votes", &json!({})).unwrap();
        let parts = v["sessions"][0]["parts"].as_array().unwrap().clone();
        assert_eq!(parts.len(), 2, "{v}");
        assert_eq!(v["sessions"][0]["count"], 5);
        let one = page(&core, "votes_part", &json!({"index": parts[0]["index"]})).unwrap();
        assert!(one["why"]["pairs"].as_u64().unwrap() > 0, "{one}");
        assert!(one["why"]["graphs"].as_array().unwrap().len() > 3);
        assert_eq!(one["why"]["pairs"], 3);
        assert_eq!(one["near"][0]["why"]["pairs"], 6, "{one}");
        assert_eq!(one["siblings"], 2);
        assert!(page(&core, "votes_part", &json!({"index": 999})).is_err());
    }

    #[test]
    fn label_switches_and_notes_list() {
        let (_d, core, ids) = archive(3);
        act(&core, "mark", &json!({"files": [ids[0]], "name": "Море", "sign": 1})).unwrap();
        let lid: String = core
            .reader()
            .unwrap()
            .query_row("SELECT CAST(id AS TEXT) FROM labels WHERE name='Море'", [], |r| r.get(0))
            .unwrap();
        let all = || crate::slices::run(&core, &json!({"filter": {"all": []}}), 50, 0).unwrap()["total"].as_i64().unwrap();
        let sea = || {
            crate::slices::run(&core, &json!({"filter": {"all": [{"label": "Море", "id": lid}]}}), 50, 0).unwrap()["total"]
                .as_i64()
                .unwrap()
        };
        assert_eq!(all(), 3);
        // «Показувати файли мітки скрізь» off: left out of «Усі файли», still there when the label is chosen
        act(&core, "hide_label", &json!({"id": lid})).unwrap();
        assert_eq!((all(), sea()), (2, 1));
        act(&core, "hide_label", &json!({"id": lid})).unwrap();
        // «18+»: hidden while «Ховати 18+» is on (on by default)
        act(&core, "label_flag", &json!({"id": lid, "flag": "nsfw", "on": true})).unwrap();
        let l = page(&core, "label", &json!({"id": lid})).unwrap();
        assert_eq!((l["nsfw"].as_bool(), l["hide_adult"].as_bool()), (Some(true), Some(true)), "{l}");
        assert_eq!((all(), sea()), (2, 1));
        act(&core, "hide_adult", &json!({"on": false})).unwrap();
        assert_eq!(all(), 3);
        assert_eq!(page(&core, "hide_adult", &json!({})).unwrap()["on"], false);
        // «Чутливе»: its files read as sensitive
        act(&core, "label_flag", &json!({"id": lid, "flag": "sensitive", "on": true})).unwrap();
        let f = crate::browse::file(&core, &ids[0]).unwrap();
        assert_eq!(f["sensitive"], true, "{f}");
        assert!(act(&core, "label_flag", &json!({"id": lid, "flag": "secret", "on": true})).is_err());
        // «Нотатки»: a note typed in Скриня is listed with its text, beside the archive's text files
        let dir = core.data.join(crate::dictate::NOTES);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Нотатка 2026-12-13 10-00.txt"), "Купити плівку\nі батарейки").unwrap();
        let n = page(&core, "notes", &json!({})).unwrap();
        let own = &n["files"][0];
        assert_eq!((own["own"].as_bool(), own["text"].as_str()), (Some(true), Some("Купити плівку\nі батарейки")), "{n}");
    }
}
