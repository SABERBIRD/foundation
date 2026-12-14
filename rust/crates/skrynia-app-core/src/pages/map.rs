//! «Карта зв'язків»: a sparse map of the archive's files where every line is one pair's vote
//! (port of the old app's `graph_map.py` and `/graph-map/data`). The coordinates come from the
//! strongest attracting links of one chosen view; the colours show the chosen view's votes.
//! Nothing here changes the archive.
//!
//! The map is built once per archive revision (files, their dates, the outing generation and the
//! last decision), on the caller's thread, and kept until the archive changes.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_graphs::facts::{load_with_user_labels, Facts};
use skrynia_graphs::fusion::{label_parents, learn_outing, levels, same_thing, Model};
use skrynia_graphs::graphs::{
    self, candidates, cosine, event_graphs, km, union, Graph, Pair, DAY, HOUR, MIN,
};
use skrynia_review::findings;

use super::{hits, s};
use crate::{err, Core, Res};

const SUMMARY: &str = "all";
/// Links kept per file for the layout (the established visual candidate budget).
const NEIGHBOURS: usize = 8;
const MAX_LINES: usize = 16_000;

/// One question the map shows: the learned model, its decision boundary and cached weights.
struct Asked {
    key: &'static str,
    label: &'static str,
    model: Model,
    weights: Vec<Vec<f64>>,
    cutoff: f64,
}

pub struct Atlas {
    token: String,
    facts: Vec<Facts>,
    index: HashMap<String, usize>,
    nodes: Vec<Value>,
    /// Probe graphs scored on their own levels (the look is measured separately).
    raw: Vec<Box<dyn Graph>>,
    /// (option key, family, index into `raw`; None for the measured look), in display order.
    streams: Vec<(String, String, Option<usize>)>,
    /// Votes for the raw graphs no question learned (by index into `raw`).
    probes: HashMap<usize, Vec<f64>>,
    asked: Vec<Asked>,
    options: Vec<Value>,
    links: Vec<Pair>,
    scores: HashMap<String, Vec<f32>>,
    layouts: Mutex<HashMap<String, Arc<Vec<[f64; 2]>>>>,
    label_names: HashMap<String, String>,
}

static CACHE: Mutex<Option<Arc<Atlas>>> = Mutex::new(None);

/// The `graph_map` page: `action` is view (default), focus, pair or preview.
pub fn page(core: &Core, args: &Value) -> Res<Value> {
    let con = core.reader()?;
    let action = match s(args, "action") {
        "" => "view",
        a => a,
    };
    let hidden = findings::hidden(&con).map_err(err)?;
    let dates = visible(&con, &hidden)?;
    if action == "preview" {
        let id = s(args, "file").to_string();
        if !dates.iter().any(|(f, _)| *f == id) {
            return Err("Файл недоступний на карті.".into());
        }
        return Ok(hits(&con, &[id])?.pop().unwrap_or(Value::Null));
    }
    let atlas = atlas(&con, &dates)?;
    let pick = |name: &str| match s(args, name) {
        "" => SUMMARY.to_string(),
        v => v.to_string(),
    };
    let view = pick("view");
    let mut layout = pick("layout");
    if layout == "active" {
        layout = view.clone();
    }
    if !atlas.scores.contains_key(&view) || !atlas.scores.contains_key(&layout) {
        return Err("Ця ознака недоступна.".into());
    }
    let fresh = s(args, "token") != atlas.token;
    let mut out = json!({"token": atlas.token});
    match action {
        "view" => {
            let (scores, counts) = atlas.overview(&view);
            out["scores"] = json!(scores);
            out["counts"] = json!(counts);
            out["lines"] = json!(atlas.lines(&view));
            out["layout"] = json!(layout);
            if fresh {
                out["nodes"] = json!(atlas.nodes);
                out["options"] = json!(atlas.options);
            }
            if fresh || s(args, "positions") != layout {
                out["points"] = json!(*atlas.positions(&layout));
            }
        }
        _ if fresh => out["changed"] = json!(true),
        "focus" | "pair" => {
            let anchor = *atlas
                .index
                .get(s(args, "anchor"))
                .ok_or("Опорний файл недоступний.")?;
            if action == "focus" {
                let (scores, lines) = atlas.focus(&view, anchor);
                out["scores"] = json!(scores);
                out["lines"] = json!(lines);
            } else {
                let target = atlas
                    .index
                    .get(s(args, "target"))
                    .copied()
                    .filter(|t| *t != anchor)
                    .ok_or("Пара файлів недоступна.")?;
                let detail = atlas.detail(anchor, target);
                for (k, v) in detail.as_object().unwrap() {
                    out[k] = v.clone();
                }
            }
        }
        _ => return Err("Пара файлів недоступна.".into()),
    }
    Ok(out)
}

