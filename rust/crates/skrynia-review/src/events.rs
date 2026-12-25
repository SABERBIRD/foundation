//! «Події» from the fused graphs (Python `events.regroup_fused`): an outing is an event, its parts are
//! sub-events (only when there are two or more). Existing events are matched by overlap, so names (the
//! user's, the vision model's) stay; old events nothing matches go, except those the user named, which
//! become the user's labels with all their files. Every membership written here is a model proposal.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{Datelike, NaiveDateTime, Timelike};
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::{params, types::Value as Sql, Connection};
use serde_json::{json, Map, Value};
use skrynia_graphs::facts::{self, LoadOptions};
use skrynia_graphs::{fusion, suggest};
use skrynia_import::names::is_generic_folder;
use skrynia_store::labels::{assign, clear_uncertain, label_id, unassign, Assign, Scope};

use crate::{label_extra, meta, object, set_label_extra, set_meta, Result};

pub const MODEL: &str = "events-v1";

struct Item {
    t: NaiveDateTime,
    rel: f64,
    series: Vec<String>,
    folders: BTreeSet<String>,
}

/// Python `datetime.fromisoformat` for the dates the archive stores.
pub fn parse_time(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    let s = s.get(..19.min(s.len())).map(|head| {
        let rest = &s[head.len()..];
        // keep fractional seconds, drop a zone suffix
        let frac: String = rest
            .strip_prefix('.')
            .map(|r| r.chars().take_while(char::is_ascii_digit).collect())
            .unwrap_or_default();
        if frac.is_empty() {
            head.to_owned()
        } else {
            format!("{head}.{frac}")
        }
    })?;
    NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S%.f"))
        .or_else(|_| {
            chrono::NaiveDate::parse_from_str(&s[..10.min(s.len())], "%Y-%m-%d")
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap_or_default())
        })
        .ok()
}

/// Python `datetime.isoformat()`.
pub fn isoformat(t: &NaiveDateTime) -> String {
    if t.nanosecond() / 1000 == 0 {
        t.format("%Y-%m-%dT%H:%M:%S").to_string()
    } else {
        format!(
            "{}.{:06}",
            t.format("%Y-%m-%dT%H:%M:%S"),
            t.nanosecond() / 1000
        )
    }
}

fn load(con: &Connection) -> Result<HashMap<String, Item>> {
    let mut items = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT id,taken_at,extra FROM files WHERE trashed_at IS NULL AND taken_at IS NOT NULL
             AND json_extract(extra,'$.project') IS NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let Some(t) = parse_time(&r.get::<_, String>(1)?) else {
                continue;
            };
            let extra = object(r.get(2)?);
            items.insert(
                r.get::<_, String>(0)?,
                Item {
                    t,
                    rel: extra
                        .get("date_reliability")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.1),
                    series: Vec::new(),
                    folders: BTreeSet::new(),
                },
            );
        }
    }
    {
        let mut st = con.prepare(
            "SELECT fl.file_id,l.name FROM label_statements fl
             JOIN label_details l ON l.id=fl.label_id JOIN label_details p ON p.id=l.parent_id
             WHERE fl.source='signal' AND p.name='Серія назви'",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            if let Some(i) = items.get_mut(&r.get::<_, String>(0)?) {
                i.series.push(r.get(1)?);
            }
        }
    }
    let mut st = con.prepare("SELECT file_id,rel FROM origins")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let rel: String = r.get(1)?;
        if let (Some(i), Some((dir, _))) =
            (items.get_mut(&r.get::<_, String>(0)?), rel.rsplit_once('/'))
        {
            i.folders.insert(dir.to_owned());
        }
    }
    Ok(items)
}

pub const MONTHS: [&str; 12] = [
    "січня",
    "лютого",
    "березня",
    "квітня",
    "травня",
    "червня",
    "липня",
    "серпня",
    "вересня",
    "жовтня",
    "листопада",
    "грудня",
];

