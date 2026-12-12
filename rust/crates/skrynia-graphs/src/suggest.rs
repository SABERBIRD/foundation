//! Label suggestions spread through the same-thing graph (Python: `skrynia/checks.py`).
//!
//! Only the user's own marks start a suggestion. Each mark is an anchor; its say travels at most two links of
//! the same-thing graph (pairs above the question's learned boundary), and a file that is reached gets a
//! proposal with the anchors, the paths and, for every link, what each graph said about that pair. Nothing is
//! written as a label: a suggestion is a proposal the user confirms or rejects (his rule of 2026-12-12).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::facts::Facts;
use crate::fusion::{self, GraphVote, Model};
use crate::graphs::Pair;

/// Suggestions shown in one review batch (Python `SESSION_LIMIT`); also the number of anchors kept as the
/// short evidence of a suggestion.
pub const SESSION_LIMIT: usize = 3;

/// Links of the same-thing graph: file → neighbour → weight (insertion order kept, as in Python).
pub type Links = IndexMap<String, IndexMap<String, f64>>;

/// Positive affinity above the question's learned boundary.
pub fn adjacency(facts: &[Facts], pairs: &[Pair], probabilities: &[f64], cutoff: f64) -> Links {
    let mut links = Links::new();
    for ((a, b), p) in pairs.iter().zip(probabilities) {
        if *p >= cutoff && *p > 0.0 {
            let weight = p.min(0.99);
            let (x, y) = (&facts[*a].id, &facts[*b].id);
            links
                .entry(x.clone())
                .or_default()
                .insert(y.clone(), weight);
            links
                .entry(y.clone())
                .or_default()
                .insert(x.clone(), weight);
        }
    }
    links
}

/// How an anchor reached a file: directly, or through one file in between.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub via: Option<String>,
    pub strength: f64,
}

/// Two steps of propagation; each anchor counts once, through its strongest path (ties keep the earlier path).
/// file → anchor → (value × strength, path).
pub fn influence(
    anchors: &IndexMap<String, f64>,
    links: &Links,
) -> IndexMap<String, IndexMap<String, (f64, Path)>> {
    let empty = IndexMap::new();
    let mut reached: IndexMap<String, IndexMap<String, (f64, Path)>> = IndexMap::new();
    for (seed, value) in anchors {
        let immediate = links.get(seed).unwrap_or(&empty);
        let mut paths: IndexMap<&str, Path> = immediate
            .iter()
            .map(|(fid, w)| {
                (
                    fid.as_str(),
                    Path {
                        via: None,
                        strength: *w,
                    },
                )
            })
            .collect();
        for (via, first) in immediate {
            for (fid, second) in links.get(via).unwrap_or(&empty) {
                let product = first * second;
                let entry = paths.entry(fid.as_str()).or_insert(Path {
                    via: None,
                    strength: 0.0,
                });
                if product > entry.strength {
                    *entry = Path {
                        via: Some(via.clone()),
                        strength: product,
                    };
                }
            }
        }
        for (fid, path) in paths {
            if !anchors.contains_key(fid) {
                reached
                    .entry(fid.to_string())
                    .or_default()
                    .insert(seed.clone(), (value * path.strength, path));
            }
        }
    }
    reached
}

/// Binary Dawid–Skene reliability with an independent pre-answer archive prior (9 of 10).
pub fn learn_trust(observations: &[(f64, bool, f64)]) -> f64 {
    let mut trust = 0.9;
    let total: f64 = observations.iter().map(|o| o.2).sum();
    for _ in 0..40 {
        let mut held = 0.0;
        for (probability, answer, weight) in observations {
            let agree = if *answer {
                *probability
            } else {
                1.0 - probability
            };
            held += weight * (trust * agree / (trust * agree + (1.0 - trust) * (1.0 - agree)));
        }
        let estimate = (9.0 + held) / (10.0 + total);
        if (estimate - trust).abs() < 1e-6 {
            return estimate;
        }
        trust = estimate;
    }
    trust
}

/// One answered proposal: the prior it was shown with, whether it was confirmed, its sign.
pub type Answer = (f64, bool, i64);
/// An answer with the weight of the label link it reaches this label through.
pub type Weighted = (f64, bool, i64, f64);

