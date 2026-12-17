//! The «Невпевнено» page (Python `web.uncertain` and `checks.questions`): the archive's doubts grouped
//! by what they are about, with the files it is sure of beside them for comparison. Nothing here
//! changes a label; the answers go through `actions::mark` / `actions::trash` / `actions::keep_all`.

use std::collections::HashSet;

use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use skrynia_labels::UNCERTAIN;

use crate::{decisions, Result};

/// How many learning questions one window session gets (`checks.SESSION_LIMIT`).
pub const SESSION_LIMIT: usize = 3;

/// «Додати / прибрати мітку?» — a question the label trust learns from.
#[derive(Debug, Clone)]
pub struct Question {
    pub file: String,
    pub label: String,
    pub label_name: String,
    /// 1: add the label; −1: take it off.
    pub sign: i64,
    /// Files with similar links that speak for (+) or against (−).
    pub sources: Vec<(String, f64)>,
}

/// One doubtful file under a label.
#[derive(Debug, Clone)]
pub struct Doubt {
    pub file: String,
    pub why: String,
}

#[derive(Debug, Clone)]
pub struct LabelDoubts {
    pub label: String,
    pub name: String,
    /// Files the archive is sure of, for comparison (up to 10).
    pub sure: Vec<String>,
    pub files: Vec<Doubt>,
}

#[derive(Debug, Default)]
pub struct Unsure {
    pub questions: Vec<Question>,
    /// Possible duplicates: group → files.
    pub dups: IndexMap<String, Vec<String>>,
    pub labels: Vec<LabelDoubts>,
    /// Dates that disagree.
    pub other: Vec<Doubt>,
    /// Distinct files marked uncertain.
    pub total: usize,
}

