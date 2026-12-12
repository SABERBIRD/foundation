//! Which label a typed word means.
//!
//! The labels the user sees (not the service ones), each with every word that names it:
//! - its name (the user's own name for it first, the archive's name too when they differ);
//! - its aliases: from its note ([`crate::notes`]), and from the archive where the Python code keeps them
//!   (`properties.aliases`, and the `label_aliases` table of schema 9);
//! - the same words folded by the shared name key, so `shrike` finds «Шрайк».
//!
//! A word is matched in tiers, and the first tier with a match decides: a name, then an alias, then the
//! folded spelling. Two labels in the deciding tier are never chosen between: the caller gets both.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_labels::name_key;

use crate::notes::{self, Loaded};
use crate::{err, fold, unlink, Res};

/// The user whose view of the labels this is (one user for now).
pub const USER: i64 = 1;

/// Where an alias is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// In the label's note.
    Note,
    /// In the archive's database.
    Archive,
}

#[derive(Debug, Clone)]
pub struct Alias {
    pub text: String,
    pub from: From,
}

/// A label the user sees.
#[derive(Debug, Clone)]
pub struct Label {
    pub id: String,
    /// The name shown (the user's own name for it where he gave one).
    pub name: String,
    /// The archive's name when it differs from the shown one.
    pub other_names: Vec<String>,
    /// The label's old type in the archive (`tag`, `event`, `entity` …). Kept only to read old archives;
    /// labels have no types (decisions of 2026-12-09), so it is never shown.
    pub kind: String,
    /// The wide label it is linked under («Люди», «Місця» …). Used only by the person and place parts of
    /// the filter; never shown as a type.
    pub branch: Option<String>,
    /// Other labels the user sees with the same name (left from the old typed labels): a merge the user
    /// may confirm, never done on its own.
    pub twins: Vec<String>,
    /// Only for a label with twins, to tell them apart: «пов'язана з «…»» (the label it is most strongly
    /// linked to), or else the years of its files.
    pub hint: Option<String>,
    pub aliases: Vec<Alias>,
    pub description: Option<String>,
}

impl Label {
    fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.name.as_str()).chain(self.other_names.iter().map(String::as_str))
    }

    /// The JSON the window gets.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "hint": self.hint,
            "twins": self.twins,
            "aliases": self.aliases.iter().map(|a| json!({
                "text": a.text, "in": match a.from { From::Note => "note", From::Archive => "archive" }
            })).collect::<Vec<_>>(),
            "description": self.description,
        })
    }
}

/// What a word means.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    One(String),
    /// Several labels; the ids, best first.
    Many(Vec<String>),
    None,
}

/// The labels of a space with all their words.
pub struct Index {
    pub labels: Vec<Label>,
    by_id: HashMap<String, usize>,
    pub notes: Loaded,
    /// Notes that belong to no label, and the like: shown to the user, nothing is changed.
    pub warnings: Vec<String>,
}

fn table_exists(con: &Connection, name: &str) -> bool {
    con.query_row(
        "SELECT 1 FROM sqlite_master WHERE name=? AND type IN ('table','view')",
        [name],
        |_| Ok(()),
    )
    .is_ok()
}