/// The review evidence saved before each explicit answer, per label.
pub fn feedback(con: &Connection) -> rusqlite::Result<IndexMap<String, Vec<Answer>>> {
    let mut history: IndexMap<String, Vec<Answer>> = IndexMap::new();
    let mut st = con.prepare(
        "SELECT action,label_uuids AS labels,evidence FROM decisions \
         WHERE user_id=1 AND id>coalesce((SELECT CAST(value AS INTEGER) FROM meta WHERE key='label_learning_after'),0) \
           AND answered_proposal=1 AND action IN ('confirm','reject') ORDER BY id",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let action: String = r.get(0)?;
        let labels: Vec<String> = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default();
        let evidence: Value = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null);
        if labels.len() != 1 {
            continue;
        }
        for p in evidence
            .get("proposals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if p.get("learning").is_some_and(truthy) {
                let prior = p.get("prior").and_then(Value::as_f64).unwrap_or(0.5);
                let sign = p.get("sign").and_then(Value::as_i64).unwrap_or(1);
                history.entry(labels[0].clone()).or_default().push((
                    prior,
                    action == "confirm",
                    sign,
                ));
            }
        }
    }
    Ok(history)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
        Value::Null => false,
    }
}

/// Answers on a label and on the labels the user linked to it, each with the link's strength.
pub fn linked_history(
    con: &Connection,
    history: &IndexMap<String, Vec<Answer>>,
) -> rusqlite::Result<HashMap<String, Vec<Weighted>>> {
    let mut peers: IndexMap<String, IndexMap<String, f64>> = IndexMap::new();
    let mut st = con.prepare("SELECT k.from_id,k.to_id,k.strength FROM label_links k WHERE k.confirmed=1 AND k.strength>0")?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let (a, b, s): (String, String, f64) = (r.get(0)?, r.get(1)?, r.get(2)?);
        peers.entry(a.clone()).or_default().insert(b.clone(), s);
        peers.entry(b).or_default().insert(a, s);
    }
    let mut out = HashMap::new();
    let keys: BTreeSet<&String> = peers.keys().chain(history.keys()).collect();
    for lid in keys {
        let mut weights: IndexMap<&str, f64> = IndexMap::new();
        weights.insert(lid, 1.0);
        for (peer, w) in peers.get(lid).into_iter().flatten() {
            weights.insert(peer, *w);
        }
        let mut list = Vec::new();
        for (peer, weight) in weights {
            for (prob, answer, sign) in history.get(peer).into_iter().flatten() {
                list.push((*prob, *answer, *sign, weight));
            }
        }
        out.insert(lid.clone(), list);
    }
    Ok(out)
}

/// How much one explicit statement on a label is trusted (for showing; Python `statement_weight`).
pub fn statement_weight(con: &Connection, label: &str) -> rusqlite::Result<f64> {
    let history = linked_history(con, &feedback(con)?)?;
    let obs: Vec<(f64, bool, f64)> = history
        .get(label)
        .into_iter()
        .flatten()
        .map(|(p, a, _, w)| (*p, *a, *w))
        .collect();
    Ok(learn_trust(&obs).min(0.99))
}

/// One anchor's part in a suggestion.
#[derive(Clone, Debug, PartialEq)]
pub struct Contribution {
    /// The file the user marked.
    pub anchor: String,
    /// The user's mark on it (> 0 has the label, < 0 does not), as trusted for this label.
    pub mark: f64,
    /// mark × path strength: what this anchor adds to the score.
    pub value: f64,
    pub path: Path,
}

/// A proposal to add (`sign` 1) or remove (−1) one label on one file.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub file: String,
    pub label: String,
    pub sign: i64,
    /// How sure: |score| × learned acceptance, capped by the label's trust.
    pub confidence: f64,
    /// (1 + score) / 2, the probability shown before the answer.
    pub prior: f64,
    /// confidence × (1 − confidence) × (1 + links onward to unmarked files): what an answer teaches.
    pub impact: f64,
    /// Every anchor that reached the file, strongest first.
    pub contributions: Vec<Contribution>,
    /// The label's trust learned from the user's earlier answers.
    pub trust: f64,
    pub acceptance: f64,
}

impl Suggestion {
    /// The short evidence kept in `label_suggestions.evidence` (as Python: the strongest anchors).
    pub fn evidence(&self) -> Value {
        json!(self
            .contributions
            .iter()
            .take(SESSION_LIMIT)
            .map(|c| json!([c.anchor, c.value]))
            .collect::<Vec<_>>())
    }
}

