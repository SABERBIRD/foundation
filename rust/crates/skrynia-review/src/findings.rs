//! «Знахідки»: the archive's visible labels, label and event proposals waiting for an answer, «та сама
//! річ» and possible series (Python `discoveries.collect`, without the old experiment groups).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{meta, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A label with files (the archive's or the user's).
    Label,
    /// A label proposal waiting for an answer.
    Proposal,
    /// A possible event (an event proposal).
    Event,
    /// The same thing seen in several shoots.
    Same,
    /// A possible series of visits.
    Series,
    /// One of his labels seems not to fit these files (`label`; `other` is what they look like).
    Extra,
    /// Two of his labels on nearly the same files (`label` and `other`).
    Merge,
    /// One of his labels covers two different things; `members` is the part to name apart.
    Split,
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Label => "label",
            Kind::Proposal => "proposal",
            Kind::Event => "event",
            Kind::Same => "same",
            Kind::Series => "series",
            Kind::Extra => "extra",
            Kind::Merge => "merge",
            Kind::Split => "split",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Group {
    pub key: String,
    pub name: String,
    pub reason: String,
    pub updated: String,
    pub kind: Kind,
    /// Ordered by date.
    pub members: Vec<String>,
    /// For a series: the files of each visit.
    pub visits: Vec<Vec<String>>,
    /// For a proposal: the proposed label.
    pub proposed_label: Option<String>,
    /// For a label group: the label itself.
    pub label: Option<String>,
    /// For event proposals shown as one card: the other proposed labels of the same files.
    pub also: Vec<String>,
    /// What the card asks (docs/decisions.md, the four label checks): `add` (name related files),
    /// `missing`, `extra`, `merge` or `split`.
    pub ask: &'static str,
    /// For extra and merge: the second label.
    pub other: Option<String>,
    /// The file sets to show side by side (merge: each label's files; split: what stays, what goes;
    /// extra: the label's other files, these).
    pub sets: Vec<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct FileRow {
    pub ext: String,
    pub taken_at: Option<String>,
    pub sensitive: bool,
    /// The date is only the file's modification time (when it was copied or saved), not when it was taken.
    pub mtime_date: bool,
}

pub struct Findings {
    pub files: HashMap<String, FileRow>,
    pub groups: IndexMap<String, Group>,
}

/// Files of labels the user hid «звідусіль, допоки не перемкну» (and of their sub-labels). Display only.
pub fn hidden(con: &Connection) -> Result<HashSet<String>> {
    Ok(con
        .prepare(
            "WITH RECURSIVE h(id) AS (
               SELECT id FROM label_details WHERE json_extract(extra, '$.hidden') = 1
               UNION SELECT l.id FROM label_details l JOIN h ON l.parent_id = h.id)
             SELECT DISTINCT fl.file_id FROM applied_statements fl JOIN h ON h.id = fl.label_id
             WHERE fl.sign = 1",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn sha(text: &str) -> String {
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    format!("{:x}", h.finalize())
}

/// `json.dumps` of a list of lists of strings with Python's default separators (keys match the old app).
fn py_dumps(visits: &[Vec<String>]) -> String {
    let inner: Vec<String> = visits
        .iter()
        .map(|v| {
            let items: Vec<String> = v
                .iter()
                .map(|s| Value::String(s.clone()).to_string())
                .collect();
            format!("[{}]", items.join(", "))
        })
        .collect();
    format!("[{}]", inner.join(", "))
}

/// Whether the archive may propose a group of files yet (the user, 2026-12-14): nothing until his answers
/// and his own labels have taught the graphs, and then a group only when all the graphs together are sure of it. The groups
/// are never made by one graph (day, month, camera …) alone: every graph votes in the fused model.
pub struct Sure {
    pub taught: bool,
    support: HashMap<String, f64>,
}

impl Sure {
    pub fn read(con: &Connection) -> Result<Sure> {
        let events = meta(con, "fusion_events")?;
        // taught by his answers, or by his own labels when the graphs were last put together
        let taught = events.as_ref().and_then(|v| v.get("taught")).and_then(Value::as_bool) == Some(true)
            || skrynia_graphs::weigh::taught(&skrynia_graphs::weigh::answers(con));
        let support = events
            .and_then(|v| v.get("member_support").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Ok(Sure { taught, support })
    }

    /// The mean of the members' support from the fused graphs is at least `weigh::SURE`.
    pub fn holds(&self, members: &[String]) -> bool {
        sure_of(self.taught, &self.support, members)
    }
}

/// `Sure::holds` on its parts (the grouping uses it while it writes).
pub fn sure_of(taught: bool, support: &impl SupportOf, members: &[String]) -> bool {
    if !taught || members.is_empty() {
        return false;
    }
    let total: f64 = members.iter().map(|m| support.support(m)).sum();
    total / members.len() as f64 >= skrynia_graphs::weigh::SURE
}

/// A member's support from the fused graphs (0 when unknown).
pub trait SupportOf {
    fn support(&self, id: &str) -> f64;
}
impl SupportOf for HashMap<String, f64> {
    fn support(&self, id: &str) -> f64 {
        self.get(id).copied().unwrap_or(0.0)
    }
}
impl SupportOf for std::collections::BTreeMap<String, f64> {
    fn support(&self, id: &str) -> f64 {
        self.get(id).copied().unwrap_or(0.0)
    }
}

pub fn collect(con: &Connection, hidden: &HashSet<String>) -> Result<Findings> {
    let sure = Sure::read(con)?;
    let mut files: HashMap<String, FileRow> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT id,ext,taken_at,sensitive,date_source FROM files WHERE trashed_at IS NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: String = r.get(0)?;
            if !hidden.contains(&id) {
                files.insert(
                    id,
                    FileRow {
                        ext: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                        taken_at: r.get(2)?,
                        sensitive: r.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                        mtime_date: r
                            .get::<_, Option<String>>(4)?
                            .is_none_or(|d| d == "mtime" || d.is_empty()),
                    },
                );
            }
        }
    }
    let mut groups: IndexMap<String, Group> = IndexMap::new();
    {
        let mut st = con.prepare(
            "SELECT l.id, coalesce(n.name,l.name), l.updated_at, fl.file_id, max(fl.updated_at),
                    max(fl.user_id=1 AND fl.attribution='user' AND fl.source IN ('set','confirmed'))
             FROM labels l JOIN applied_file_labels fl ON fl.label_id=l.id
             LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=1
             WHERE l.service=0 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
             AND fl.value>0 AND NOT EXISTS (
                 SELECT 1 FROM file_labels veto WHERE veto.label_id=l.id AND veto.file_id=fl.file_id
                 AND veto.user_id=1 AND veto.source IN ('set','confirmed') AND veto.value<0)
             GROUP BY l.id, fl.file_id",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let fid: String = r.get(3)?;
            if !files.contains_key(&fid) {
                continue;
            }
            let lid: String = r.get(0)?;
            let g = groups.entry(lid.clone()).or_insert_with(|| Group {
                key: lid.clone(),
                name: r.get(1).unwrap_or_default(),
                reason: "Знайдено архівом".into(),
                updated: r.get(2).unwrap_or_default(),
                kind: Kind::Label,
                members: Vec::new(),
                visits: Vec::new(),
                proposed_label: None,
                label: Some(lid.clone()),
                also: Vec::new(),
                ask: "add",
                other: None,
                sets: Vec::new(),
            });
            g.members.push(fid);
            let applied: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
            if applied > g.updated {
                g.updated = applied;
            }
            if r.get::<_, Option<i64>>(5)?.unwrap_or(0) != 0 {
                g.reason = "Є твої позначки".into();
            }
        }
    }
    let mut pending: IndexMap<String, Group> = IndexMap::new();
    {
        let mut st = con.prepare(
            "SELECT c.label_id, l.name, l.type, c.file_id, c.updated_at FROM finding_candidates c
             JOIN label_details l ON l.id=c.label_id
             WHERE (l.level='shared' OR l.author IS NULL OR l.author=1)
               AND NOT (l.type='event' AND EXISTS (SELECT 1 FROM label_details p
                                                   WHERE p.id=l.parent_id AND p.type='event'))
               AND NOT EXISTS (SELECT 1 FROM previously_adopted_events h
                               WHERE h.label_id=c.label_id AND h.file_id=c.file_id)
               AND NOT EXISTS (SELECT 1 FROM applied_file_labels a
                               WHERE a.file_id=c.file_id AND a.label_id=c.label_id
                                 AND (a.user_id IS NULL OR a.user_id=1))
             ORDER BY c.label_id, c.file_id",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let fid: String = r.get(3)?;
            if !files.get(&fid).is_some_and(|f| !f.sensitive) {
                continue;
            }
            let lid: String = r.get(0)?;
            let event = r.get::<_, String>(2)? == "event";
            let updated: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
            let g = pending.entry(lid.clone()).or_insert_with(|| Group {
                key: String::new(),
                name: r.get(1).unwrap_or_default(),
                reason: "Пропозиція мітки".into(),
                updated: updated.clone(),
                kind: if event { Kind::Event } else { Kind::Proposal },
                members: Vec::new(),
                visits: Vec::new(),
                proposed_label: Some(lid.clone()),
                label: None,
                also: Vec::new(),
                ask: "add",
                other: None,
                sets: Vec::new(),
            });
            if g.members.last() != Some(&fid) {
                g.members.push(fid);
            }
            if updated > g.updated {
                g.updated = updated;
            }
        }
    }
    let mut events: Vec<Group> = Vec::new();
    for (lid, mut g) in pending {
        // an event only from the dates files were copied or saved on is not an event: those dates say
        // when the files came, not when anything happened
        if g.kind == Kind::Event
            && g.members
                .iter()
                .all(|m| files.get(m).is_none_or(|f| f.mtime_date))
        {
            continue;
        }
        if g.kind == Kind::Event {
            // one or two files are not an event worth asking about
            if g.members.len() < MIN_EVENT || !sure.holds(&g.members) {
                continue;
            }
            g.name = short_name(&g.name);
            events.push(g);
            continue;
        }
        g.key = sha(&format!("proposal|{lid}|{}", g.members.join("|")));
        g.ask = "missing";
        groups.insert(g.key.clone(), g);
    }
    let mut completions: Vec<Group> = Vec::new();
    for g in merge_events(events, &files) {
        if named_already(con, &g.members, &g.updated, &mut completions)? {
            continue;
        }
        let mut lids = vec![g.proposed_label.clone().unwrap_or_default()];
        lids.extend(g.also.iter().cloned());
        let mut members = g.members.clone();
        members.sort();
        let key = sha(&format!(
            "proposal|{}|{}",
            lids.join("+"),
            members.join("|")
        ));
        groups.insert(key.clone(), Group { key, ..g });
    }
    let visible = |f: &String| files.get(f).is_some_and(|r| !r.sensitive);
    // groups the user answered «ні» on: not the same thing, not a series (a new file changes the key)
    let dismissed: HashSet<String> = con
        .prepare("SELECT substr(key, 19) FROM meta WHERE key GLOB 'dismissed_finding:*'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some(result) = meta(con, "fusion_same_thing")?.filter(|_| sure.taught) {
        let computed = result["computed"].as_str().unwrap_or("").to_owned();
        for ids in result["groups"].as_array().into_iter().flatten() {
            let ids: Vec<String> = ids
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
            let mut members: Vec<String> = ids.iter().filter(|f| visible(f)).cloned().collect();
            members.sort();
            members.dedup();
            if members.len() < 2 {
                continue;
            }
            let updated = ids
                .first()
                .and_then(|f| result["found_at"][f].as_str())
                .unwrap_or(&computed)
                .to_owned();
            let key = sha(&format!("Збіг між зйомками|{}", members.join("|")));
            if dismissed.contains(&key) || named_already(con, &members, &updated, &mut completions)?
            {
                continue;
            }
            groups.insert(
                key.clone(),
                Group {
                    key,
                    name: String::new(),
                    reason: "Схоже, пов'язані файли".into(),
                    updated,
                    kind: Kind::Same,
                    members,
                    visits: Vec::new(),
                    proposed_label: None,
                    label: None,
                    also: Vec::new(),
                    ask: "add",
                    other: None,
                    sets: Vec::new(),
                },
            );
        }
    }
    if let Some(result) = meta(con, "fusion_series")?.filter(|_| sure.taught) {
        let named: HashSet<String> = con
            .prepare("SELECT key FROM meta WHERE key GLOB 'named_series:*'")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for proposal in result["groups"].as_array().into_iter().flatten() {
            let mut visits: Vec<Vec<String>> = proposal["visits"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| {
                    let mut ids: Vec<String> = v
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|x| x.as_str().map(str::to_owned))
                        .filter(|f| visible(f))
                        .collect();
                    ids.sort();
                    ids
                })
                .filter(|v| !v.is_empty())
                .collect();
            visits.sort();
            if visits.len() < 2
                || !separate_in_time(&visits, &files)
                || named_already(
                    con,
                    &visits.concat(),
                    proposal["found"].as_str().unwrap_or(""),
                    &mut completions,
                )?
            {
                continue;
            }
            let key = sha(&format!("series|{}", py_dumps(&visits)));
            if named.contains(&format!("named_series:{key}")) || dismissed.contains(&key) {
                continue;
            }
            groups.insert(
                key.clone(),
                Group {
                    key,
                    name: String::new(),
                    reason: "Схоже, пов'язані файли".into(),
                    updated: proposal["found"].as_str().unwrap_or("").to_owned(),
                    kind: Kind::Series,
                    members: visits.concat(),
                    visits,
                    proposed_label: None,
                    label: None,
                    also: Vec::new(),
                    ask: "add",
                    other: None,
                    sets: Vec::new(),
                },
            );
        }
    }
    label_checks(con, &files, &mut groups, &mut completions)?;
    // one «бракує мітки» card per label
    let mut joined: Vec<Group> = Vec::new();
    for g in completions {
        match joined
            .iter_mut()
            .find(|j| j.proposed_label == g.proposed_label)
        {
            Some(j) => {
                for m in g.members {
                    if !j.members.contains(&m) {
                        j.members.push(m);
                    }
                }
                if g.updated < j.updated {
                    j.updated = g.updated;
                }
            }
            None => joined.push(g),
        }
    }
    for mut g in joined {
        g.members.retain(|f| visible(f));
        let lid = g.proposed_label.clone().unwrap_or_default();
        // the archive may already propose this label for these files: one card is enough
        let asked = groups.values().any(|o| {
            o.proposed_label.as_deref() == Some(lid.as_str())
                && o.members.iter().any(|m| g.members.contains(m))
        });
        if g.members.is_empty() || asked {
            continue;
        }
        g.members.sort();
        g.key = sha(&format!("complete|{lid}|{}", g.members.join("|")));
        groups.entry(g.key.clone()).or_insert(g);
    }
    for g in groups.values_mut() {
        g.members.sort_by(|a, b| {
            let ka = files
                .get(a)
                .and_then(|r| r.taken_at.clone())
                .unwrap_or_default();
            let kb = files
                .get(b)
                .and_then(|r| r.taken_at.clone())
                .unwrap_or_default();
            ka.cmp(&kb).then(a.cmp(b))
        });
    }
    Ok(Findings { files, groups })
}