/// «14 лютого 2020», «3–5 липня 2021», «31 жовтня – 3 грудня 2019».
pub fn human_date(lo: &NaiveDateTime, hi: &NaiveDateTime) -> String {
    let m = |t: &NaiveDateTime| MONTHS[t.month0() as usize];
    if lo.date() == hi.date() {
        format!("{} {} {}", lo.day(), m(lo), lo.year())
    } else if (lo.year(), lo.month()) == (hi.year(), hi.month()) {
        format!("{}–{} {} {}", lo.day(), hi.day(), m(lo), lo.year())
    } else if lo.year() == hi.year() {
        format!(
            "{} {} – {} {} {}",
            lo.day(),
            m(lo),
            hi.day(),
            m(hi),
            lo.year()
        )
    } else {
        format!(
            "{} {} {} – {} {} {}",
            lo.day(),
            m(lo),
            lo.year(),
            hi.day(),
            m(hi),
            hi.year()
        )
    }
}

fn last(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or(folder)
}

fn best_folder(counts: &BTreeMap<String, usize>, n: usize) -> Option<String> {
    counts
        .iter()
        .filter(|(name, c)| **c as f64 >= 0.6 * n as f64 && !is_generic_folder(name))
        .max_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)))
        .map(|(name, _)| name.clone())
}

/// The event's name: first WHAT (a folder most files share), then WHEN in words.
fn name(
    members: &[String],
    items: &HashMap<String, Item>,
) -> (String, NaiveDateTime, NaiveDateTime) {
    let ts: Vec<NaiveDateTime> = members.iter().map(|m| items[m].t).collect();
    let (lo, hi) = (
        *ts.iter().min().unwrap_or(&ts[0]),
        *ts.iter().max().unwrap_or(&ts[0]),
    );
    let when = human_date(&lo, &hi);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for m in members {
        for f in &items[m].folders {
            *counts.entry(last(f).to_owned()).or_default() += 1;
        }
    }
    let mut good = best_folder(&counts, members.len());
    if good.is_none() {
        let mut up: BTreeMap<String, usize> = BTreeMap::new();
        for m in members {
            let parents: BTreeSet<&str> = items[m]
                .folders
                .iter()
                .filter(|f| f.matches('/').count() >= 2 && !is_generic_folder(last(f)))
                .filter_map(|f| f.rsplit_once('/').map(|x| x.0))
                .collect();
            for f in parents {
                *up.entry(last(f).to_owned()).or_default() += 1;
            }
        }
        good = best_folder(&up, members.len());
    }
    let max_rel = members
        .iter()
        .map(|m| items[m].rel)
        .fold(f64::MIN, f64::max);
    if max_rel < 0.3 {
        let mut ser: IndexMap<&str, usize> = IndexMap::new();
        for m in members {
            for s in &items[m].series {
                *ser.entry(s.as_str()).or_default() += 1;
            }
        }
        let mut top: Option<(&str, usize)> = None;
        for (s, c) in &ser {
            if top.is_none_or(|t| *c > t.1) {
                top = Some((s, *c));
            }
        }
        let what = top.map_or("без дати".to_owned(), |t| {
            t.0.replace("{дата}", "").replace('#', "…")
        });
        let n = match good {
            Some(g) => format!("{what} · {g}"),
            None => what,
        };
        return (n, lo, hi);
    }
    (
        good.map_or(when.clone(), |g| format!("{g} · {when}")),
        lo,
        hi,
    )
}

fn sub_name(
    parent_lo: &NaiveDateTime,
    parent_hi: &NaiveDateTime,
    part: &[String],
    items: &HashMap<String, Item>,
) -> String {
    let ts: Vec<NaiveDateTime> = part.iter().map(|m| items[m].t).collect();
    let (lo, hi) = (
        *ts.iter().min().unwrap_or(&ts[0]),
        *ts.iter().max().unwrap_or(&ts[0]),
    );
    let day = if parent_lo.date() == parent_hi.date() {
        String::new()
    } else {
        format!("{} ", lo.format("%Y-%m-%d"))
    };
    if lo.date() == hi.date() {
        format!("{day}{}–{}", lo.format("%H:%M"), hi.format("%H:%M"))
    } else {
        format!("{} – {}", lo.format("%Y-%m-%d"), hi.format("%Y-%m-%d"))
    }
}