/// Files the map may show, with their dates (not sensitive, not in the trash, not hidden).
fn visible(con: &Connection, hidden: &HashSet<String>) -> Res<Vec<(String, String)>> {
    let mut st = con
        .prepare(
            "SELECT id, coalesce(taken_at,'') FROM files WHERE sensitive=0 AND trashed_at IS NULL ORDER BY id",
        )
        .map_err(err)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(err)?;
    let mut out = Vec::new();
    for r in rows {
        let r = r.map_err(err)?;
        if !hidden.contains(&r.0) {
            out.push(r);
        }
    }
    Ok(out)
}

fn atlas(con: &Connection, dates: &[(String, String)]) -> Res<Arc<Atlas>> {
    let generation: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='fusion_outings_generation'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    let decision: i64 = con
        .query_row("SELECT coalesce(max(id),0) FROM decisions", [], |r| {
            r.get(0)
        })
        .map_err(err)?;
    let mut h = DefaultHasher::new();
    (dates, &generation, decision).hash(&mut h);
    let token = format!("{:016x}", h.finish());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = cache.as_ref().filter(|a| a.token == token) {
        return Ok(a.clone());
    }
    let keep: HashMap<&str, &str> = dates
        .iter()
        .map(|(i, d)| (i.as_str(), d.as_str()))
        .collect();
    let facts: Vec<Facts> = load_with_user_labels(con, 1)
        .map_err(err)?
        .into_iter()
        .filter(|f| keep.contains_key(f.id.as_str()))
        .collect();
    let parents = label_parents(con).map_err(err)?;
    let mut label_names = HashMap::new();
    {
        let mut st = con
            .prepare("SELECT id, name FROM label_details")
            .map_err(err)?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(err)?;
        for r in rows {
            let (id, name) = r.map_err(err)?;
            label_names.insert(id, name);
        }
    }
    let atlas = Arc::new(Atlas::build(token, facts, &keep, parents, label_names));
    *cache = Some(atlas.clone());
    Ok(atlas)
}

// ---------------------------------------------------------------- votes

/// Graphs that only repeat «they came in together» on a pair that did come in one import, in one folder:
/// there the folder, the format, the camera and a date that is only the copy date are consequences of
/// that one import, not separate news, so on that pair they count as one (the strongest, plus a quarter
/// of the rest). On every other pair each graph is its own witness and counts in full (the user,
/// 2026-12-13: time, folder, format and camera say different things; they coincide only on an import).
fn repeats_import(g: &dyn Graph, a: &Facts, b: &Facts) -> bool {
    match g.family() {
        "location" | "format" | "device" => true,
        "time" => !(a.reliable() && b.reliable()),
        _ => false,
    }
}

/// A graph's learned vote on the map's −1…1 scale (×99 when shown).
fn shown(w: f64) -> f64 {
    (w / 2.0).tanh()
}

/// Votes for a graph that no question learned (a probe shown only on the map): how much more often each
/// level is seen among pairs the time-and-place question finds together than among random pairs. The
/// same m/u as a learned vote, estimated from the question's answer instead of learned with it.
fn probe_votes(facts: &[Facts], g: &dyn Graph, q: &Asked, links: &[Pair]) -> Option<Vec<f64>> {
    const EPS: f64 = 1e-3;
    let n = g.levels().len();
    if n == 0 {
        return None;
    }
    let random = graphs::random_pairs(facts.len(), 10_000, 7);
    let step = (links.len() / 50_000).max(1);
    let mut pairs: Vec<Pair> = links.iter().step_by(step).copied().collect();
    pairs.extend(random.iter().copied());
    let p = q.model.score(&levels(facts, &pairs, &q.model.graphs));
    let (mut m, mut u) = (vec![0.0; n], vec![0.0; n]);
    for (k, (a, b)) in pairs.iter().enumerate() {
        if let Some(l) = g.level(&facts[*a], &facts[*b]).filter(|l| *l < n) {
            m[l] += p[k];
            if k >= pairs.len() - random.len() {
                u[l] += 1.0;
            }
        }
    }
    let (sm, su): (f64, f64) = (m.iter().sum(), u.iter().sum());
    if sm <= 0.0 || su <= 0.0 {
        return None;
    }
    Some(
        m.iter()
            .zip(&u)
            .map(|(m, u)| ((m / sm).clamp(EPS, 1.0 - EPS) / (u / su).clamp(EPS, 1.0 - EPS)).ln())
            .collect(),
    )
}

