//! The label tree of the «Мітки» page: visible labels placed into branches and the branches ranked
//! by how well their labels tell files apart (Python `tree.slices` / `tree.ranked_slices`).

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::{params, Connection};

use crate::{object, Result};

/// The neutral and the service branch, shown last.
pub const NEUTRAL: &str = "Інше";
pub const SERVICE: &str = "Метадані";
/// Branches shown folded: found in text, and service information.
pub const COLLAPSED: [&str; 2] = ["Вміст", SERVICE];
/// The branches in their fixed order.
pub const BRANCHES: [&str; 11] = [
    "Події",
    "Люди",
    "Тварини",
    "Речі",
    "Місця",
    "Час",
    "Вигляд",
    "Вміст",
    "Проєкти",
    NEUTRAL,
    SERVICE,
];

/// × on the file card: user / automatic labels and the look; never the service branch or text finds
/// (`tree.removable`).
pub fn removable(kind: &str, branch: &str) -> bool {
    if branch == SERVICE || branch == "Вміст" && kind == "facet" {
        return false;
    }
    ["event", "tag", "entity", "collection", "smart"].contains(&kind)
        || kind == "facet" && branch == "Вигляд"
}

/// Branches first in the fixed order, anything unknown before the neutral and service branches
/// (`tree.order`).
pub fn order<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut seen: Vec<&str> = Vec::new();
    for n in names {
        if !seen.contains(&n) {
            seen.push(n);
        }
    }
    let tail = [NEUTRAL, SERVICE];
    let mut out: Vec<String> = BRANCHES
        .iter()
        .filter(|b| seen.contains(b) && !tail.contains(b))
        .map(|b| b.to_string())
        .collect();
    out.extend(
        seen.iter()
            .filter(|n| !BRANCHES.contains(n))
            .map(|n| n.to_string()),
    );
    out.extend(
        tail.iter()
            .filter(|b| seen.contains(b))
            .map(|b| b.to_string()),
    );
    out
}

/// Where each label of a file sits on its card: label → (branch, sub-branch) (`tree.file_places`).
pub fn file_places(
    con: &Connection,
    fid: &str,
) -> Result<HashMap<String, (String, Option<String>)>> {
    let mut st = con.prepare(
        "SELECT p.id, p.branch, p.sub FROM label_placements p
         WHERE p.id IN (SELECT label_id FROM applied_file_labels WHERE file_id=? AND value>0)
         ORDER BY p.confirmed DESC, p.strength DESC, (p.sub IS NOT NULL) DESC, p.branch, p.sub",
    )?;
    let mut out = HashMap::new();
    let mut rows = st.query([fid])?;
    while let Some(r) = rows.next()? {
        out.entry(r.get(0)?).or_insert((r.get(1)?, r.get(2)?));
    }
    Ok(out)
}

/// Names of the user's directed links shown on the card, without the broad slices
/// (`tree.named_parents`).
pub fn named_parents(con: &Connection, fid: &str) -> Result<HashMap<String, String>> {
    let mut st = con.prepare(
        "SELECT link.from_id, l.name FROM label_links link JOIN labels l ON l.id=link.to_id
         WHERE link.source='user' AND link.direction='from_to' AND link.strength>0
         AND link.to_id NOT IN (SELECT label_id FROM label_slices)
         AND link.from_id IN (SELECT label_id FROM applied_file_labels WHERE file_id=? AND value>0)
         ORDER BY link.confirmed DESC, link.strength DESC, l.name, l.id",
    )?;
    let mut out = HashMap::new();
    let mut rows = st.query([fid])?;
    while let Some(r) = rows.next()? {
        out.entry(r.get(0)?).or_insert(r.get(1)?);
    }
    Ok(out)
}

/// One label in the tree.
#[derive(Debug, Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// The user's own label (not read from files or made by the archive).
    pub mine: bool,
    /// Its files are hidden from every list.
    pub hidden: bool,
    pub files: i64,
}

/// Branch → sub-branch (`None` = directly in the branch) → labels, biggest first.
pub type Tree = IndexMap<String, IndexMap<Option<String>, Vec<Item>>>;

const USER: i64 = 1;