/// The user's label that describes exactly this part of a shoot (≥ 80% of the part, ≤ 20% of the rest).
fn label_name(con: &Connection, part: &[String], members: &[String]) -> Result<Option<String>> {
    if part.len() < 2 {
        return Ok(None);
    }
    let pset: HashSet<&String> = part.iter().collect();
    let rest = members.iter().filter(|m| !pset.contains(m)).count();
    let list = skrynia_store::dumps(&json!(members));
    let mut counts: IndexMap<String, (String, HashSet<String>, HashSet<String>)> = IndexMap::new();
    let mut st = con.prepare(
        "SELECT l.id, l.name, fl.file_id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
         WHERE l.type IN ('tag','entity','collection') AND fl.sign=1
         AND (fl.source='user' OR fl.model='suggest') AND fl.file_id IN (SELECT value FROM json_each(?))",
    )?;
    let mut rows = st.query([&list])?;
    while let Some(r) = rows.next()? {
        let fid: String = r.get(2)?;
        let c = counts
            .entry(r.get(0)?)
            .or_insert_with(|| (r.get(1).unwrap_or_default(), HashSet::new(), HashSet::new()));
        if pset.contains(&fid) {
            c.1.insert(fid);
        } else {
            c.2.insert(fid);
        }
    }
    let mut best: Option<(f64, String)> = None;
    for (name, inside, outside) in counts.into_values() {
        let cover = inside.len() as f64 / pset.len() as f64;
        let spill = if rest > 0 {
            outside.len() as f64 / rest as f64
        } else {
            0.0
        };
        if cover >= 0.8 && spill <= 0.2 && best.as_ref().is_none_or(|b| cover - spill > b.0) {
            best = Some((cover - spill, name));
        }
    }
    Ok(best.map(|b| b.1))
}

fn parent_sql(parent: Option<&str>) -> Sql {
    match parent {
        Some(p) => Sql::Text(p.to_owned()),
        None => Sql::Integer(0),
    }
}

/// Copy and version groups: file → (group, the group's main file).
fn versions(
    con: &Connection,
    include_trashed: bool,
) -> Result<HashMap<String, (String, Option<String>)>> {
    let mut out: HashMap<String, String> = HashMap::new();
    let mut mains: HashMap<String, String> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.file_id, fl.label_id, fl.value FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
             JOIN files f ON f.id=fl.file_id
             WHERE l.type IN ('copies','similar') AND fl.source='model' AND (f.trashed_at IS NULL OR ?)",
        )?;
        let mut rows = st.query([include_trashed])?;
        while let Some(r) = rows.next()? {
            let (fid, lid): (String, String) = (r.get(0)?, r.get(1)?);
            let value: Option<String> = r.get(2)?;
            if value.is_some_and(|v| v.contains("головна")) {
                mains.insert(lid.clone(), fid.clone());
            }
            out.insert(fid, lid);
        }
    }
    if include_trashed {
        let replacements: HashMap<String, String> = con
            .prepare(
                "SELECT id, json_extract(extra,'$.dedupe.лишено') FROM files
                 WHERE json_extract(extra,'$.dedupe.лишено') IS NOT NULL",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (fid, kept) in &replacements {
            let mut kept = kept.clone();
            let mut seen: HashSet<String> = [fid.clone()].into();
            while !out.contains_key(&kept)
                && replacements.contains_key(&kept)
                && !seen.contains(&kept)
            {
                seen.insert(kept.clone());
                kept = replacements[&kept].clone();
            }
            if !out.contains_key(fid) {
                let g = out.entry(kept.clone()).or_insert(kept).clone();
                out.insert(fid.clone(), g);
            }
        }
    }
    Ok(out
        .into_iter()
        .map(|(f, g)| {
            let main = mains.get(&g).cloned();
            (f, (g, main))
        })
        .collect())
}