/// Average the known values of each row; unknown stays unknown, never a zero vote.
fn average(columns: &[Vec<f64>], rows: usize) -> Vec<f64> {
    (0..rows)
        .map(|r| {
            let (sum, count) = columns
                .iter()
                .map(|c| c[r])
                .filter(|v| v.is_finite())
                .fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
            if count > 0 {
                sum / count as f64
            } else {
                f64::NAN
            }
        })
        .collect()
}

fn vote(v: f64) -> Option<i64> {
    v.is_finite().then(|| (v * 99.0).round() as i64)
}

// ---------------------------------------------------------------- building

impl Atlas {
    fn build(
        token: String,
        facts: Vec<Facts>,
        dates: &HashMap<&str, &str>,
        parents: BTreeMap<String, Vec<String>>,
        label_names: HashMap<String, String>,
    ) -> Atlas {
        let index = facts
            .iter()
            .enumerate()
            .map(|(i, f)| (f.id.clone(), i))
            .collect();
        let nodes = facts
            .iter()
            .map(|f| {
                let date: String = dates
                    .get(f.id.as_str())
                    .copied()
                    .unwrap_or("")
                    .chars()
                    .take(19)
                    .collect();
                json!({"id": f.id, "name": f.names.first().cloned().unwrap_or_else(|| f.id.chars().take(12).collect()),
                       "date": date, "ext": f.ext, "kind": f.kind})
            })
            .collect();
        let mut raw: Vec<Box<dyn Graph>> = Vec::new();
        let mut streams = Vec::new();
        let mut all: Vec<Box<dyn Graph>> = event_graphs(false);
        all.push(Box::new(graphs::SharedLabels::new(parents.clone())));
        all.push(Box::new(graphs::Arrival));
        all.push(Box::new(graphs::ImageQuality::default()));
        all.push(Box::new(graphs::People));
        for mut g in all {
            let key = format!("raw:{}", g.name());
            if g.as_any().is::<graphs::Look>() {
                // The measured cosine is shown even where the look levels have no calibration.
                streams.push((key, g.family().to_string(), None));
                continue;
            }
            g.prepare(&facts);
            streams.push((key, g.family().to_string(), Some(raw.len())));
            raw.push(g);
        }
        let mut asked = Vec::new();
        let mut link_set: HashSet<Pair> = local_links(&facts);
        if facts.len() > 1 {
            let rules = candidates(&facts, None);
            let pairs = union(&rules);
            if !pairs.is_empty() {
                let (model, _) = learn_outing(&facts, &pairs, &rules, None);
                link_set.extend(pairs.iter().copied());
                asked.push(Asked {
                    key: "outing",
                    label: "Пов'язані часом і місцем",
                    weights: model.weights(),
                    model,
                    cutoff: 0.5,
                });
            }
            let a = same_thing().affinities(&facts, &parents, false);
            if !a.pairs.is_empty() {
                link_set.extend(a.pairs.iter().copied());
                asked.push(Asked {
                    key: "thing",
                    label: "Схожі за вмістом",
                    weights: a.model.weights(),
                    model: a.model,
                    cutoff: a.cutoff,
                });
            }
        }
        let mut options = vec![json!({"id": SUMMARY, "label": "Усі ознаки", "group": "Збірні"})];
        for q in &asked {
            options.push(json!({"id": q.key, "label": q.label, "group": "Збірні"}));
        }
        for (key, _, _) in &streams {
            options.push(json!({"id": key, "label": &key[4..], "group": "Окремі"}));
        }
        let mut links: Vec<Pair> = link_set.into_iter().collect();
        links.sort_unstable();
        let mut atlas = Atlas {
            token,
            facts,
            index,
            nodes,
            raw,
            streams,
            probes: HashMap::new(),
            asked,
            options,
            links: Vec::new(),
            scores: HashMap::new(),
            layouts: Mutex::new(HashMap::new()),
            label_names,
        };
        if let Some(outing) = atlas.asked.iter().find(|q| q.key == "outing") {
            for (c, g) in atlas.raw.iter().enumerate() {
                let learned = atlas
                    .asked
                    .iter()
                    .any(|q| q.model.graphs.iter().any(|m| m.name() == g.name()));
                if !learned {
                    if let Some(w) = probe_votes(&atlas.facts, g.as_ref(), outing, &links) {
                        atlas.probes.insert(c, w);
                    }
                }
            }
        }
        let mut scores: HashMap<String, Vec<f32>> = HashMap::new();
        for chunk in links.chunks(16_384) {
            for (key, values) in atlas.score(chunk) {
                scores
                    .entry(key)
                    .or_default()
                    .extend(values.iter().map(|v| *v as f32));
            }
        }
        for o in &atlas.options {
            scores
                .entry(o["id"].as_str().unwrap().to_string())
                .or_default();
        }
        atlas.links = links;
        atlas.scores = scores;
        atlas
    }

