//! «Знахідки»: the archive's visible labels, label and event proposals waiting for an answer, «та сама
//! річ» and possible series (Python `discoveries.collect`, without the old experiment groups).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::Connection;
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
}

impl Kind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Label => "label",
            Kind::Proposal => "proposal",
            Kind::Event => "event",
            Kind::Same => "same",
            Kind::Series => "series",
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

pub fn collect(con: &Connection, hidden: &HashSet<String>) -> Result<Findings> {
    let mut files: HashMap<String, FileRow> = HashMap::new();
    {
        let mut st =
            con.prepare("SELECT id,ext,taken_at,sensitive,date_source FROM files WHERE trashed_at IS NULL")?;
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
                reason: if event {
                    "Можлива подія"
                } else {
                    "Пропозиція мітки"
                }
                .into(),
                updated: updated.clone(),
                kind: if event { Kind::Event } else { Kind::Proposal },
                members: Vec::new(),
                visits: Vec::new(),
                proposed_label: Some(lid.clone()),
                label: None,
            });
            if g.members.last() != Some(&fid) {
                g.members.push(fid);
            }
            if updated > g.updated {
                g.updated = updated;
            }
        }
    }
    for (lid, mut g) in pending {
        // an event only from the dates files were copied or saved on is not an event: those dates say
        // when the files came, not when anything happened
        if g.kind == Kind::Event
            && g
                .members
                .iter()
                .all(|m| files.get(m).is_none_or(|f| f.mtime_date))
        {
            continue;
        }
        g.key = sha(&format!("proposal|{lid}|{}", g.members.join("|")));
        groups.insert(g.key.clone(), g);
    }
    let visible = |f: &String| files.get(f).is_some_and(|r| !r.sensitive);
    if let Some(result) = meta(con, "fusion_same_thing")? {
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
            groups.insert(
                key.clone(),
                Group {
                    key,
                    name: "Та сама річ".into(),
                    reason: "Збіг між зйомками".into(),
                    updated,
                    kind: Kind::Same,
                    members,
                    visits: Vec::new(),
                    proposed_label: None,
                    label: None,
                },
            );
        }
    }
    if let Some(result) = meta(con, "fusion_series")? {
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
            if visits.len() < 2 {
                continue;
            }
            let key = sha(&format!("series|{}", py_dumps(&visits)));
            if named.contains(&format!("named_series:{key}")) {
                continue;
            }
            groups.insert(
                key.clone(),
                Group {
                    key,
                    name: "Можлива серія".into(),
                    reason: format!("Окремих відвідувань: {}", visits.len()),
                    updated: proposal["found"].as_str().unwrap_or("").to_owned(),
                    kind: Kind::Series,
                    members: visits.concat(),
                    visits,
                    proposed_label: None,
                    label: None,
                },
            );
        }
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
    fn keys_like_python() {
        assert_eq!(
            py_dumps(&[vec!["a".into(), "b".into()], vec!["c".into()]]),
            r#"[["a", "b"], ["c"]]"#
        );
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
}