impl Index {
    /// Read the labels from the archive and the notes from the space's service folder.
    pub fn load(con: &Connection, space: &Path) -> Res<Index> {
        let mut labels = Vec::new();
        let mut by_id = HashMap::new();
        let mut st = con
            .prepare(
                "SELECT d.id, d.name, l.name, d.type, l.properties FROM label_details d
                 JOIN labels l ON l.id=d.id
                 WHERE l.service=0 AND (d.level='shared' OR d.author IS NULL OR d.author=?1)
                 ORDER BY d.id",
            )
            .map_err(err)?;
        let rows = st
            .query_map([USER], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(err)?;
        for row in rows {
            let (id, shown, base, kind, props) = row.map_err(err)?;
            let props: Value = props
                .and_then(|p| serde_json::from_str(&p).ok())
                .unwrap_or(Value::Null);
            let aliases = props["aliases"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| Alias {
                            text: s.trim().to_string(),
                            from: From::Archive,
                        })
                        .collect()
                })
                .unwrap_or_default();
            by_id.insert(id.clone(), labels.len());
            labels.push(Label {
                other_names: if fold(&base) != fold(&shown) {
                    vec![base]
                } else {
                    vec![]
                },
                id,
                name: shown,
                kind: kind.unwrap_or_default(),
                branch: None,
                twins: Vec::new(),
                hint: None,
                aliases,
                description: None,
            });
        }
        drop(st);
        // the strongest confirmed placement wins
        if let Ok(mut st) =
            con.prepare("SELECT id, branch FROM label_placements ORDER BY confirmed, strength")
        {
            if let Ok(rows) =
                st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            {
                for (id, branch) in rows.flatten() {
                    if let Some(&i) = by_id.get(&id) {
                        labels[i].branch = Some(branch);
                    }
                }
            }
        }
        if table_exists(con, "label_aliases") {
            let mut st = con
                .prepare(
                    "SELECT label_id, alias FROM label_aliases WHERE user_id=? ORDER BY folded",
                )
                .map_err(err)?;
            let rows = st
                .query_map([USER], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(err)?;
            for (id, alias) in rows.flatten() {
                if let Some(&i) = by_id.get(&id) {
                    labels[i].aliases.push(Alias {
                        text: alias,
                        from: From::Archive,
                    });
                }
            }
        }
        let notes = notes::load(space);
        let mut warnings = notes.warnings.clone();
        for note in &notes.notes {
            let target = match &note.id {
                Some(id) => match by_id.get(id) {
                    Some(&i) => Some(i),
                    None => {
                        warnings.push(format!(
                            "нотатка «{}»: в архіві немає такої мітки",
                            note.name
                        ));
                        None
                    }
                },
                None => {
                    // a hand-written note: the label of its name or file name, when only one has it
                    let words: Vec<String> = note.words().iter().take(2).map(|w| fold(w)).collect();
                    let found: Vec<usize> = labels
                        .iter()
                        .enumerate()
                        .filter(|(_, l)| l.names().any(|n| words.contains(&fold(n))))
                        .map(|(i, _)| i)
                        .collect();
                    match found.as_slice() {
                        [i] => Some(*i),
                        [] => {
                            warnings.push(format!(
                                "нотатка «{}»: немає мітки з такою назвою",
                                note.name
                            ));
                            None
                        }
                        _ => {
                            warnings.push(format!(
                                "нотатка «{}»: таку назву мають кілька міток; допиши в нотатку id",
                                note.name
                            ));
                            None
                        }
                    }
                }
            };
            if let Some(i) = target {
                let l = &mut labels[i];
                for w in note.words() {
                    if !l.names().any(|n| fold(n) == fold(&w)) {
                        l.aliases.push(Alias {
                            text: w,
                            from: From::Note,
                        });
                    }
                }
                let d = note.description();
                if !d.is_empty() {
                    l.description = Some(d.to_string());
                }
            }
        }
        twins(con, &mut labels);
        for l in &mut labels {
            let mut seen = std::collections::HashSet::new();
            // an alias in the note comes first, so its copy in the archive is the one dropped
            l.aliases.sort_by_key(|a| a.from != From::Note);
            l.aliases.retain(|a| seen.insert(fold(&a.text)));
        }
        Ok(Index {
            labels,
            by_id,
            notes,
            warnings,
        })
    }

    pub fn get(&self, id: &str) -> Option<&Label> {
        self.by_id.get(id).map(|&i| &self.labels[i])
    }