    /// Every view's score for some pairs (NaN where the view knows nothing about the pair). A single
    /// graph shows the vote it has in the archive (learned by one of the two questions, or for a probe
    /// measured against them), never just its level's position; a question shows its verdict, with
    /// the graphs that only repeat one import counted once on such a pair.
    fn score(&self, pairs: &[Pair]) -> Vec<(String, Vec<f64>)> {
        let f = &self.facts;
        let rows = pairs.len();
        let mut out = Vec::new();
        let mut families: BTreeMap<String, Vec<Vec<f64>>> = BTreeMap::new();
        let raw_levels = levels(f, pairs, &self.raw);
        let asked_levels: Vec<_> = self
            .asked
            .iter()
            .map(|q| levels(f, pairs, &q.model.graphs))
            .collect();
        let learned = |name: &str| {
            self.asked.iter().enumerate().find_map(|(qi, q)| {
                q.model
                    .graphs
                    .iter()
                    .position(|g| g.name() == name)
                    .map(|c| (qi, c))
            })
        };
        for (key, family, at) in &self.streams {
            let values: Vec<f64> = if let Some((qi, c)) = learned(&key[4..]) {
                let w = &self.asked[qi].weights[c];
                (0..rows)
                    .map(|r| {
                        let l = asked_levels[qi].get(r, c);
                        if l >= 0 {
                            w.get(l as usize).copied().map(shown).unwrap_or(f64::NAN)
                        } else {
                            f64::NAN
                        }
                    })
                    .collect()
            } else if let Some(w) = at.and_then(|c| self.probes.get(&c).map(|w| (c, w))) {
                let (c, w) = w;
                (0..rows)
                    .map(|r| {
                        let l = raw_levels.get(r, c);
                        if l >= 0 {
                            w.get(l as usize).copied().map(shown).unwrap_or(f64::NAN)
                        } else {
                            f64::NAN
                        }
                    })
                    .collect()
            } else {
                vec![f64::NAN; rows]
            };
            families
                .entry(family.clone())
                .or_default()
                .push(values.clone());
            out.push((key.clone(), values));
        }
        for (qi, q) in self.asked.iter().enumerate() {
            let lv = &asked_levels[qi];
            let cut = q.cutoff.clamp(1e-6, 1.0 - 1e-6);
            let prior = q.model.prior.clamp(1e-6, 1.0 - 1e-6);
            let start = (prior / (1.0 - prior)).ln() - (cut / (1.0 - cut)).ln();
            let cols = q.model.graphs.len();
            let total: Vec<f64> = (0..rows)
                .map(|r| {
                    let (a, b) = (&f[pairs[r].0], &f[pairs[r].1]);
                    let one_import = graphs::Arrival.level(a, b) == Some(0);
                    let (mut sum, mut known) = (0.0, false);
                    let mut repeated: Vec<f64> = Vec::new();
                    for (c, g) in q.model.graphs.iter().enumerate() {
                        let l = lv.get(r, c);
                        let Some(w) = (l >= 0).then(|| q.weights[c].get(l as usize)).flatten()
                        else {
                            continue;
                        };
                        known = true;
                        if one_import && repeats_import(g.as_ref(), a, b) {
                            repeated.push(*w);
                        } else {
                            sum += w;
                        }
                    }
                    if !known {
                        return f64::NAN;
                    }
                    if let Some(strongest) = repeated
                        .iter()
                        .copied()
                        .max_by(|x, y| x.abs().total_cmp(&y.abs()))
                    {
                        sum += strongest + 0.25 * (repeated.iter().sum::<f64>() - strongest);
                    }
                    // relative to this question's own boundary: neutral sits at its cut
                    shown(start + sum)
                })
                .collect();
            out.push((q.key.to_string(), total));
            for (c, g) in q.model.graphs.iter().enumerate().take(cols) {
                let w = &q.weights[c];
                let v = (0..rows)
                    .map(|r| {
                        let l = lv.get(r, c);
                        if l >= 0 {
                            w.get(l as usize).copied().map(shown).unwrap_or(f64::NAN)
                        } else {
                            f64::NAN
                        }
                    })
                    .collect();
                families.entry(g.family().to_string()).or_default().push(v);
            }
        }
        // Each evidence family contributes once, even when used by several questions.
        let per_family: Vec<Vec<f64>> = families.values().map(|c| average(c, rows)).collect();
        out.push((SUMMARY.to_string(), average(&per_family, rows)));
        out
    }