/// Combine the graph odds with the strongest applicable «це не подія». About the very files he said it of
/// his word stands, whatever the graphs say; about other files that share some with them it is one voice.
pub fn dismissal_outweighs(
    members: &[String],
    dismissed: &[BTreeSet<String>],
    support: &BTreeMap<String, f64>,
    trust: f64,
) -> bool {
    let group: BTreeSet<&String> = members.iter().collect();
    let overlap = dismissed
        .iter()
        .filter(|d| !d.is_empty())
        .map(|past| {
            let inter = past.iter().filter(|f| group.contains(f)).count();
            let union = group.len() + past.len() - inter;
            inter as f64 / union as f64
        })
        .fold(0.0, f64::max);
    if overlap == 0.0 {
        return false;
    }
    if overlap >= 1.0 {
        return true;
    }
    let p = (group
        .iter()
        .map(|f| support.get(*f).copied().unwrap_or(0.5))
        .sum::<f64>()
        / group.len() as f64)
        .clamp(0.01, 0.99);
    (p / (1.0 - p)).powf(1.0 - overlap) <= (trust / (1.0 - trust)).powf(overlap)
}

struct Stats {
    new: usize,
    named_kept: usize,
}

struct Plan {
    members: Vec<String>,
    name: String,
    lo: NaiveDateTime,
    hi: NaiveDateTime,
}