    /// The label a word means, within a branch when one is given.
    pub fn resolve(&self, word: &str, branch: Option<&str>) -> Resolved {
        let word = unlink(word);
        if word.is_empty() {
            return Resolved::None;
        }
        let f = fold(&word);
        let k = name_key(&word);
        let in_branch = |l: &&Label| branch.is_none() || l.branch.as_deref() == branch;
        let tiers: [&dyn Fn(&Label) -> bool; 3] = [
            &|l| l.names().any(|n| fold(n) == f),
            &|l| l.aliases.iter().any(|a| fold(&a.text) == f),
            &|l| {
                !k.is_empty()
                    && (l.names().any(|n| name_key(n) == k)
                        || l.aliases.iter().any(|a| name_key(&a.text) == k))
            },
        ];
        for tier in tiers {
            let found: Vec<String> = self
                .labels
                .iter()
                .filter(in_branch)
                .filter(|l| tier(l))
                .map(|l| l.id.clone())
                .collect();
            match found.len() {
                0 => continue,
                1 => return Resolved::One(found.into_iter().next().unwrap()),
                _ => return Resolved::Many(found),
            }
        }
        Resolved::None
    }

    /// Labels for what the user is typing, best first: each with the alias it was found by, if any.
    pub fn suggest(
        &self,
        text: &str,
        branch: Option<&str>,
        limit: usize,
    ) -> Vec<(&Label, Option<&str>)> {
        let text = unlink(text);
        let f = fold(&text);
        if f.is_empty() {
            return Vec::new();
        }
        let k = name_key(&text);
        let score = |w: &str, alias: bool| -> Option<u8> {
            let wf = fold(w);
            let wk = name_key(w);
            let a = u8::from(alias);
            if wf == f {
                Some(a)
            } else if !k.is_empty() && wk == k {
                Some(2)
            } else if wf.starts_with(&f) {
                Some(3 + a)
            } else if !k.is_empty() && wk.starts_with(&k) {
                Some(5)
            } else if wf
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w.starts_with(&f))
            {
                Some(6 + a)
            } else if f.chars().count() >= 3 && wf.contains(&f) {
                Some(8 + a)
            } else {
                None
            }
        };
        let mut found: Vec<(u8, &Label, Option<&str>)> = Vec::new();
        for l in &self.labels {
            if branch.is_some() && l.branch.as_deref() != branch {
                continue;
            }
            let by_name = l.names().filter_map(|n| score(n, false)).min();
            let by_alias = l
                .aliases
                .iter()
                .filter_map(|a| score(&a.text, true).map(|s| (s, a.text.as_str())))
                .min_by_key(|(s, _)| *s);
            let best = match (by_name, by_alias) {
                (Some(n), Some((a, _))) if n <= a => Some((n, None)),
                (Some(n), None) => Some((n, None)),
                (_, Some((a, t))) => Some((a, Some(t))),
                (None, None) => None,
            };
            if let Some((s, alias)) = best {
                found.push((s, l, alias));
            }
        }
        found.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| fold(&a.1.name).cmp(&fold(&b.1.name)))
                .then_with(|| a.1.id.cmp(&b.1.id))
        });
        found.truncate(limit);
        found.into_iter().map(|(_, l, a)| (l, a)).collect()
    }
}

/// Mark the labels that share a name with another one the user sees, and give each of them the label it
/// is most strongly linked to (not one of the old wide branches such as «Люди» or «Події», which only
/// repeat the old types), so the user can tell them apart.
fn twins(con: &Connection, labels: &mut [Label]) {
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, l) in labels.iter().enumerate() {
        by_name.entry(fold(&l.name)).or_default().push(i);
    }
    let slices = table_exists(con, "label_slices");
    let sql = format!(
        "SELECT d.name, k.to_id FROM label_links k JOIN label_details d ON d.id=k.to_id
         JOIN labels t ON t.id=k.to_id
         WHERE k.from_id=?1 AND k.strength>0 AND t.service=0 {}
         ORDER BY k.confirmed DESC, k.strength DESC",
        if slices {
            "AND k.to_id NOT IN (SELECT label_id FROM label_slices)"
        } else {
            ""
        }
    );
    let mut st = con.prepare(&sql).ok();
    // with no such link, the years of its files
    let mut years = con
        .prepare(
            "SELECT min(substr(f.taken_at,1,4)), max(substr(f.taken_at,1,4)) FROM applied_statements s
             JOIN files f ON f.id=s.file_id WHERE s.label_id=? AND s.sign>0 AND f.taken_at IS NOT NULL",
        )
        .ok();
    for group in by_name.values().filter(|g| g.len() > 1) {
        let ids: Vec<String> = group.iter().map(|&i| labels[i].id.clone()).collect();
        for &i in group {
            let l = &mut labels[i];
            l.twins = ids.iter().filter(|x| **x != l.id).cloned().collect();
            l.hint = st.as_mut().and_then(|st| {
                st.query_map([&l.id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .ok()?
                .flatten()
                .find(|(_, to)| !ids.contains(to))
                .map(|(name, _)| format!("пов'язана з «{name}»"))
            });
            if l.hint.is_none() {
                l.hint = years.as_mut().and_then(|st| {
                    st.query_row([&l.id], |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, Option<String>>(1)?,
                        ))
                    })
                    .ok()
                    .and_then(|y| match y {
                        (Some(a), Some(b)) if a == b => Some(format!("файли {a} року")),
                        (Some(a), Some(b)) => Some(format!("файли {a}–{b} років")),
                        _ => None,
                    })
                });
            }
        }
    }
}