/// His labels and his «ні»: label → files, for the checks to see what he has answered since they ran.
struct Said {
    yes: HashMap<String, HashSet<String>>,
    no: HashMap<String, HashSet<String>>,
    names: HashMap<String, String>,
}

fn said(con: &Connection) -> Result<Said> {
    let mut out = Said {
        yes: HashMap::new(),
        no: HashMap::new(),
        names: HashMap::new(),
    };
    let mut st = con.prepare(
        "SELECT s.file_id, s.label_id, s.value, coalesce(pn.name, l.name, '')
         FROM trusted_label_statements s JOIN labels l ON l.id = s.label_id
         LEFT JOIN personal_label_names pn ON pn.label_id = l.id AND pn.user_id = 1
         WHERE s.user_id = 1 AND l.service = 0
           AND (l.level = 'shared' OR l.author IS NULL OR l.author = 1)",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let (f, l, v): (String, String, f64) = (r.get(0)?, r.get(1)?, r.get(2)?);
        out.names.insert(l.clone(), r.get(3)?);
        if v > 0.0 {
            out.yes.entry(l).or_default().insert(f);
        } else if v < 0.0 {
            out.no.entry(l).or_default().insert(f);
        }
    }
    Ok(out)
}

/// The four label checks the background found (meta `label_checks`, skrynia_graphs::labelcheck), as
/// they stand now: a file he answered about since then is left out, a card with nothing left goes.
fn label_checks(
    con: &Connection,
    files: &HashMap<String, FileRow>,
    groups: &mut IndexMap<String, Group>,
    completions: &mut Vec<Group>,
) -> Result<()> {
    let Some(result) = meta(con, "label_checks")? else {
        return Ok(());
    };
    let said = said(con)?;
    let distinct: HashSet<Vec<String>> = meta(con, "labels_distinct")?
        .and_then(|v| serde_json::from_value::<Vec<Vec<String>>>(v).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|mut p| {
            p.sort();
            p
        })
        .collect();
    let kept: HashMap<String, HashSet<String>> = meta(con, "label_checks_kept")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let split_no: HashMap<String, usize> = meta(con, "label_checks_split_no")?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let visible = |f: &String| files.get(f).is_some_and(|r| !r.sensitive);
    let empty = HashSet::new();
    let ids = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .filter(|f| visible(f))
            .collect()
    };
    for c in result["checks"].as_array().into_iter().flatten() {
        let ask = c["ask"].as_str().unwrap_or("");
        let label = c["label"].as_str().unwrap_or("").to_owned();
        let other = c["other"].as_str().map(str::to_owned);
        let found = c["found"]
            .as_str()
            .or(result["computed"].as_str())
            .unwrap_or("")
            .to_owned();
        let has = said.yes.get(&label).unwrap_or(&empty);
        let Some(name) = said.names.get(&label).cloned() else {
            continue;
        };
        if has.is_empty() {
            continue;
        }
        let sets: Vec<Vec<String>> = c["sets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(&ids)
            .collect();
        let mut members = ids(&c["files"]);
        let (kind, reason, ask) = match ask {
            "missing" => {
                let no = said.no.get(&label).unwrap_or(&empty);
                members.retain(|f| !has.contains(f) && !no.contains(f));
                if members.is_empty() {
                    continue;
                }
                completions.push(Group {
                    key: String::new(),
                    name,
                    reason: "Бракує мітки".into(),
                    updated: found,
                    kind: Kind::Proposal,
                    members,
                    visits: Vec::new(),
                    proposed_label: Some(label),
                    label: None,
                    also: Vec::new(),
                    ask: "missing",
                    other: None,
                    sets: Vec::new(),
                });
                continue;
            }
            "extra" => {
                let k = kept.get(&label).unwrap_or(&empty);
                members.retain(|f| has.contains(f) && !k.contains(f));
                (Kind::Extra, "Зайва мітка", "extra")
            }
            "merge" => {
                let Some(o) = &other else { continue };
                let mut pair = vec![label.clone(), o.clone()];
                pair.sort();
                if distinct.contains(&pair) || said.yes.get(o).is_none_or(HashSet::is_empty) {
                    continue;
                }
                (Kind::Merge, "Злити мітки", "merge")
            }
            "split" => {
                if split_no
                    .get(&label)
                    .is_some_and(|&n| (has.len() as f64) < n as f64 * 1.2)
                {
                    continue;
                }
                members.retain(|f| has.contains(f));
                (Kind::Split, "Розділити мітку", "split")
            }
            _ => continue,
        };
        if members.is_empty() {
            continue;
        }
        let mut sorted = members.clone();
        sorted.sort();
        let key = sha(&format!(
            "check|{ask}|{label}|{}|{}",
            other.clone().unwrap_or_default(),
            sorted.join("|")
        ));
        let sets = sets
            .into_iter()
            .map(|mut s| {
                if ask != "merge" {
                    // what is asked about is the last set; the other set is the label's files without it
                    s.retain(|f| has.contains(f));
                }
                s
            })
            .collect();
        groups.insert(
            key.clone(),
            Group {
                key,
                name,
                reason: reason.into(),
                updated: found,
                kind,
                members,
                visits: Vec::new(),
                proposed_label: None,
                label: Some(label),
                also: Vec::new(),
                ask,
                other,
                sets,
            },
        );
    }
    Ok(())
}