/// Rank unresolved memberships by uncertainty times influence on unreviewed neighbours.
pub fn propose(
    anchors: &IndexMap<String, IndexMap<String, f64>>,
    existing: &HashSet<(String, String)>,
    links: &Links,
    histories: &HashMap<String, Vec<Weighted>>,
    eligible: &dyn Fn(&str, &str) -> bool,
) -> Vec<Suggestion> {
    let mut out = Vec::new();
    let empty: Vec<Weighted> = Vec::new();
    for (lid, marks) in anchors {
        let history = histories.get(lid).unwrap_or(&empty);
        let trust = learn_trust(
            &history
                .iter()
                .map(|(p, a, _, w)| (*p, *a, *w))
                .collect::<Vec<_>>(),
        );
        let anchored: IndexMap<String, f64> = marks
            .iter()
            .map(|(fid, mark)| {
                (
                    fid.clone(),
                    (if *mark > 0.0 { trust } else { -trust }).clamp(-0.99, 0.99),
                )
            })
            .collect();
        for (fid, evidence) in influence(&anchored, links) {
            if !eligible(lid, &fid) {
                continue;
            }
            let mass: f64 = evidence.values().map(|(v, _)| v.abs()).sum();
            let score = evidence.values().map(|(v, _)| *v).sum::<f64>() / (1.0 + mass);
            let desired = if score > 0.0 { 1 } else { -1 };
            if score == 0.0 || existing.contains(&(fid.clone(), lid.clone())) == (desired == 1) {
                continue;
            }
            let relevant: Vec<(bool, f64)> = history
                .iter()
                .filter(|h| h.2 == desired)
                .map(|(_, answer, sign, w)| (*answer == (*sign == 1), *w))
                .collect();
            let acceptance = (1.0 + relevant.iter().filter(|r| r.0).map(|r| r.1).sum::<f64>())
                / (2.0 + relevant.iter().map(|r| r.1).sum::<f64>());
            let confidence = (score.abs() * acceptance).min((trust - 0.01).max(0.0));
            if (99.0 * confidence).round_ties_even() == 0.0 {
                continue;
            }
            let onward: f64 = links
                .get(&fid)
                .into_iter()
                .flatten()
                .filter(|(target, _)| !marks.contains_key(*target))
                .map(|(_, w)| *w)
                .sum();
            let impact = confidence * (1.0 - confidence) * (1.0 + onward);
            let mut contributions: Vec<Contribution> = evidence
                .into_iter()
                .map(|(anchor, (value, path))| Contribution {
                    mark: anchored[&anchor],
                    anchor,
                    value,
                    path,
                })
                .collect();
            contributions.sort_by(|a, b| {
                b.value
                    .abs()
                    .total_cmp(&a.value.abs())
                    .then_with(|| a.anchor.cmp(&b.anchor))
            });
            out.push(Suggestion {
                file: fid,
                label: lid.clone(),
                sign: desired,
                confidence,
                prior: (1.0 + score) / 2.0,
                impact,
                contributions,
                trust,
                acceptance,
            });
        }
    }
    out
}