    fn overview(&self, key: &str) -> (Vec<Option<i64>>, Vec<usize>) {
        let scores = &self.scores[key];
        let n = self.facts.len();
        let mut totals = vec![0.0f64; n];
        let mut counts = vec![0usize; n];
        for (k, (a, b)) in self.links.iter().enumerate() {
            let v = scores[k] as f64;
            if v.is_finite() {
                for e in [*a, *b] {
                    totals[e] += v;
                    counts[e] += 1;
                }
            }
        }
        let values = (0..n)
            .map(|i| {
                if counts[i] > 0 {
                    vote(totals[i] / counts[i] as f64)
                } else {
                    None
                }
            })
            .collect();
        (values, counts)
    }

    fn positions(&self, key: &str) -> Arc<Vec<[f64; 2]>> {
        if let Some(p) = self.layouts.lock().unwrap().get(key) {
            return p.clone();
        }
        let scores = &self.scores[key];
        let edges = edge_subset(scores, &self.links, self.facts.len(), NEIGHBOURS, true);
        let weighted: Vec<(usize, usize, f64)> = edges
            .iter()
            .map(|k| (self.links[*k].0, self.links[*k].1, 1.0 / scores[*k] as f64))
            .collect();
        let points = Arc::new(layout_points(self.facts.len(), &weighted));
        self.layouts
            .lock()
            .unwrap()
            .insert(key.to_string(), points.clone());
        points
    }

    fn lines(&self, key: &str) -> Vec<[i64; 3]> {
        let scores = &self.scores[key];
        let mut edges = edge_subset(scores, &self.links, self.facts.len(), 4, false);
        // Keep the overview legible. Choosing an anchor checks every other file.
        if edges.len() > MAX_LINES {
            let last = (edges.len() - 1) as f64;
            edges = (0..MAX_LINES)
                .map(|i| edges[(i as f64 * last / (MAX_LINES - 1) as f64) as usize])
                .collect();
        }
        edges
            .iter()
            .map(|k| {
                let (a, b) = self.links[*k];
                [
                    a as i64,
                    b as i64,
                    (scores[*k] as f64 * 99.0).round() as i64,
                ]
            })
            .collect()
    }

    fn focus(&self, key: &str, anchor: usize) -> (Vec<Option<i64>>, Vec<Value>) {
        let others: Vec<usize> = (0..self.facts.len()).filter(|i| *i != anchor).collect();
        let pairs: Vec<Pair> = others.iter().map(|i| (anchor, *i)).collect();
        let scores = self
            .score(&pairs)
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
            .unwrap_or_default();
        let mut values: Vec<Option<i64>> = scores.iter().map(|v| vote(*v)).collect();
        values.insert(anchor, None);
        let mut order: Vec<usize> = (0..scores.len())
            .filter(|k| scores[*k].is_finite() && scores[*k] != 0.0)
            .collect();
        order.sort_by(|x, y| scores[*y].abs().total_cmp(&scores[*x].abs()));
        order.truncate(64);
        let lines = order
            .iter()
            .map(|k| json!([anchor, others[*k], values[others[*k]]]))
            .collect();
        (values, lines)
    }

    /// What one graph measured for a pair, in words.
    fn measure(&self, g: &dyn Graph, a: &Facts, b: &Facts) -> Option<String> {
        let any = g.as_any();
        let mut text = if any.is::<graphs::Look>() {
            if a.look.is_none() || b.look.is_none() {
                return None;
            }
            match g.level(a, b) {
                Some(v) => g.levels()[v].clone(),
                None => "виміряна косинусна схожість".to_string(),
            }
        } else {
            g.levels().get(g.level(a, b)?)?.clone()
        };
        if let Some(labels) = any.downcast_ref::<graphs::SharedLabels>() {
            if let Some(name) = labels.witness(a, b).and_then(|l| self.label_names.get(&l)) {
                text = format!("{name} · {text}");
            }
        }
        if any.is::<graphs::Place>() {
            if let (Some(p), Some(q)) = (a.gps, b.gps) {
                let d = km(p, q);
                text = if d < 1.0 {
                    format!("{:.0} м", d * 1000.0)
                } else {
                    format!("{d:.2} км")
                };
            }
        }
        if any.is::<graphs::Time>() {
            if let (Some(x), Some(y)) = (a.t, b.t) {
                let gap = (x - y).abs();
                text = if gap >= DAY {
                    format!("{:.1} діб · {text}", gap / DAY)
                } else if gap >= HOUR {
                    format!("{:.1} год · {text}", gap / HOUR)
                } else if gap >= MIN {
                    format!("{:.1} хв · {text}", gap / MIN)
                } else {
                    format!("{gap:.0} с · {text}")
                };
            }
        }
        if let (true, Some(x), Some(y)) = (any.is::<graphs::Look>(), &a.look, &b.look) {
            text = format!("{text} · косинус {:.2}", cosine(x, y));
        }
        Some(text)
    }