/// Check an alias the user typed: plain words, not too long.
fn clean_alias(alias: &str) -> Res<String> {
    let a = unlink(alias);
    if a.is_empty() {
        return Err("аліас порожній".into());
    }
    if a.chars().count() > 80 || a.contains(['[', ']', '|', '\n', '\r']) {
        return Err("аліас — це звичайне слово чи кілька слів, до 80 знаків".into());
    }
    Ok(a)
}

/// The user adds an alias to a label: written into the label's note (made if needed), together with the
/// aliases the archive already keeps for it, so the note holds them all. Refused when the word already
/// names this label or means another one. Returns the label as it is now.
pub fn add_alias(con: &Connection, space: &Path, id: &str, alias: &str) -> Res<Label> {
    let alias = clean_alias(alias)?;
    let index = Index::load(con, space)?;
    let label = index.get(id).ok_or("такої мітки немає")?;
    let f = fold(&alias);
    if label.names().any(|n| fold(n) == f) {
        return Err(format!("«{alias}» — це вже назва мітки"));
    }
    if let Some(other) = index.labels.iter().find(|l| {
        l.id != id
            && (l.names().any(|n| fold(n) == f) || l.aliases.iter().any(|a| fold(&a.text) == f))
    }) {
        return Err(format!("«{alias}» уже означає мітку «{}»", other.name));
    }
    // the note's own aliases, then the archive's (the note's name and file name are not written as aliases)
    let mut all: Vec<String> = index
        .notes
        .of(id)
        .map(|n| n.aliases.clone())
        .unwrap_or_default();
    all.extend(
        label
            .aliases
            .iter()
            .filter(|a| a.from == From::Archive)
            .map(|a| a.text.clone()),
    );
    all.push(alias);
    notes::write_aliases(space, index.notes.of(id), id, &label.name, &all)?;
    let again = Index::load(con, space)?;
    again
        .get(id)
        .cloned()
        .ok_or_else(|| "такої мітки немає".into())
}

/// The user takes an alias off a label's note. An alias the archive keeps too still counts, and the
/// answer says so.
pub fn remove_alias(con: &Connection, space: &Path, id: &str, alias: &str) -> Res<(Label, bool)> {
    let index = Index::load(con, space)?;
    let label = index.get(id).ok_or("такої мітки немає")?;
    let f = fold(&unlink(alias));
    let note = index
        .notes
        .of(id)
        .ok_or("у цієї мітки немає нотатки з аліасами")?;
    if !note.aliases.iter().any(|a| fold(a) == f) {
        return Err("у нотатці мітки такого аліаса немає".into());
    }
    let left: Vec<String> = note
        .aliases
        .iter()
        .filter(|a| fold(a) != f)
        .cloned()
        .collect();
    notes::write_aliases(space, Some(note), id, &label.name, &left)?;
    let again = Index::load(con, space)?;
    let label = again.get(id).cloned().ok_or("такої мітки немає")?;
    let still = label.aliases.iter().any(|a| fold(&a.text) == f);
    Ok((label, still))
}