fn drop_if_empty(con: &Connection, lid: &str) -> Result<()> {
    let kids: Vec<String> = con
        .prepare("SELECT id FROM label_details WHERE parent_id=? AND type='event'")?
        .query_map([lid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for kid in kids {
        con.execute(
            "DELETE FROM label_statements WHERE label_id=? AND source='model' AND model=?",
            params![kid, MODEL],
        )?;
        drop_if_empty(con, &kid)?;
    }
    let used = con
        .prepare("SELECT 1 FROM label_statements WHERE label_id=? AND (sign=1 OR source='user')")?
        .exists([lid])?
        || con
            .prepare("SELECT 1 FROM label_details WHERE parent_id=?")?
            .exists([lid])?;
    if !used {
        con.execute("DELETE FROM label_statements WHERE label_id=?", [lid])?;
        con.execute("DELETE FROM label_details WHERE id=?", [lid])?;
    }
    Ok(())
}

/// Remove empty leaf events that have no user statements.
pub fn drop_empty_events(con: &Connection) -> Result<usize> {
    let ids: Vec<String> = con
        .prepare(
            "SELECT id FROM label_details l WHERE type='event' AND NOT EXISTS
             (SELECT 1 FROM label_statements fl WHERE fl.label_id=l.id AND (fl.sign=1 OR fl.source='user'))
             AND NOT EXISTS (SELECT 1 FROM label_details k WHERE k.parent_id=l.id)",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for lid in &ids {
        con.execute("DELETE FROM label_statements WHERE label_id=?", [lid])?;
        con.execute("DELETE FROM label_details WHERE id=?", [lid])?;
    }
    Ok(ids.len())
}

#[allow(clippy::too_many_arguments)]
fn sync(
    con: &Connection,
    groups: &[Plan],
    parent: Option<&str>,
    best: &BTreeMap<String, f64>,
    vetoed: &HashSet<(String, String)>,
    last_batch: i64,
    stats: &mut Stats,
    vg: &HashMap<String, (String, Option<String>)>,
) -> Result<Vec<(String, Vec<String>)>> {
    let picture = |f: &str| vg.get(f).map_or_else(|| f.to_owned(), |v| v.0.clone());
    let parent_key = parent.unwrap_or("0");
    let mut rejected: HashMap<String, HashSet<String>> = HashMap::new();
    for (fid, lid) in vetoed {
        rejected
            .entry(lid.clone())
            .or_default()
            .insert(picture(fid));
    }
    let mut existing: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.label_id, fl.file_id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
             WHERE l.type='event' AND l.parent_id=?
             AND ((fl.source='model' AND fl.model=? AND fl.sign=1) OR fl.source='user')",
        )?;
        let mut rows = st.query(params![parent_sql(parent), MODEL])?;
        while let Some(r) = rows.next()? {
            existing.entry(r.get(0)?).or_default().insert(r.get(1)?);
        }
        let mut st =
            con.prepare("SELECT id FROM label_details WHERE type='event' AND parent_id=?")?;
        let mut rows = st.query([parent_sql(parent)])?;
        while let Some(r) = rows.next()? {
            existing.entry(r.get(0)?).or_default();
        }
    }
    let history: BTreeMap<String, BTreeSet<String>> = existing
        .iter()
        .map(|(l, fs)| (l.clone(), fs.iter().map(|f| picture(f)).collect()))
        .collect();
    let group_pictures: Vec<BTreeSet<String>> = groups
        .iter()
        .map(|g| g.members.iter().map(|f| picture(f)).collect())
        .collect();
    let matches = crate::matching::match_groups(&group_pictures, &history);
    let time_name = Regex::new(r"^(\d{4}-\d\d-\d\d )?\d\d:\d\d").expect("time name");
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let empty = HashSet::new();
    for (index, g) in groups.iter().enumerate() {
        let mset: BTreeSet<&String> = g.members.iter().collect();
        let mut name = g.name.clone();
        let (lid, mut ex, grew) = if let Some(lid) = matches.get(&index) {
            let ex = label_extra(con, lid)?;
            let grew = con
                .prepare(
                    "SELECT 1 FROM files WHERE batch_id > ? AND taken_at
                     BETWEEN datetime(?, '-1 day') AND datetime(?, '+1 day') LIMIT 1",
                )?
                .exists(params![
                    ex.get("last_batch").and_then(Value::as_i64).unwrap_or(0),
                    isoformat(&g.lo),
                    isoformat(&g.hi)
                ])?;
            let ai = ex
                .get("ai_title")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
            if let (Some(ai), None) = (ai, parent) {
                name = format!("{ai} · {}", human_date(&g.lo, &g.hi));
            } else if let (Some(ai), Some(_)) = (ai, parent) {
                if time_name.is_match(&name) {
                    name = ai.to_owned();
                }
            }
            let renamed = ex.get("renamed").is_some_and(crate::actions::truthy);
            let taken = con
                .prepare("SELECT 1 FROM label_details WHERE type='event' AND parent_id=? AND name=? AND id<>?")?
                .exists(params![parent_sql(parent), name, lid])?;
            if !renamed && !taken {
                con.execute(
                    "UPDATE label_details SET name=? WHERE id=?",
                    params![name, lid],
                )?;
            }
            for gone in existing[lid].iter().filter(|f| !mset.contains(f)) {
                unassign(con, gone, lid, "model", MODEL)?;
                clear_uncertain(con, gone, &format!("events:{lid}"))?;
            }
            (lid.clone(), ex, grew)
        } else {
            if parent.is_some()
                && group_pictures[index]
                    .iter()
                    .all(|p| rejected.get(parent_key).is_some_and(|r| r.contains(p)))
            {
                continue;
            }
            let base = name.clone();
            let mut k = 2;
            while con
                .prepare(
                    "SELECT 1 FROM label_details WHERE type='event' AND parent_id=? AND name=?",
                )?
                .exists(params![parent_sql(parent), name])?
            {
                name = format!("{base} ({k})");
                k += 1;
            }
            let lid = label_id(con, "event", &name, parent, None, None, Scope::Own)?;
            stats.new += 1;
            (lid, Map::new(), false)
        };
        used.insert(lid.clone());
        let blocked: HashSet<&String> = rejected
            .get(&lid)
            .unwrap_or(&empty)
            .iter()
            .chain(rejected.get(parent_key).unwrap_or(&empty))
            .collect();
        let mut confs = Vec::new();
        for m in &g.members {
            if blocked.contains(&picture(m)) {
                con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='model'", params![m, lid])?;
                clear_uncertain(con, m, &format!("events:{lid}"))?;
                continue;
            }
            let c = (best.get(m).copied().unwrap_or(0.5) * 100.0).round() / 100.0;
            let c = c.min(0.99);
            let prev = con
                .prepare("SELECT 1 FROM label_statements WHERE file_id=? AND label_id=? AND source='model' AND model=?")?
                .exists(params![m, lid, MODEL])?;
            assign(
                con,
                m,
                &lid,
                "model",
                &Assign {
                    model: MODEL,
                    confidence: c,
                    confirm: prev && grew,
                    ..Default::default()
                },
            )?;
            clear_uncertain(con, m, &format!("events:{lid}"))?;
            confs.push(c);
        }
        let mean = confs.iter().sum::<f64>() / confs.len().max(1) as f64;
        ex.insert("start".into(), json!(isoformat(&g.lo)));
        ex.insert("end".into(), json!(isoformat(&g.hi)));
        ex.insert("size".into(), json!(confs.len()));
        ex.insert("confidence".into(), json!((mean * 100.0).round() / 100.0));
        ex.insert("last_batch".into(), json!(last_batch));
        set_label_extra(con, &lid, &ex)?;
        out.push((lid, g.members.clone()));
    }
    for (lid, old) in &existing {
        if used.contains(lid) {
            continue;
        }
        if parent.is_none() {
            let named = con
                .prepare(
                    "SELECT 1 FROM label_details l WHERE l.id=? AND json_extract(l.extra,'$.renamed')
                     AND EXISTS (SELECT 1 FROM label_statements fl WHERE fl.label_id=l.id AND fl.sign=1
                     AND NOT EXISTS (SELECT 1 FROM label_statements no WHERE no.label_id=l.id
                        AND no.file_id=fl.file_id AND no.source='user' AND no.sign=-1))",
                )?
                .exists([lid])?;
            if named {
                crate::labelops::to_tag(con, lid)?;
                stats.named_kept += 1;
                continue;
            }
        }
        for m in old {
            unassign(con, m, lid, "model", MODEL)?;
            clear_uncertain(con, m, &format!("events:{lid}"))?;
        }
        drop_if_empty(con, lid)?;
    }
    Ok(out)
}