/// Reserve this session's learning questions (the answered ones stay reserved).
pub fn questions(
    con: &Connection,
    session: &str,
    hidden: &HashSet<String>,
) -> Result<Vec<Question>> {
    let mut st = con.prepare(
        "SELECT evidence,answered FROM decision_proposals
         WHERE session=? AND json_extract(evidence,'$.learning')=1 ORDER BY rowid",
    )?;
    let reserved = st
        .query_map([session], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut pending: Vec<Value> = Vec::new();
    if !reserved.is_empty() {
        for (ev, answered) in reserved {
            if answered == 0 {
                pending.push(serde_json::from_str(&ev)?);
            }
        }
    } else {
        let mut st = con.prepare(
            "SELECT p.file_id,CAST(p.label_id AS TEXT),p.sign,p.prior,p.evidence,p.score
             FROM label_suggestions p JOIN files f ON f.id=p.file_id
             JOIN label_details l ON l.id=p.label_id
             WHERE f.sensitive=0 AND f.trashed_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM trusted_label_statements s
                               WHERE s.user_id=1 AND s.file_id=p.file_id AND s.label_id=p.label_id)
             ORDER BY impact DESC,file_id,label_id",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, f64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (fid, lid, sign, prior, evidence, score) in rows {
            if hidden.contains(&fid) {
                continue;
            }
            let mut details = Map::new();
            details.insert("learning".into(), Value::Bool(true));
            details.insert("sign".into(), sign.into());
            details.insert("prior".into(), prior.into());
            details.insert("contributions".into(), serde_json::from_str(&evidence)?);
            let files = vec![fid];
            let labels = vec![lid];
            decisions::show(
                con,
                Some(session),
                &files,
                &labels,
                "membership",
                Some(score),
                &details,
            )?;
            let mut p = details;
            p.insert("files".into(), files.into());
            p.insert("labels".into(), labels.into());
            p.insert("confidence".into(), score.into());
            pending.push(Value::Object(p));
            if pending.len() >= SESSION_LIMIT {
                break;
            }
        }
    }
    let mut out = Vec::new();
    for p in pending {
        let first = |k: &str| {
            p[k].get(0)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let (fid, lid) = (first("files"), first("labels"));
        if hidden.contains(&fid) {
            continue;
        }
        let name: Option<String> = con
            .query_row(
                "SELECT l.name FROM files f,label_details l WHERE f.id=? AND l.id=?
                 AND f.sensitive=0 AND f.trashed_at IS NULL
                 AND NOT EXISTS (SELECT 1 FROM trusted_label_statements s
                                 WHERE s.user_id=1 AND s.file_id=f.id AND s.label_id=l.id)",
                params![fid, lid],
                |r| r.get(0),
            )
            .optional()?;
        let Some(label_name) = name else { continue };
        let sources = p["contributions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c.get(0)?.as_str()?.to_owned(), c.get(1)?.as_f64()?)))
            .collect();
        out.push(Question {
            file: fid,
            label: lid,
            label_name,
            sign: p["sign"].as_i64().unwrap_or(1),
            sources,
        });
    }
    Ok(out)
}

/// Everything on the page. Writes only what the session was shown (for the label trust).
pub fn collect(
    con: &Connection,
    session: Option<&str>,
    hidden: &HashSet<String>,
) -> Result<Unsure> {
    let mut out = Unsure::default();
    if let Some(s) = session {
        out.questions = questions(con, s, hidden)?;
    }
    let lid: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE type='service' AND name=?",
            [UNCERTAIN],
            |r| r.get(0),
        )
        .optional()?;
    let Some(lid) = lid else { return Ok(out) };
    let mut st = con.prepare(
        "SELECT f.id, fl.value, fl.confidence, coalesce(fl.model,'') FROM applied_statements fl
         JOIN files f ON f.id=fl.file_id
         WHERE fl.label_id=? AND f.trashed_at IS NULL ORDER BY f.taken_at, f.id",
    )?;
    let rows = st
        .query_map([&lid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<f64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    out.total = rows.iter().map(|r| &r.0).collect::<HashSet<_>>().len();
    let mut by_label: IndexMap<String, IndexMap<String, (String, Option<f64>)>> = IndexMap::new();
    let mut other: IndexMap<String, String> = IndexMap::new();
    for (fid, value, conf, model) in rows {
        if hidden.contains(&fid) {
            continue;
        }
        let v = crate::object(value);
        let why = v
            .get("чому")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        if let Some(g) = v.get("дублі").filter(|g| !g.is_null()) {
            let g = match g {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let list = out.dups.entry(g).or_default();
            if !list.contains(&fid) {
                list.push(fid);
            }
        } else if let Some(l) = v.get("мітка").filter(|l| !l.is_null()) {
            if model.starts_with("suggest:") || model.starts_with("user:") {
                continue;
            }
            let l = match l {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            by_label.entry(l).or_default().insert(fid, (why, conf));
        } else {
            other.insert(fid, why);
        }
    }
    let mut groups: Vec<_> = by_label.into_iter().collect();
    groups.sort_by_key(|(_, items)| std::cmp::Reverse(items.len()));
    for (l, items) in groups {
        let name: Option<String> = con
            .query_row(
                "SELECT name FROM label_details WHERE id=?
                 AND (level='shared' OR author IS NULL OR author=1)",
                [&l],
                |r| r.get(0),
            )
            .optional()?;
        let Some(name) = name else { continue };
        let mut st = con.prepare(
            "SELECT f.id FROM applied_statements fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND fl.sign=1 AND f.trashed_at IS NULL
             GROUP BY f.id ORDER BY f.taken_at LIMIT 60",
        )?;
        let sure = st
            .query_map([&l], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|f| !items.contains_key(f) && !hidden.contains(f))
            .take(10)
            .collect();
        let mut files = Vec::new();
        for (fid, (why, conf)) in items {
            decisions::show(
                con,
                session,
                std::slice::from_ref(&fid),
                std::slice::from_ref(&l),
                "membership",
                conf,
                &Map::new(),
            )?;
            files.push(Doubt { file: fid, why });
        }
        out.labels.push(LabelDoubts {
            label: l,
            name,
            sure,
            files,
        });
    }
    out.other = other
        .into_iter()
        .map(|(file, why)| Doubt { file, why })
        .collect();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::archive;
    use serde_json::json;
    use skrynia_store::labels::{assign, label_id, Assign, Scope};

    #[test]
    fn doubts_grouped_by_what_they_are_about() {
        let (_d, mut a, ids) = archive(4);
        a.write(|con| {
            let cat = label_id(con, "tag", "Кіт", None, None, Some(1), Scope::Own)?;
            let unsure = crate::uncertain(con).unwrap();
            assign(
                con,
                &ids[0],
                &cat,
                "user",
                &Assign {
                    sign: 1,
                    confidence: 1.0,
                    ..Default::default()
                },
            )?;
            let doubt = |fid: &str, value: Value, model: &str| {
                assign(
                    con,
                    fid,
                    &unsure,
                    "model",
                    &Assign {
                        model,
                        sign: 1,
                        confidence: 0.5,
                        value: Some(value),
                        ..Default::default()
                    },
                )
            };
            doubt(&ids[1], json!({"мітка": cat, "чому": "схоже"}), "events")?;
            doubt(&ids[2], json!({"дублі": "g1"}), "dups")?;
            doubt(&ids[3], json!({"чому": "дві дати"}), "dates")?;
            let u = collect(con, Some("s"), &HashSet::new()).unwrap();
            assert_eq!(u.total, 3);
            assert_eq!(u.labels.len(), 1);
            assert_eq!(u.labels[0].name, "Кіт");
            assert_eq!(u.labels[0].sure, vec![ids[0].clone()]);
            assert_eq!(u.labels[0].files[0].why, "схоже");
            assert_eq!(u.dups["g1"], vec![ids[2].clone()]);
            assert_eq!(u.other[0].why, "дві дати");
            Ok(())
        })
        .unwrap();
    }
}