/// What the suggestions were computed from; a publish with another revision is refused.
pub fn revision(con: &Connection) -> rusqlite::Result<(i64, Option<String>)> {
    con.query_row(
        "SELECT (SELECT coalesce(max(id),0) FROM decisions), (SELECT value FROM meta WHERE key='fusion_outings_generation')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

/// The learned same-thing question, kept for one revision of the archive, so that one answer learns it
/// once (Python learned it twice per answer: once for suggestions, once for the review).
pub struct SameThing {
    pub revision: Vec<i64>,
    pub facts: Vec<Facts>,
    pub model: Model,
    pub pairs: Vec<Pair>,
    pub levels: fusion::Levels,
    pub cutoff: f64,
    pub trace: fusion::Trace,
}

impl SameThing {
    pub fn learn(con: &Connection) -> skrynia_store::Result<SameThing> {
        let revision = thing_revision(con)?;
        let facts = crate::facts::load_with_user_labels(con, 1)?;
        let parents = fusion::label_parents(con)?;
        let a = fusion::same_thing().affinities(&facts, &parents, false);
        let levels = fusion::levels(&facts, &a.pairs, &a.model.graphs);
        Ok(SameThing {
            revision,
            facts,
            model: a.model,
            pairs: a.pairs,
            levels,
            cutoff: a.cutoff,
            trace: a.trace,
        })
    }

    /// The cached question if the archive has not changed since, else a fresh one.
    pub fn current(cache: &mut Option<SameThing>, con: &Connection) -> skrynia_store::Result<()> {
        let revision = thing_revision(con)?;
        if cache.as_ref().map_or(true, |c| c.revision != revision) {
            *cache = Some(SameThing::learn(con)?);
        }
        Ok(())
    }

    /// Scores of the candidate pairs; with `omit_shared` the shared-labels graph has no say, so a label never
    /// proves itself.
    pub fn scores(&self, omit_shared: bool) -> Vec<f64> {
        let mut levels = self.levels.clone();
        if omit_shared {
            if let Some(c) = self.model.graphs.iter().position(|g| g.rule() == "labels") {
                levels.clear_column(c);
            }
        }
        self.model.score(&levels)
    }

    /// What each graph said about one link, and whether its vote counted (shared labels do not, for
    /// suggestions).
    pub fn explain_link(&self, a: &str, b: &str) -> Vec<(GraphVote, bool)> {
        let at = |id: &str| {
            self.facts
                .binary_search_by(|f| f.id.as_str().cmp(id))
                .ok()
                .or_else(|| self.facts.iter().position(|f| f.id == id))
        };
        match (at(a), at(b)) {
            (Some(i), Some(j)) => {
                let (x, y) = (i.min(j), i.max(j));
                self.model
                    .explain_pair(&self.facts[x], &self.facts[y])
                    .into_iter()
                    .zip(self.model.graphs.iter())
                    .map(|(vote, g)| (vote, g.rule() != "labels"))
                    .collect()
            }
            _ => Vec::new(),
        }
    }
}

/// Python `fusion.thing_revision`: [last decision, outings generation].
pub fn thing_revision(con: &Connection) -> rusqlite::Result<Vec<i64>> {
    let last: i64 = con.query_row("SELECT coalesce(max(id),0) FROM decisions", [], |r| {
        r.get(0)
    })?;
    let generation: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='fusion_outings_generation'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(vec![
        last,
        generation.and_then(|g| g.parse().ok()).unwrap_or(0),
    ])
}

/// Suggestions ready to publish.
pub struct Plan {
    pub revision: (i64, Option<String>),
    pub labels: usize,
    pub suggestions: Vec<Suggestion>,
    /// Full reasons per suggestion: anchors, paths and each link's graph votes.
    pub reasons: Vec<Value>,
}

/// Compute a fresh set of unanswered suggestions from the user's own marks (Python `checks.user_marks`
/// without the write). Reads only; `cache` keeps the learned same-thing question between calls.
pub fn plan(con: &Connection, cache: &mut Option<SameThing>) -> skrynia_store::Result<Plan> {
    let generation = revision(con)?;
    let mut active: IndexMap<String, IndexMap<String, f64>> = IndexMap::new();
    let mut periods: HashMap<String, Value> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT s.file_id,s.label_id,s.value,l.extra FROM trusted_label_statements s \
             JOIN label_details l ON l.id=s.label_id JOIN files f ON f.id=s.file_id \
             WHERE s.user_id=1 AND f.trashed_at IS NULL AND f.sensitive=0 AND l.type<>'event'",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let (fid, lid, value, extra): (String, String, f64, Option<String>) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            active.entry(lid.clone()).or_default().insert(fid, value);
            periods.entry(lid).or_insert_with(|| {
                extra
                    .and_then(|e| serde_json::from_str::<Value>(&e).ok())
                    .and_then(|e| e.get("period").cloned())
                    .unwrap_or(Value::Null)
            });
        }
    }
    if active.is_empty() {
        return Ok(Plan {
            revision: generation,
            labels: 0,
            suggestions: Vec::new(),
            reasons: Vec::new(),
        });
    }
    SameThing::current(cache, con)?;
    let thing = cache.as_ref().expect("learned above");
    let links = adjacency(
        &thing.facts,
        &thing.pairs,
        &thing.scores(true),
        thing.cutoff,
    );
    let mut current = HashSet::new();
    {
        let mut st = con.prepare(
            "SELECT fl.file_id,fl.label_id FROM label_statements fl JOIN files f ON f.id=fl.file_id \
             WHERE fl.sign=1 AND f.trashed_at IS NULL AND f.sensitive=0 \
               AND NOT EXISTS (SELECT 1 FROM label_statements no \
                  WHERE no.file_id=fl.file_id AND no.label_id=fl.label_id AND no.source='user' AND no.sign<0)",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            current.insert((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
        }
    }
    let mut dates: HashMap<String, Option<String>> = HashMap::new();
    {
        let mut st = con.prepare("SELECT id,substr(taken_at,1,10) FROM files")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            dates.insert(r.get(0)?, r.get(1)?);
        }
    }
    let eligible = |lid: &str, fid: &str| -> bool {
        let period = periods.get(lid).filter(|p| truthy(p));
        let date = dates.get(fid).cloned().flatten().filter(|d| !d.is_empty());
        match (period, date) {
            (Some(p), Some(d)) => {
                let from = p
                    .get("from")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("");
                let to = p
                    .get("to")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("9999");
                from <= d.as_str() && d.as_str() <= to
            }
            _ => true,
        }
    };
    let histories = linked_history(con, &feedback(con)?)?;
    let suggestions = propose(&active, &current, &links, &histories, &eligible);
    let reasons = suggestions
        .iter()
        .map(|s| reasons(thing, &links, s))
        .collect();
    Ok(Plan {
        revision: generation,
        labels: active.len(),
        suggestions,
        reasons,
    })
}

fn link_reason(thing: &SameThing, a: &str, b: &str, weight: f64) -> Value {
    let graphs: Vec<Value> = thing
        .explain_link(a, b)
        .into_iter()
        .map(|(v, counted)| json!({"graph": v.graph, "level": v.level, "vote": fusion::round(v.vote, 3), "counted": counted}))
        .collect();
    json!({"from": a, "to": b, "weight": weight, "graphs": graphs})
}

/// Why a suggestion was made: every anchor, its path of one or two links, and what every graph said about
/// each link. Nothing in a suggestion comes from outside these graphs.
pub fn reasons(thing: &SameThing, links: &Links, s: &Suggestion) -> Value {
    let anchors: Vec<Value> = s
        .contributions
        .iter()
        .map(|c| {
            let links = match &c.path.via {
                None => vec![link_reason(thing, &c.anchor, &s.file, c.path.strength)],
                Some(via) => {
                    let w = |x: &str, y: &str| links.get(x).and_then(|m| m.get(y)).copied().unwrap_or(0.0);
                    vec![link_reason(thing, &c.anchor, via, w(&c.anchor, via)), link_reason(thing, via, &s.file, w(via, &s.file))]
                }
            };
            json!({"anchor": c.anchor, "mark": c.mark, "value": c.value, "strength": c.path.strength, "links": links})
        })
        .collect();
    json!({"file": s.file, "label": s.label, "sign": s.sign, "confidence": s.confidence, "prior": s.prior,
           "impact": s.impact, "trust": s.trust, "acceptance": s.acceptance, "cutoff": thing.cutoff,
           "anchors": anchors})
}

/// What a publish did.
#[derive(Debug, PartialEq)]
pub enum Published {
    /// The archive changed while computing; compute again.
    Retry,
    Done {
        labels: usize,
        suggested: usize,
    },
}

/// Replace `label_suggestions` with the plan in one transaction (run it through the writer at background
/// priority). Full reasons go to meta `label_suggestion_reasons`, keyed by file and label.
pub fn publish(con: &Connection, plan: &Plan) -> skrynia_store::Result<Published> {
    if revision(con)? != plan.revision {
        return Ok(Published::Retry);
    }
    con.execute("DELETE FROM label_suggestions", [])?;
    let mut insert = con.prepare("INSERT INTO label_suggestions VALUES(?,?,?,?,?,?,?)")?;
    let mut by_key = serde_json::Map::new();
    for (s, why) in plan.suggestions.iter().zip(&plan.reasons) {
        insert.execute(params![
            s.file,
            s.label,
            s.sign,
            s.confidence,
            s.prior,
            s.impact,
            skrynia_store::dumps(&s.evidence())
        ])?;
        by_key.insert(format!("{}|{}", s.file, s.label), why.clone());
    }
    con.execute(
        "INSERT OR REPLACE INTO meta(key,value) VALUES('label_suggestion_reasons',?)",
        [skrynia_store::dumps(
            &json!({"revision": [plan.revision.0, plan.revision.1], "suggestions": by_key}),
        )],
    )?;
    Ok(Published::Done {
        labels: plan.labels,
        suggested: plan.suggestions.len(),
    })
}

/// The reasons of one published suggestion, for the page.
pub fn reasons_of(
    con: &Connection,
    file: &str,
    label: &str,
) -> skrynia_store::Result<Option<Value>> {
    let stored: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='label_suggestion_reasons'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(stored
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["suggestions"].get(format!("{file}|{label}")).cloned()))
}