/// Place the visible labels (with files) by their placements; a label with the user's child links is a
/// branch of its own too.
pub fn slices(con: &Connection) -> Result<Tree> {
    let mut st = con.prepare(
        "WITH coverage AS (
            SELECT fl.label_id, COUNT(DISTINCT fl.file_id) AS n
            FROM applied_file_labels fl JOIN files f ON f.id=fl.file_id AND f.trashed_at IS NULL
            WHERE fl.value>0 AND (fl.user_id IS NULL OR fl.user_id=?1) AND NOT EXISTS (
                SELECT 1 FROM applied_file_labels no WHERE no.label_id=fl.label_id AND no.file_id=fl.file_id
                AND no.user_id=?1 AND no.source IN ('set','confirmed') AND no.value<0)
            GROUP BY fl.label_id
         ),
         placements AS (
            SELECT id,branch,sub,row_number() OVER (
                PARTITION BY id ORDER BY confirmed DESC,strength DESC,(sub IS NOT NULL) DESC,branch,sub
            ) AS preference FROM label_placements
         )
         SELECT l.id,coalesce(n.name,l.name),l.properties,l.author,c.n,coalesce(p.branch,?2),p.sub
         FROM labels l JOIN coverage c ON c.label_id=l.id
         LEFT JOIN placements p ON p.id=l.id AND p.preference=1
         LEFT JOIN label_use usage ON usage.label_id=l.id AND usage.user_id=?1
         LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=?1
         WHERE (l.level='shared' OR l.author IS NULL OR l.author=?1)
         AND (l.service=0 OR p.id IS NOT NULL)
         ORDER BY c.n DESC,coalesce(usage.opens,0) DESC,l.name,l.id",
    )?;
    let rows = st.query_map(params![USER, NEUTRAL], |r| {
        let props: Option<String> = r.get(2)?;
        let author: Option<i64> = r.get(3)?;
        Ok((
            Item {
                id: r.get(0)?,
                name: r.get(1)?,
                mine: author == Some(USER),
                hidden: object(props)
                    .get("hidden")
                    .is_some_and(crate::actions::truthy),
                files: r.get(4)?,
            },
            r.get::<_, String>(5)?,
            r.get::<_, Option<String>>(6)?,
        ))
    })?;
    let mut tree = Tree::new();
    let mut by_id: HashMap<String, Item> = HashMap::new();
    for row in rows {
        let (item, branch, sub) = row?;
        by_id.insert(item.id.clone(), item.clone());
        tree.entry(branch)
            .or_default()
            .entry(sub)
            .or_default()
            .push(item);
    }
    let mut links = con.prepare(
        "SELECT k.from_id,coalesce(n.name,p.name) FROM label_links k JOIN labels p ON p.id=k.to_id
         LEFT JOIN personal_label_names n ON n.label_id=p.id AND n.user_id=?1
         WHERE k.direction='from_to' AND k.strength>0 AND p.service=0 AND p.role IS NOT NULL
           AND (p.level='shared' OR p.author IS NULL OR p.author=?1) AND k.source='user'",
    )?;
    let pairs = links
        .query_map([USER], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (child, parent) in pairs {
        if let Some(item) = by_id.get(&child) {
            let bucket = tree.entry(parent).or_default().entry(None).or_default();
            if !bucket.iter().any(|x| x.id == child) {
                bucket.push(item.clone());
            }
        }
    }
    Ok(tree)
}

/// Branch names, the ones whose labels tell the most files apart (weighted by opens) first.
pub fn ranked(con: &Connection, tree: &Tree) -> Result<Vec<String>> {
    let mut files: HashMap<String, Vec<String>> = HashMap::new();
    let mut st = con.prepare(
        "SELECT f.label_id,f.file_id FROM applied_file_labels f JOIN files x ON x.id=f.file_id
         WHERE f.value>0 AND (f.user_id IS NULL OR f.user_id=?1) AND x.trashed_at IS NULL AND NOT EXISTS (
            SELECT 1 FROM applied_file_labels no WHERE no.label_id=f.label_id AND no.file_id=f.file_id
            AND no.user_id=?1 AND no.source IN ('set','confirmed') AND no.value<0)",
    )?;
    for row in st.query_map([USER], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (l, f) = row?;
        files.entry(l).or_default().push(f);
    }
    let mut opens: HashMap<String, f64> = HashMap::new();
    let mut st = con.prepare("SELECT label_id,opens FROM label_use WHERE user_id=?")?;
    for row in st.query_map([USER], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    })? {
        let (l, n) = row?;
        opens.insert(l, n);
    }
    let mut scored: Vec<(f64, f64, String)> = tree
        .iter()
        .map(|(name, parts)| {
            let children: HashSet<&str> = parts.values().flatten().map(|i| i.id.as_str()).collect();
            let mut members: HashMap<&str, Vec<&str>> = HashMap::new();
            for c in &children {
                for f in files.get(*c).into_iter().flatten() {
                    members.entry(f.as_str()).or_default().push(c);
                }
            }
            let mut signatures: HashMap<Vec<&str>, f64> = HashMap::new();
            for mut v in members.into_values() {
                v.sort_unstable();
                v.dedup();
                *signatures.entry(v).or_default() += 1.0;
            }
            let size: f64 = signatures.values().sum();
            let apart = if size > 0.0 {
                size - signatures.values().map(|n| n * n).sum::<f64>() / size
            } else {
                0.0
            };
            let uses: f64 = children
                .iter()
                .map(|c| opens.get(*c).copied().unwrap_or(0.0))
                .sum();
            (-apart * (1.0 + uses.ln_1p()), -uses, name.clone())
        })
        .collect();
    scored.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then(a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    Ok(scored.into_iter().map(|s| s.2).collect())
}