    fn detail(&self, i: usize, j: usize) -> Value {
        let (a, b) = (&self.facts[i], &self.facts[j]);
        let result = self.score(&[(i, j)]);
        let scores: serde_json::Map<String, Value> = result
            .iter()
            .map(|(k, v)| (k.clone(), json!(vote(v[0]))))
            .collect();
        let plain_look = graphs::Look::plain();
        let signals: Vec<Value> = self
            .streams
            .iter()
            .map(|(key, _, at)| {
                let g: &dyn Graph = match at {
                    Some(c) => self.raw[*c].as_ref(),
                    None => &plain_look,
                };
                json!({"graph": &key[4..], "level": self.measure(g, a, b), "score": scores.get(key)})
            })
            .collect();
        let mut questions = serde_json::Map::new();
        for q in &self.asked {
            let rows: Vec<Value> = q
                .model
                .graphs
                .iter()
                .enumerate()
                .map(|(c, g)| {
                    let score = g
                        .level(a, b)
                        .and_then(|l| q.weights[c].get(l))
                        .map(|w| (99.0 * shown(*w)).round() as i64);
                    json!({"graph": g.name(), "level": self.measure(g.as_ref(), a, b), "score": score})
                })
                .collect();
            questions.insert(q.key.to_string(), json!(rows));
        }
        json!({"scores": scores, "signals": signals, "questions": questions})
    }
}

// ---------------------------------------------------------------- links and layout

/// Map-only candidate links for the facts graphs that have no blocking rule.
fn local_links(f: &[Facts]) -> HashSet<Pair> {
    let mut pairs = HashSet::new();
    let add = |i: usize, j: usize, pairs: &mut HashSet<Pair>| {
        if i != j {
            pairs.insert((i.min(j), i.max(j)));
        }
    };
    let mut buckets: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, x) in f.iter().enumerate() {
        let mut keys: Vec<String> = x.colours.keys().map(|c| format!("colour:{c}")).collect();
        keys.extend(x.arrivals.iter().map(|(b, d)| format!("arrival:{b}:{d}")));
        if !x.ext.is_empty() {
            keys.push(format!("ext:{}", x.ext));
        }
        if let Some(k) = x.kind_pic.as_deref().filter(|k| !k.is_empty()) {
            keys.push(format!("kind_pic:{k}"));
        }
        if let Some(p) = x.people {
            keys.push(format!("people:{p}"));
        }
        for k in keys {
            buckets.entry(k).or_default().push(i);
        }
    }
    for ids in buckets.values() {
        // A ring keeps each bucket connected and linear in its size.
        if ids.len() > 1 {
            for (k, i) in ids.iter().enumerate() {
                add(*i, ids[(k + 1) % ids.len()], &mut pairs);
            }
        }
    }
    let fields: [fn(&Facts) -> Option<f64>; 3] = [|x| x.t, |x| x.sharp, |x| x.brightness];
    for field in fields {
        let mut ordered: Vec<(f64, usize)> = f
            .iter()
            .enumerate()
            .filter_map(|(i, x)| field(x).filter(|v| v.is_finite()).map(|v| (v, i)))
            .collect();
        ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for w in ordered.windows(2) {
            add(w[0].1, w[1].1, &mut pairs);
        }
    }
    // Geographic neighbours by chord distance on the sphere (across the date line too).
    let points: Vec<(usize, [f64; 3])> = f
        .iter()
        .enumerate()
        .filter_map(|(i, x)| {
            let (lat, lon) = x.gps?;
            (lat.is_finite() && lon.is_finite()).then(|| {
                let (la, lo) = (lat.to_radians(), lon.to_radians());
                (i, [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()])
            })
        })
        .collect();
    if points.len() > 1 {
        let k = NEIGHBOURS.min(points.len() - 1);
        if points.len() <= 20_000 {
            for (i, p) in &points {
                let mut near: Vec<(f64, usize)> = points
                    .iter()
                    .filter(|(j, _)| j != i)
                    .map(|(j, q)| {
                        let d: f64 = (0..3).map(|c| (p[c] - q[c]).powi(2)).sum();
                        (d, *j)
                    })
                    .collect();
                near.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
                for (_, j) in &near[..k] {
                    add(*i, *j, &mut pairs);
                }
            }
        } else {
            // Very large archives: neighbours along latitude and longitude only.
            for c in [2usize, 1] {
                let mut ordered = points.clone();
                ordered.sort_by(|a, b| a.1[c].total_cmp(&b.1[c]));
                for w in ordered.windows(2) {
                    add(w[0].0, w[1].0, &mut pairs);
                }
            }
        }
    }
    // One archive-wide comparison per file, so the overview shows disagreement too.
    let n = f.len();
    if n > 1 {
        for i in 0..n.div_ceil(2) {
            if i + n / 2 < n {
                add(i, i + n / 2, &mut pairs);
            }
        }
    }
    pairs
}