/// Suggestions per label, for tests and the journal.
pub fn by_label(suggestions: &[Suggestion]) -> BTreeMap<String, Vec<&Suggestion>> {
    let mut out: BTreeMap<String, Vec<&Suggestion>> = BTreeMap::new();
    for s in suggestions {
        out.entry(s.label.clone()).or_default().push(s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(edges: &[(&str, &str, f64)]) -> Links {
        let mut l = Links::new();
        for (a, b, w) in edges {
            l.entry(a.to_string())
                .or_default()
                .insert(b.to_string(), *w);
            l.entry(b.to_string())
                .or_default()
                .insert(a.to_string(), *w);
        }
        l
    }

    #[test]
    fn influence_keeps_the_strongest_path_and_skips_anchors() {
        let l = links(&[
            ("a", "b", 0.9),
            ("b", "c", 0.8),
            ("a", "c", 0.5),
            ("c", "d", 0.9),
            ("d", "e", 0.9),
        ]);
        let anchors: IndexMap<String, f64> = [("a".to_string(), 0.9)].into_iter().collect();
        let r = influence(&anchors, &l);
        assert_eq!(
            r["b"]["a"].1,
            Path {
                via: None,
                strength: 0.9
            }
        );
        let c = &r["c"]["a"];
        assert_eq!(c.1.via.as_deref(), Some("b"));
        assert!((c.1.strength - 0.72).abs() < 1e-12);
        assert_eq!(r["d"]["a"].1.via.as_deref(), Some("c"));
        assert!(!r.contains_key("e"), "three links away is too far");
        assert!(!r.contains_key("a"));
    }

    #[test]
    fn trust_starts_at_nine_in_ten_and_learns() {
        assert!((learn_trust(&[]) - 0.9).abs() < 1e-12);
        let wrong = learn_trust(&[(0.9, false, 1.0); 5]);
        let right = learn_trust(&[(0.9, true, 1.0); 5]);
        assert!(wrong < 0.9 && right > 0.9);
    }

    #[test]
    fn a_suggestion_names_every_anchor_that_reached_it() {
        let l = links(&[("a", "x", 0.9), ("b", "x", 0.8), ("c", "x", 0.7)]);
        let mut anchors = IndexMap::new();
        anchors.insert(
            "L".to_string(),
            [("a", 0.99), ("b", 0.99), ("c", -0.99)]
                .iter()
                .map(|(f, v)| (f.to_string(), *v))
                .collect(),
        );
        let out = propose(&anchors, &HashSet::new(), &l, &HashMap::new(), &|_, _| true);
        assert_eq!(out.len(), 1);
        let s = &out[0];
        assert_eq!((s.file.as_str(), s.sign), ("x", 1));
        let names: Vec<&str> = s.contributions.iter().map(|c| c.anchor.as_str()).collect();
        assert_eq!(names, ["a", "b", "c"]);
        assert!(
            s.contributions[2].value < 0.0,
            "the rejecting mark is listed too"
        );
        assert_eq!(s.evidence().as_array().unwrap().len(), 3);
    }

    #[test]
    fn an_existing_label_is_not_proposed_again() {
        let l = links(&[("a", "x", 0.9)]);
        let mut anchors = IndexMap::new();
        anchors.insert(
            "L".to_string(),
            [("a".to_string(), 0.99)].into_iter().collect(),
        );
        let existing: HashSet<(String, String)> =
            [("x".to_string(), "L".to_string())].into_iter().collect();
        assert!(propose(&anchors, &existing, &l, &HashMap::new(), &|_, _| true).is_empty());
    }
}