/// Agreement with today's events (pairs of files), kept with the result for «Голоси графів».
pub fn compare(con: &Connection, groups: &[Vec<String>]) -> Result<Value> {
    let mut old: HashMap<String, String> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.file_id, l.id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
             WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            old.entry(r.get(0)?).or_insert(r.get(1)?);
        }
    }
    let mut new: HashMap<String, usize> = HashMap::new();
    for (k, g) in groups.iter().enumerate() {
        for f in g {
            new.insert(f.clone(), k);
        }
    }
    fn pairs<K: std::hash::Hash + Eq>(assign: impl Iterator<Item = K>) -> usize {
        let mut by: HashMap<K, usize> = HashMap::new();
        for k in assign {
            *by.entry(k).or_default() += 1;
        }
        by.values().map(|v| v * v.saturating_sub(1) / 2).sum()
    }
    let agree = pairs(
        old.iter()
            .filter_map(|(f, o)| new.get(f).map(|n| (o.clone(), *n))),
    );
    let (po, pn) = (pairs(old.values().cloned()), pairs(new.values().copied()));
    let r = |a: usize, b: usize| {
        if b > 0 {
            json!(((a as f64 / b as f64) * 1000.0).round() / 1000.0)
        } else {
            Value::Null
        }
    };
    Ok(
        json!({"old_events": old.values().collect::<HashSet<_>>().len(), "new_events": groups.len(),
              "pairs_old": po, "pairs_new": pn, "pairs_both": agree,
              "new_also_old": r(agree, pn), "old_kept": r(agree, po)}),
    )
}