/// A small, symmetric union of each file's strongest links.
fn edge_subset(
    scores: &[f32],
    links: &[Pair],
    count: usize,
    limit: usize,
    attractive: bool,
) -> Vec<usize> {
    let mut known: Vec<usize> = (0..scores.len())
        .filter(|k| {
            let v = scores[*k];
            v.is_finite() && if attractive { v > 0.0 } else { v != 0.0 }
        })
        .collect();
    known.sort_by(|x, y| scores[*y].abs().total_cmp(&scores[*x].abs()));
    let mut degree = vec![0usize; count];
    let mut chosen = Vec::new();
    for k in known {
        let (a, b) = links[k];
        if degree[a] < limit || degree[b] < limit {
            chosen.push(k);
            degree[a] += 1;
            degree[b] += 1;
        }
    }
    chosen
}

#[derive(PartialEq)]
struct Step(f64, usize);
impl Eq for Step {}
impl PartialOrd for Step {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Step {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
    }
}

fn dijkstra(adj: &[Vec<(usize, f64)>], start: usize) -> Vec<f64> {
    let mut dist = vec![f64::INFINITY; adj.len()];
    let mut heap = BinaryHeap::new();
    dist[start] = 0.0;
    heap.push(Step(0.0, start));
    while let Some(Step(d, u)) = heap.pop() {
        if d > dist[u] {
            continue;
        }
        for (v, w) in &adj[u] {
            let nd = d + w;
            if nd < dist[*v] {
                dist[*v] = nd;
                heap.push(Step(nd, *v));
            }
        }
    }
    dist
}

fn argmax(v: &[f64]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x > v[best] {
            best = i;
        }
    }
    best
}

/// Embed each connected part by three weighted-distance landmarks, then pack the parts in a square.
fn layout_points(count: usize, edges: &[(usize, usize, f64)]) -> Vec<[f64; 2]> {
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); count];
    for (a, b, w) in edges {
        adj[*a].push((*b, *w));
        adj[*b].push((*a, *w));
    }
    let mut seen = vec![false; count];
    let mut parts: Vec<Vec<usize>> = Vec::new();
    for s in 0..count {
        if seen[s] {
            continue;
        }
        seen[s] = true;
        let mut part = vec![s];
        let mut k = 0;
        while k < part.len() {
            for (v, _) in &adj[part[k]] {
                if !seen[*v] {
                    seen[*v] = true;
                    part.push(*v);
                }
            }
            k += 1;
        }
        part.sort_unstable();
        parts.push(part);
    }
    parts.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].cmp(&b[0])));
    let mut points = vec![[0.5, 0.5]; count];
    pack(&parts, [0.0, 0.0, 1.0, 1.0], &adj, &mut points);
    for p in &mut points {
        for c in p.iter_mut() {
            *c = (*c * 1e6).round() / 1e6;
        }
    }
    points
}