/// A series is visits on different days: when two of them share a stretch of time (by the dates the
/// files were taken; a date that is only when a file was copied does not count), they are one outing
/// cut in two, not a series, and nothing is offered.
fn separate_in_time(visits: &[Vec<String>], files: &HashMap<String, FileRow>) -> bool {
    let mut spans: Vec<(String, String)> = visits
        .iter()
        .filter_map(|v| {
            let mut t: Vec<&str> = v
                .iter()
                .filter_map(|f| files.get(f))
                .filter(|r| !r.mtime_date)
                .filter_map(|r| r.taken_at.as_deref())
                .collect();
            t.sort();
            Some((t.first()?.to_string(), t.last()?.to_string()))
        })
        .collect();
    spans.sort();
    spans.windows(2).all(|w| w[0].1 < w[1].0)
}

/// The user has named the group already: one of his labels is on nearly all of its files (nine in ten
/// or more), so asking him to name it again, as an event, the same thing or a series, would only ask
/// for what he did. When a few files still lack that label (and he has said nothing about it on them),
/// the one question left is whether to add it to them: that proposal goes into `completions`.
fn named_already(
    con: &Connection,
    members: &[String],
    updated: &str,
    completions: &mut Vec<Group>,
) -> Result<bool> {
    if members.is_empty() {
        return Ok(false);
    }
    let all = serde_json::to_string(members).unwrap_or_default();
    let top: Option<(String, i64, String)> = con
        .query_row(
            "SELECT s.label_id, COUNT(DISTINCT s.file_id) AS n,
                    coalesce(pn.name, l.name, '')
             FROM trusted_label_statements s
             JOIN labels l ON l.id = s.label_id
             LEFT JOIN personal_label_names pn ON pn.label_id = l.id AND pn.user_id = 1
             JOIN json_each(?1) j ON j.value = s.file_id
             WHERE s.value > 0 AND s.user_id = 1 AND l.service = 0
               AND (l.level = 'shared' OR l.author IS NULL OR l.author = 1)
             GROUP BY s.label_id ORDER BY n DESC, s.label_id LIMIT 1",
            [&all],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((lid, most, name)) = top else {
        return Ok(false);
    };
    if most * 10 < members.len() as i64 * 9 {
        return Ok(false);
    }
    // files he has not answered about this label either way
    let missing: Vec<String> = con
        .prepare(
            "SELECT j.value FROM json_each(?1) j
             WHERE NOT EXISTS (SELECT 1 FROM trusted_label_statements s
                               WHERE s.file_id = j.value AND s.label_id = ?2 AND s.user_id = 1)",
        )?
        .query_map(rusqlite::params![&all, &lid], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if !missing.is_empty() {
        completions.push(Group {
            key: String::new(),
            name,
            reason: "Бракує мітки".into(),
            updated: updated.to_owned(),
            kind: Kind::Proposal,
            members: missing,
            visits: Vec::new(),
            proposed_label: Some(lid),
            label: None,
            also: Vec::new(),
            ask: "missing",
            other: None,
            sets: Vec::new(),
        });
    }
    Ok(true)
}

/// Fewer files than this are not offered as an event.
pub const MIN_EVENT: usize = 3;

/// An event's name for people: what it is, without the date (shown on its own line), the «(2)» the
/// archive adds to tell same-named events apart, or a year or date in front of a folder name
/// («2024-Говерла» → «Говерла»). Empty when the name was only a date.
pub fn short_name(name: &str) -> String {
    let what = name.split(" · ").next().unwrap_or(name).trim();
    let what = regex::Regex::new(r"\s*\(\d+\)$")
        .expect("number")
        .replace(what, "");
    let what = regex::Regex::new(r"^\d{4}([-.]\d{1,2}){0,2}[\s_.-]+")
        .expect("date prefix")
        .replace(&what, "");
    let what = what.trim();
    // a name that is only a date in words («20–27 грудня 2023», «14 липня 2024»)
    let only_date = regex::Regex::new(r"^[\d\s–.-]+[\p{L}]*\s*\d{4}$").expect("date name");
    if what.is_empty()
        || what
            .chars()
            .all(|c| c.is_ascii_digit() || " .–-".contains(c))
        || only_date.is_match(what)
    {
        String::new()
    } else {
        what.to_owned()
    }
}

/// Event proposals about the same thing become one card: the same name and days that overlap or touch,
/// or shared files. Nothing is applied here; the card's answer goes to every label in it.
fn merge_events(mut events: Vec<Group>, files: &HashMap<String, FileRow>) -> Vec<Group> {
    use chrono::NaiveDate;
    let days = |g: &Group| -> Option<(NaiveDate, NaiveDate)> {
        let ds: Vec<NaiveDate> = g
            .members
            .iter()
            .filter_map(|m| files.get(m)?.taken_at.as_deref())
            .filter_map(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok())
            .collect();
        Some((*ds.iter().min()?, *ds.iter().max()?))
    };
    events.sort_by(|a, b| (days(a), &a.proposed_label).cmp(&(days(b), &b.proposed_label)));
    let mut out: Vec<Group> = Vec::new();
    for g in events {
        let (gd, gset): (_, HashSet<&String>) = (days(&g), g.members.iter().collect());
        let near = out.iter().position(|o| {
            let shared = o.members.iter().any(|m| gset.contains(m));
            let close = !g.name.is_empty()
                && o.name == g.name
                && match (days(o), gd) {
                    (Some((alo, ahi)), Some((blo, bhi))) => {
                        blo <= ahi + chrono::Days::new(1) && alo <= bhi + chrono::Days::new(1)
                    }
                    _ => false,
                };
            shared || close
        });
        match near {
            Some(i) => {
                let o = &mut out[i];
                for m in g.members {
                    if !o.members.contains(&m) {
                        o.members.push(m);
                    }
                }
                o.also.extend(g.proposed_label);
                o.also.extend(g.also);
                if g.updated > o.updated {
                    o.updated = g.updated;
                }
                if o.name.is_empty() {
                    o.name = g.name;
                }
            }
            None => out.push(g),
        }
    }
    out
}

/// Groups ordered for the page: `date` (when it happened, newest first), `recent` (found last first),
/// `large` or `small`.
pub fn ranked<'a>(f: &'a Findings, order: &str) -> Vec<&'a Group> {
    let mut out: Vec<&Group> = f.groups.values().collect();
    out.sort_by(|a, b| (&b.updated, &b.key).cmp(&(&a.updated, &a.key)));
    let when = |g: &Group| {
        g.members
            .last()
            .and_then(|m| f.files.get(m))
            .and_then(|r| r.taken_at.clone())
            .unwrap_or_default()
    };
    match order {
        "date" => out.sort_by_key(|g| std::cmp::Reverse(when(g))),
        "large" => out.sort_by_key(|g| std::cmp::Reverse(g.members.len())),
        "small" => out.sort_by_key(|a| a.members.len()),
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::{mark, review_finding, Target};
    use crate::testing::{archive, count};
    use skrynia_store::labels::{assign, label_id, Assign, Scope};

    #[test]
    fn short_event_names() {
        assert_eq!(short_name("Шрайк · 2–8 березня 2025"), "Шрайк");
        assert_eq!(short_name("Шрайк (2)"), "Шрайк");
        assert_eq!(short_name("2024-Говерла · 14 липня 2024"), "Говерла");
        assert_eq!(short_name("2024-05-31 Море"), "Море");
        assert_eq!(short_name("20–27 грудня 2023"), "");
        assert_eq!(short_name("14 липня 2024"), "");
        assert_eq!(short_name("Кіт Мурчик"), "Кіт Мурчик");
    }

    #[test]
    fn keys_like_python() {
        assert_eq!(
            py_dumps(&[vec!["a".into(), "b".into()], vec!["c".into()]]),
            r#"[["a", "b"], ["c"]]"#
        );
    }

    #[test]
    fn a_series_is_separate_days_he_has_not_named() {
        let (_d, mut a, ids) = archive(4);
        let series = |a: &mut skrynia_store::Archive, days: [&str; 4], source: &str| {
            let visits = serde_json::json!({"groups": [{"visits": [[ids[0], ids[1]], [ids[2], ids[3]]], "found": "2026-01-01"}]});
            a.write(|con| {
                for (f, d) in ids.iter().zip(days) {
                    con.execute(
                        "UPDATE files SET taken_at=?, date_source=? WHERE id=?",
                        [d, source, f.as_str()],
                    )?;
                }
                con.execute(
                    "INSERT OR REPLACE INTO meta(key,value) VALUES('fusion_series',?)",
                    [visits.to_string()],
                )?;
                crate::testing::teach(con);
                Ok(())
            })
            .unwrap();
            collect(a.connection(), &HashSet::new())
                .unwrap()
                .groups
                .values()
                .any(|g| g.kind == Kind::Series)
        };
        let apart = [
            "2026-11-28T10:00:00",
            "2026-11-28T12:00:00",
            "2026-12-05T10:00:00",
            "2026-12-05T11:00:00",
        ];
        assert!(series(&mut a, apart, "exif"));
        // the two parts share days (28→30 and 29→30): one outing cut in two, not a series
        let overlap = [
            "2026-11-28T10:00:00",
            "2026-11-30T12:00:00",
            "2026-11-29T10:00:00",
            "2026-11-30T11:00:00",
        ];
        assert!(!series(&mut a, overlap, "exif"));
        // dates that are only when the files were copied say nothing either way
        assert!(series(&mut a, overlap, "mtime"));
        // his own label on the files: nothing to ask him to name
        a.write(|con| {
            mark(con, None, &ids, Target::Name("Шрайк"), "tag", 1, false).unwrap();
            Ok(())
        })
        .unwrap();
        assert!(!series(&mut a, apart, "exif"));
    }

    #[test]
    fn a_group_he_named_asks_only_for_the_files_left() {
        let (_d, mut a, ids) = archive(10);
        let groups =
            serde_json::json!({"computed": "2026-01-01", "groups": [ids.clone()]}).to_string();
        a.write(|con| {
            crate::testing::teach(con);
            con.execute(
                "INSERT INTO meta(key,value) VALUES('fusion_same_thing',?)",
                [&groups],
            )?;
            mark(
                con,
                None,
                &ids[..9],
                Target::Name("Рюкзак"),
                "tag",
                1,
                false,
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        assert!(f.groups.values().all(|g| g.kind != Kind::Same));
        let ask: Vec<&Group> = f
            .groups
            .values()
            .filter(|g| g.kind == Kind::Proposal)
            .collect();
        assert_eq!(ask.len(), 1);
        assert_eq!(ask[0].members, vec![ids[9].clone()]);
        assert_eq!(ask[0].name, "Рюкзак");
        let key = ask[0].key.clone();
        // «так» puts his label on the one file left; then nothing is asked any more
        a.write(|con| {
            review_finding(con, None, &key, "all", &[]).unwrap();
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        assert!(f.groups.values().all(|g| g.kind == Kind::Label));
        // «ні» on the file left is remembered too: the group is not offered again
        let (_d, mut a, ids) = archive(10);
        a.write(|con| {
            crate::testing::teach(con);
            con.execute(
                "INSERT INTO meta(key,value) VALUES('fusion_same_thing',?)",
                [
                    &serde_json::json!({"computed": "2026-01-01", "groups": [ids.clone()]})
                        .to_string(),
                ],
            )?;
            mark(
                con,
                None,
                &ids[..9],
                Target::Name("Рюкзак"),
                "tag",
                1,
                false,
            )
            .unwrap();
            Ok(())
        })
        .unwrap();
        let key = collect(a.connection(), &HashSet::new())
            .unwrap()
            .groups
            .values()
            .find(|g| g.kind == Kind::Proposal)
            .unwrap()
            .key
            .clone();
        a.write(|con| {
            review_finding(con, None, &key, "reject", &[]).unwrap();
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        assert!(f.groups.values().all(|g| g.kind == Kind::Label));
    }

    #[test]
    fn a_dismissed_same_thing_stays_away() {
        let (_d, mut a, ids) = archive(2);
        let groups =
            serde_json::json!({"computed": "2026-01-01", "groups": [[ids[0], ids[1]]]}).to_string();
        a.write(|con| {
            crate::testing::teach(con);
            con.execute(
                "INSERT INTO meta(key,value) VALUES('fusion_same_thing',?)",
                [&groups],
            )?;
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        let key = f
            .groups
            .values()
            .find(|g| g.kind == Kind::Same)
            .unwrap()
            .key
            .clone();
        a.write(|con| {
            crate::actions::dismiss_finding(con, &key).unwrap();
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        assert!(f.groups.values().all(|g| g.kind != Kind::Same));
    }

    #[test]
    fn labels_and_proposals() {
        let (_d, mut a, ids) = archive(3);
        a.write(|con| {
            mark(con, None, &ids[..1], Target::Name("Кіт"), "tag", 1, false).unwrap();
            let lid = label_id(con, "tag", "Ліс", None, None, None, Scope::Shared)?;
            for f in &ids {
                assign(
                    con,
                    f,
                    &lid,
                    "model",
                    &Assign {
                        model: "suggest",
                        confidence: 0.7,
                        ..Default::default()
                    },
                )?;
            }
            Ok(())
        })
        .unwrap();
        let f = collect(a.connection(), &HashSet::new()).unwrap();
        let kinds: Vec<&str> = ranked(&f, "large")
            .iter()
            .map(|g| g.kind.as_str())
            .collect();
        assert_eq!(kinds, vec!["proposal", "label"]);
        let key = f
            .groups
            .values()
            .find(|g| g.kind == Kind::Proposal)
            .unwrap()
            .key
            .clone();
        a.write(|con| Ok(review_finding(con, None, &key, "selected", &ids[..2]).unwrap()))
            .unwrap();
        let con = a.connection();
        assert_eq!(count(con, "SELECT COUNT(*) FROM trusted_label_statements t JOIN labels l ON l.id=t.label_id WHERE l.name='Ліс'"), 2);
        let f = collect(con, &HashSet::new()).unwrap();
        let p = f
            .groups
            .values()
            .find(|g| g.kind == Kind::Proposal)
            .unwrap();
        assert_eq!(p.members, vec![ids[2].clone()]);
    }

    #[test]
    fn nothing_is_proposed_before_he_has_taught_the_graphs() {
        let (_d, mut a, ids) = archive(4);
        let groups =
            serde_json::json!({"computed": "2026-01-01", "groups": [ids.clone()]}).to_string();
        let series = serde_json::json!({"groups": [{"visits": [[ids[0], ids[1]], [ids[2], ids[3]]], "found": "2026-01-01"}]});
        a.write(|con| {
            con.execute("INSERT INTO meta(key,value) VALUES('fusion_same_thing',?)", [&groups])?;
            con.execute("INSERT INTO meta(key,value) VALUES('fusion_series',?)", [series.to_string()])?;
            Ok(())
        })
        .unwrap();
        let grouped = |a: &skrynia_store::Archive| {
            collect(a.connection(), &HashSet::new())
                .unwrap()
                .groups
                .values()
                .filter(|g| matches!(g.kind, Kind::Same | Kind::Series | Kind::Event))
                .count()
        };
        assert_eq!(grouped(&a), 0, "no answers yet: no groups");
        a.write(|con| {
            crate::testing::teach(con);
            Ok(())
        })
        .unwrap();
        assert!(grouped(&a) > 0, "taught: the groups may be asked about");
        // a group is asked about only when the fused graphs hold its files together
        let sure = Sure {
            taught: true,
            support: ids.iter().map(|i| (i.clone(), 0.95)).collect(),
        };
        assert!(sure.holds(&ids));
        let unsure = Sure {
            taught: true,
            support: ids.iter().map(|i| (i.clone(), 0.6)).collect(),
        };
        assert!(!unsure.holds(&ids));
        let untaught = Sure { taught: false, ..sure };
        assert!(!untaught.holds(&ids));
    }
}