/// The heavy half of the regrouping: graphs and outings. Runs without the writer.
pub fn compute(con: &Connection) -> skrynia_store::Result<fusion::Events> {
    let mut all = facts::load(con, &LoadOptions::default())?;
    facts::fill_user_labels(con, &mut all, 1)?;
    let answers = skrynia_graphs::weigh::answers(con);
    Ok(fusion::events_with(
        &all,
        true,
        false,
        None,
        skrynia_graphs::weigh::default_combine(),
        &answers,
    ))
}

/// Write the outings as events (in one writer job). Returns what changed.
pub fn regroup(con: &Connection, res: &fusion::Events) -> Result<Value> {
    let items = load(con)?;
    let session_files: Vec<Vec<String>> = res
        .sessions
        .iter()
        .map(|ps| {
            ps.iter()
                .flat_map(|p| res.groups[*p].iter().cloned())
                .collect()
        })
        .collect();
    let mut stored = res.to_json();
    stored["compare"] = compare(con, &session_files)?;
    stored["computed"] = json!(skrynia_store::now());
    set_meta(con, "fusion_events", &stored)?;
    con.execute(
        "INSERT INTO meta(key,value) VALUES('fusion_outings_generation','1')
         ON CONFLICT(key) DO UPDATE SET value=CAST(value AS INTEGER)+1",
        [],
    )?;
    let vg = versions(con, true)?;
    let dismissed: Vec<BTreeSet<String>> = meta(con, "dismissed_events")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let last_batch: i64 =
        con.query_row("SELECT COALESCE(MAX(id), 0) FROM batches", [], |r| r.get(0))?;
    let vetoed: HashSet<(String, String)> = con
        .prepare("SELECT file_id, label_id FROM label_statements WHERE source='user' AND sign=-1")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let history = suggest::feedback(con)?;
    let mut event_ids: HashSet<String> = con
        .prepare("SELECT id FROM label_details WHERE type='event'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    event_ids.extend(
        con.prepare(
            "SELECT DISTINCT j.value FROM decisions d, json_each(d.label_uuids) j
             WHERE json_extract(d.evidence,'$.labels[0].type')='event'",
        )?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    let observations: Vec<(f64, bool, f64)> = event_ids
        .iter()
        .flat_map(|lid| {
            history
                .get(lid)
                .into_iter()
                .flatten()
                .map(|(p, a, _)| (*p, *a, 1.0))
        })
        .collect();
    let trust = suggest::learn_trust(&observations);
    let best = &res.member_support;
    // nothing is proposed until his answers have taught the graphs, and then only groups all the graphs
    // together are sure of (the user, 2026-12-14); unnamed proposals made before go with the next grouping
    let taught = res.taught;
    let mut stats = Stats {
        new: 0,
        named_kept: 0,
    };
    let mut groups = Vec::new();
    let mut parts_of: Vec<Vec<Vec<String>>> = Vec::new();
    for ps in &res.sessions {
        let parts: Vec<Vec<String>> = ps
            .iter()
            .map(|p| {
                res.groups[*p]
                    .iter()
                    .filter(|f| items.contains_key(*f))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|p: &Vec<String>| !p.is_empty())
            .collect();
        let members: Vec<String> = parts.concat();
        let pictures: HashSet<&String> = members
            .iter()
            .map(|m| vg.get(m).map_or(m, |v| &v.0))
            .collect();
        if pictures.len() < 2
            || !crate::findings::sure_of(taught, best, &members)
            || dismissal_outweighs(&members, &dismissed, best, trust)
        {
            continue;
        }
        let (n, lo, hi) = name(&members, &items);
        groups.push(Plan {
            members,
            name: n,
            lo,
            hi,
        });
        parts_of.push(parts);
    }
    let tops = sync(
        con, &groups, None, best, &vetoed, last_batch, &mut stats, &vg,
    )?;
    let files: usize = tops.iter().map(|t| t.1.len()).sum();
    let mut sub_count = 0;
    for ((lid, members), parts) in tops.iter().zip(&parts_of) {
        let mut sub = Vec::new();
        if parts.len() > 1 {
            let ex = label_extra(con, lid)?;
            let when = |k: &str| ex.get(k).and_then(Value::as_str).and_then(parse_time);
            let (Some(plo), Some(phi)) = (when("start"), when("end")) else {
                continue;
            };
            for part in parts {
                let ts: Vec<NaiveDateTime> = part.iter().map(|m| items[m].t).collect();
                let folder = name(part, &items).0;
                let folder = folder.split_once(" · ").map(|x| x.0.to_owned());
                let nm = match label_name(con, part, members)? {
                    Some(n) => n,
                    None => folder.unwrap_or_else(|| sub_name(&plo, &phi, part, &items)),
                };
                sub.push(Plan {
                    members: part.clone(),
                    name: nm,
                    lo: *ts.iter().min().unwrap_or(&plo),
                    hi: *ts.iter().max().unwrap_or(&phi),
                });
            }
        }
        sub_count += sync(
            con,
            &sub,
            Some(lid),
            best,
            &vetoed,
            last_batch,
            &mut stats,
            &vg,
        )?
        .len();
    }
    let dropped = drop_empty_events(con)?;
    Ok(
        json!({"events": tops.len(), "sub": sub_count, "new": stats.new, "files": files,
              "named_kept": stats.named_kept, "dropped_empty": dropped}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_words() {
        let t = |s: &str| parse_time(s).unwrap();
        assert_eq!(
            human_date(&t("2020-02-14T10:00:00"), &t("2020-02-14T12:00:00")),
            "14 лютого 2020"
        );
        assert_eq!(
            human_date(&t("2021-07-03T10:00:00"), &t("2021-07-05T12:00:00")),
            "3–5 липня 2021"
        );
        assert_eq!(
            human_date(&t("2019-10-31T10:00:00"), &t("2019-12-03T12:00:00")),
            "31 жовтня – 3 грудня 2019"
        );
        assert_eq!(
            human_date(&t("2019-12-31T10:00:00"), &t("2020-01-02T12:00:00")),
            "31 грудня 2019 – 2 січня 2020"
        );
        assert_eq!(
            isoformat(&t("2024-05-01T10:01:02.5+02:00")),
            "2024-05-01T10:01:02.500000"
        );
        assert_eq!(isoformat(&t("2024-05-01")), "2024-05-01T00:00:00");
    }

    #[test]
    fn dismissal() {
        let m: Vec<String> = vec!["a".into(), "b".into()];
        let d = vec![BTreeSet::from(["a".to_string(), "b".to_string()])];
        assert!(dismissal_outweighs(&m, &d, &BTreeMap::new(), 0.8));
        assert!(!dismissal_outweighs(&m, &[], &BTreeMap::new(), 0.8));
        // however sure the graphs are, and however often he disagreed with them before
        let sure = BTreeMap::from([("a".to_string(), 0.99), ("b".to_string(), 0.99)]);
        assert!(dismissal_outweighs(&m, &d, &sure, 0.2));
    }

    #[test]
    fn regroup_writes_proposals_only() {
        let (_d, mut a, _ids) = crate::testing::archive(6);
        let stats = a
            .write(|con| {
                let res = compute(con)?;
                regroup(con, &res).map_err(|e| match e {
                    crate::Error::Store(e) => e,
                    crate::Error::Refused(m) => panic!("{m}"),
                })
            })
            .unwrap();
        let con = a.connection();
        assert!(stats["events"].as_u64().is_some());
        assert_eq!(
            crate::testing::count(
                con,
                "SELECT COUNT(*) FROM file_labels WHERE source IN ('set','confirmed')"
            ),
            0
        );
    }
}