fn pack(groups: &[Vec<usize>], r: [f64; 4], adj: &[Vec<(usize, f64)>], out: &mut [[f64; 2]]) {
    let [x, y, w, h] = r;
    if groups.len() == 1 {
        for (id, p) in groups[0].iter().zip(embed(&groups[0], adj)) {
            out[*id] = [p[0] * w + x, p[1] * h + y];
        }
        return;
    }
    let mass: Vec<usize> = groups
        .iter()
        .scan(0, |s, g| {
            *s += g.len();
            Some(*s)
        })
        .collect();
    let total = *mass.last().unwrap() as f64;
    // Split by number of files: an isolated point gets the same area as a point in a large part.
    let half = mass
        .iter()
        .position(|m| *m as f64 >= total / 2.0)
        .unwrap_or(mass.len());
    let middle = (half + 1).clamp(1, groups.len() - 1);
    let share = mass[middle - 1] as f64 / total;
    let (first, second) = groups.split_at(middle);
    if w >= h {
        let cut = w * share;
        pack(first, [x, y, cut, h], adj, out);
        pack(second, [x + cut, y, w - cut, h], adj, out);
    } else {
        let cut = h * share;
        pack(first, [x, y, w, cut], adj, out);
        pack(second, [x, y + cut, w, h - cut], adj, out);
    }
}

fn embed(ids: &[usize], adj: &[Vec<(usize, f64)>]) -> Vec<[f64; 2]> {
    if ids.len() == 1 {
        return vec![[0.5, 0.5]];
    }
    let local: HashMap<usize, usize> = ids.iter().enumerate().map(|(k, i)| (*i, k)).collect();
    let sub: Vec<Vec<(usize, f64)>> = ids
        .iter()
        .map(|i| adj[*i].iter().map(|(v, w)| (local[v], *w)).collect())
        .collect();
    let start = argmax(&dijkstra(&sub, 0));
    let da = dijkstra(&sub, start);
    let finish = argmax(&da);
    let db = dijkstra(&sub, finish);
    let span = da[finish].max(1e-12);
    let x: Vec<f64> = (0..ids.len())
        .map(|k| (da[k] * da[k] - db[k] * db[k] + span * span) / (2.0 * span))
        .collect();
    let height: Vec<f64> = (0..ids.len())
        .map(|k| da[k] * da[k] - x[k] * x[k])
        .collect();
    let top = argmax(&height);
    let y: Vec<f64> = if height[top] <= 1e-9 {
        vec![0.5; ids.len()]
    } else {
        let dc = dijkstra(&sub, top);
        (0..ids.len())
            .map(|k| {
                (da[k] * da[k] - dc[k] * dc[k] + da[top] * da[top] - 2.0 * x[k] * x[top])
                    / (2.0 * height[top].sqrt())
            })
            .collect()
    };
    let mut xy: Vec<[f64; 2]> = x.into_iter().zip(y).map(|(a, b)| [a, b]).collect();
    let lo = [0, 1].map(|c| xy.iter().map(|p| p[c]).fold(f64::INFINITY, f64::min));
    let hi = [0, 1].map(|c| xy.iter().map(|p| p[c]).fold(f64::NEG_INFINITY, f64::max));
    let spread = [hi[0] - lo[0], hi[1] - lo[1]];
    let scale = spread[0].max(spread[1]).max(1e-9);
    for p in &mut xy {
        for c in 0..2 {
            p[c] = (p[c] - (lo[c] + spread[c] / 2.0)) / scale * 0.82 + 0.5;
        }
    }
    // Ties put several files on one spot; spread them a little so each can be picked when zoomed.
    let mut same: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (k, p) in xy.iter().enumerate() {
        same.entry(((p[0] * 1e6).round() as i64, (p[1] * 1e6).round() as i64))
            .or_default()
            .push(k);
    }
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    for tied in same.values().filter(|t| t.len() > 1) {
        let n = tied.len() as f64;
        for (m, k) in tied.iter().enumerate() {
            let angle = m as f64 * golden;
            let radius = 0.035 * ((m as f64 + 1.0) / n).sqrt();
            xy[*k][0] += angle.cos() * radius;
            xy[*k][1] += angle.sin() * radius;
        }
    }
    xy
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_keeps_parts_apart_and_inside_the_square() {
        let edges = [(0, 1, 1.0), (1, 2, 1.0), (3, 4, 2.0)];
        let p = layout_points(6, &edges);
        assert_eq!(p.len(), 6);
        for q in &p {
            assert!(q[0] > -0.1 && q[0] < 1.1 && q[1] > -0.1 && q[1] < 1.1);
        }
        assert_ne!(p[0], p[1]);
    }

    #[test]
    fn edge_subset_prefers_strong_links() {
        let links = [(0, 1), (0, 2), (1, 2)];
        let scores = [0.9f32, -0.1, f32::NAN];
        assert_eq!(edge_subset(&scores, &links, 3, 1, true), vec![0]);
        assert_eq!(edge_subset(&scores, &links, 3, 1, false), vec![0, 1]);
    }
}
