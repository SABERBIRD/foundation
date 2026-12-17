//! Fusion of many graphs into one answer (Python: `skrynia/fusion.py`).
//!
//! Every graph gives a level for a pair; every level has two learned probabilities: m (how often it is
//! seen for pairs that belong together) and u (for pairs that do not). The vote of a level is log(m / u);
//! votes are added (Fellegi–Sunter). "Don't know" is no vote. m and u stay inside [EPS, 1 − EPS], so no
//! graph is ever sure. The weights are learned from the archive itself; groups are formed without chains.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{json, Value};

use crate::facts::Facts;
use crate::graphs::{self, event_graphs, Graph, Pair, Rules};
use crate::numeric::{pairwise_sum_f64, quantile};

pub const EPS: f64 = 1e-3;
pub const ROUNDS: usize = 40;
pub const TOL: f64 = 1e-4;

/// Levels of pairs × graphs, −1 = unknown.
#[derive(Clone, Debug, Default)]
pub struct Levels {
    pub cols: usize,
    pub data: Vec<i16>,
}

impl Levels {
    pub fn rows(&self) -> usize {
        self.data.len().checked_div(self.cols).unwrap_or(0)
    }

    pub fn get(&self, row: usize, col: usize) -> i16 {
        self.data[row * self.cols + col]
    }

    pub fn set(&mut self, row: usize, col: usize, value: i16) {
        self.data[row * self.cols + col] = value;
    }

    pub fn row(&self, row: usize) -> &[i16] {
        &self.data[row * self.cols..(row + 1) * self.cols]
    }

    pub fn select(&self, rows: &[usize]) -> Levels {
        let mut data = Vec::with_capacity(rows.len() * self.cols);
        for r in rows {
            data.extend_from_slice(self.row(*r));
        }
        Levels {
            cols: self.cols,
            data,
        }
    }

    pub fn clear_column(&mut self, col: usize) {
        for r in 0..self.rows() {
            self.set(r, col, -1);
        }
    }
}

/// Levels of every pair in every graph.
pub fn levels(facts: &[Facts], pairs: &[Pair], graphs: &[Box<dyn Graph>]) -> Levels {
    let mut data = Vec::with_capacity(pairs.len() * graphs.len());
    for (i, j) in pairs {
        let (a, b) = (&facts[*i], &facts[*j]);
        for g in graphs {
            data.push(g.level(a, b).map_or(-1, |v| v as i16));
        }
    }
    Levels {
        cols: graphs.len(),
        data,
    }
}

/// Weighted share of each level (unknown ignored), smoothed and kept inside [EPS, 1 − EPS].
fn dist_column<'a>(values: impl Iterator<Item = (i16, f64)> + 'a, k: usize) -> Vec<f64> {
    let mut cnt = vec![0.0; k];
    for (v, w) in values {
        if v >= 0 {
            cnt[v as usize] += w;
        }
    }
    let cnt: Vec<f64> = cnt.into_iter().map(|c| c + 0.5).collect();
    let total = pairwise_sum_f64(&cnt);
    let p: Vec<f64> = cnt
        .iter()
        .map(|c| (c / total).clamp(EPS, 1.0 - EPS))
        .collect();
    let total = pairwise_sum_f64(&p);
    p.into_iter().map(|x| x / total).collect()
}

/// Learned m, u and prior for one question on one archive.
pub struct Model {
    pub graphs: Vec<Box<dyn Graph>>,
    pub m: Vec<Vec<f64>>,
    pub u: Vec<Vec<f64>>,
    pub prior: f64,
    pub rounds: usize,
    pub pairs: usize,
    /// How much of each graph's own vote counts (1 = all of it): less where other graphs already say
    /// the same, learned from the archive and then from his answers (`decorrelate`, `teach`).
    pub beta: Vec<f64>,
}

impl Model {
    /// The votes as they count: each graph's own vote times its share.
    pub fn weights(&self) -> Vec<Vec<f64>> {
        let mut w = self.raw_weights();
        for (c, row) in w.iter_mut().enumerate() {
            let b = self.beta.get(c).copied().unwrap_or(1.0);
            row.iter_mut().for_each(|x| *x *= b);
        }
        w
    }

    /// Each graph's own vote, as if it were the only witness (log m / u).
    pub fn raw_weights(&self) -> Vec<Vec<f64>> {
        weights_of(&self.graphs, &self.m, &self.u)
    }

    /// P(together) for rows of levels.
    pub fn score(&self, levels: &Levels) -> Vec<f64> {
        score_with(&self.weights(), self.prior, levels)
    }

    /// For the page and the journal: graph, level, m, u, vote.
    pub fn table(&self) -> Vec<Value> {
        let weights = self.weights();
        let mut rows = Vec::new();
        for (c, g) in self.graphs.iter().enumerate() {
            for (k, name) in g.levels().into_iter().enumerate() {
                rows.push(
                    json!({"graph": g.name(), "level": name, "m": round(self.m[c][k], 7),
                                 "u": round(self.u[c][k], 7), "vote": round(weights[c][k], 2),
                                 "share": round(self.beta.get(c).copied().unwrap_or(1.0), 4)}),
                );
            }
        }
        rows
    }

    /// Rebuild a learned model from `table()` rows without learning again; `None` for a table from
    /// other graphs or levels (the caller recomputes).
    pub fn from_table(
        rows: &[Value],
        prior: f64,
        mut graphs: Vec<Box<dyn Graph>>,
        params: &Value,
    ) -> Option<Model> {
        for g in &mut graphs {
            g.set_params(params.get(g.name()).unwrap_or(&json!({})));
        }
        let mut by: HashMap<(String, String), &Value> = HashMap::new();
        for r in rows {
            by.insert(
                (
                    r["graph"].as_str()?.to_string(),
                    r["level"].as_str()?.to_string(),
                ),
                r,
            );
        }
        let (mut m, mut u, mut beta) = (Vec::new(), Vec::new(), Vec::new());
        for g in &graphs {
            let mut mg = Vec::new();
            let mut ug = Vec::new();
            let mut share = 1.0;
            for lv in g.levels() {
                let r = by.get(&(g.name().to_string(), lv))?;
                mg.push(r["m"].as_f64()?);
                ug.push(r["u"].as_f64()?);
                share = r.get("share").and_then(Value::as_f64).unwrap_or(1.0);
            }
            m.push(mg);
            u.push(ug);
            beta.push(share);
        }
        Some(Model {
            graphs,
            m,
            u,
            prior,
            rounds: 0,
            pairs: 0,
            beta,
        })
    }

    /// Each graph's say about one pair: its level and the vote that level carries.
    pub fn explain_pair(&self, a: &Facts, b: &Facts) -> Vec<GraphVote> {
        let weights = self.weights();
        self.graphs
            .iter()
            .enumerate()
            .map(|(c, g)| {
                let level = g.level(a, b);
                GraphVote {
                    graph: g.name().to_string(),
                    level: level.map(|l| g.levels()[l].clone()),
                    vote: level.map_or(0.0, |l| weights[c][l]),
                }
            })
            .collect()
    }
}

/// What one graph says about one pair.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphVote {
    pub graph: String,
    /// `None`: the graph does not know (no vote).
    pub level: Option<String>,
    pub vote: f64,
}

/// Python's `float(f"{x:.{digits}g}")`.
pub fn significant(x: f64, digits: usize) -> f64 {
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    format!("{:.*e}", digits - 1, x).parse().unwrap_or(x)
}

/// Python's `round(x, digits)` for the values kept in tables (half to even on the decimal string).
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

fn weights_of(graphs: &[Box<dyn Graph>], m: &[Vec<f64>], u: &[Vec<f64>]) -> Vec<Vec<f64>> {
    graphs
        .iter()
        .enumerate()
        .map(|(c, g)| g.votes(m[c].iter().zip(&u[c]).map(|(m, u)| (m / u).ln()).collect()))
        .collect()
}

fn score_with(weights: &[Vec<f64>], prior: f64, levels: &Levels) -> Vec<f64> {
    let start = (prior / (1.0 - prior)).ln();
    (0..levels.rows())
        .map(|r| {
            let mut s = start;
            for (c, w) in weights.iter().enumerate() {
                let v = levels.get(r, c);
                if v >= 0 {
                    s += w[v as usize];
                }
            }
            1.0 / (1.0 + (-s).exp())
        })
        .collect()
}

/// Weighted isotonic regression (pool adjacent violators): the closest non-increasing sequence.
pub fn non_increasing(v: &[f64], w: &[f64]) -> Vec<f64> {
    let mut blocks: Vec<(f64, f64, usize)> = Vec::new();
    for (x, wt) in v.iter().zip(w) {
        blocks.push((*x, *wt, 1));
        while blocks.len() > 1 && blocks[blocks.len() - 2].0 < blocks[blocks.len() - 1].0 {
            let b = blocks.pop().unwrap();
            let a = blocks.last_mut().unwrap();
            let tot = a.1 + b.1;
            a.0 = (a.0 * a.1 + b.0 * b.1) / tot;
            a.1 = tot;
            a.2 += b.2;
        }
    }
    blocks
        .into_iter()
        .flat_map(|(val, _, n)| std::iter::repeat_n(val, n))
        .collect()
}

fn allclose(a: &[f64], b: &[f64]) -> bool {
    a.iter()
        .zip(b)
        .all(|(x, y)| (x - y).abs() <= 1e-8 + 1e-5 * y.abs())
}

/// A question asked of the graphs other than "were these taken in one go?".
#[derive(Clone, Debug)]
pub struct Question {
    pub key: &'static str,
    /// Levels that one rule is sure about, which teach the other graphs.
    pub seed_levels: Vec<(&'static str, Vec<i16>)>,
}

/// "Do these pictures show the same thing?" Shared narrow labels and copies teach the other graphs.
pub fn same_thing() -> Question {
    Question {
        key: "same-thing",
        seed_levels: vec![("labels", vec![0, 1, 2]), ("picture", vec![0])],
    }
}

impl Question {
    fn seeds_of(&self, rule: &str) -> Option<&Vec<i16>> {
        self.seed_levels
            .iter()
            .find(|(r, _)| *r == rule)
            .map(|(_, v)| v)
    }
}

/// What learning did, for the page.
pub type Trace = Vec<Value>;

/// Learn m, u and the prior for one question on this archive without anyone marking files
/// (Python: `fusion.learn`; see its docstring for why each step is there).
pub fn learn(
    facts: &[Facts],
    pairs: &[Pair],
    mut graphs: Vec<Box<dyn Graph>>,
    by_rule: &Rules,
    monotone: bool,
    question: Option<&Question>,
    trace: Option<&mut Trace>,
) -> (Model, Levels) {
    for g in &mut graphs {
        g.prepare(facts);
    }
    let nl: Vec<usize> = graphs.iter().map(|g| g.levels().len()).collect();
    let rnd_pairs = graphs::random_pairs(facts.len(), 50_000usize.min(10 * facts.len()), 1);
    let random_levels = levels(facts, &rnd_pairs, &graphs);
    let mut u: Vec<Vec<f64>> = (0..graphs.len())
        .map(|c| {
            dist_column(
                random_levels
                    .data
                    .iter()
                    .skip(c)
                    .step_by(graphs.len())
                    .map(|v| (*v, 1.0)),
                nl[c],
            )
        })
        .collect();
    let index_of = |rule: &str| graphs.iter().position(|g| g.rule() == rule);
    if let Some(q) = question {
        if let Some(visual) = index_of("look") {
            let has_examples = graphs[visual]
                .as_any()
                .downcast_ref::<graphs::Look>()
                .is_some_and(|l| !l.examples.is_empty());
            if has_examples {
                let controls: Vec<usize> = (0..random_levels.rows())
                    .filter(|r| {
                        q.seed_levels.iter().all(|(rule, lv)| match index_of(rule) {
                            Some(c) => !lv.contains(&random_levels.get(*r, c)),
                            None => true,
                        })
                    })
                    .collect();
                u[visual] = dist_column(
                    controls
                        .iter()
                        .map(|r| (random_levels.get(*r, visual), 1.0)),
                    nl[visual],
                );
            }
        }
    }
    let l_all = levels(facts, pairs, &graphs);
    let n = pairs.len();
    let default_seeds = vec![("time", vec![0i16]), ("folder", vec![0i16])];
    let seed_levels: &Vec<(&str, Vec<i16>)> = question.map_or(&default_seeds, |q| &q.seed_levels);
    let own: BTreeMap<&str, Vec<bool>> = if question.is_some() {
        by_rule
            .iter()
            .map(|(rule, sel)| (*rule, pairs.iter().map(|p| sel.contains(p)).collect()))
            .collect()
    } else {
        BTreeMap::new()
    };
    let mut seeds: Vec<(String, Vec<bool>)> = Vec::new();
    for (c, g) in graphs.iter().enumerate() {
        if let Some((_, lv)) = seed_levels.iter().find(|(r, _)| *r == g.rule()) {
            let subset = (0..n).map(|r| lv.contains(&l_all.get(r, c))).collect();
            match seeds.iter_mut().find(|(r, _)| r == g.rule()) {
                Some(slot) => slot.1 = subset,
                None => seeds.push((g.rule().to_string(), subset)),
            }
        }
    }
    let mut m: Vec<Vec<f64>> = Vec::new();
    let mut anchors: Vec<Option<(Vec<f64>, f64)>> = Vec::new();
    for (c, g) in graphs.iter().enumerate() {
        let mut teach = vec![false; n];
        for (rule, subset) in &seeds {
            if rule != g.rule() {
                for (t, s) in teach.iter_mut().zip(subset) {
                    *t |= *s;
                }
            }
        }
        if let Some(mine) = own.get(g.rule()) {
            for (t, o) in teach.iter_mut().zip(mine) {
                *t &= !*o;
            }
        }
        let count = teach.iter().filter(|t| **t).count();
        if count >= 20 || (question.is_some() && count > 0) {
            let estimate = dist_column(
                (0..n).filter(|r| teach[*r]).map(|r| (l_all.get(r, c), 1.0)),
                nl[c],
            );
            m.push(estimate.clone());
            anchors.push(Some((estimate, count as f64)));
        } else if question.is_some() {
            m.push(u[c].clone());
            anchors.push(None);
        } else {
            let p: Vec<f64> = (0..nl[c]).map(|x| 0.5f64.powi(x as i32)).collect();
            let total = pairwise_sum_f64(&p);
            m.push(p.into_iter().map(|x| x / total).collect());
            anchors.push(None);
        }
    }
    struct Session {
        rule: &'static str,
        levels: Levels,
        scored: Levels,
        eligible: Vec<Vec<bool>>,
    }
    let mut sessions: Vec<Session> = Vec::new();
    let positions: HashMap<Pair, usize> = pairs.iter().enumerate().map(|(i, p)| (*p, i)).collect();
    for (rule, prs) in by_rule {
        if prs.len() >= 50 || (question.is_some() && !prs.is_empty()) {
            let ordered: Vec<Pair> = prs.iter().copied().collect();
            if question.is_some() {
                let ix: Vec<usize> = ordered.iter().map(|p| positions[p]).collect();
                let lv = l_all.select(&ix);
                let eligible = graphs
                    .iter()
                    .map(|g| match own.get(g.rule()) {
                        Some(mine) => ix.iter().map(|i| !mine[*i]).collect(),
                        None => vec![true; ix.len()],
                    })
                    .collect();
                let mut scored = lv.clone();
                for (c, g) in graphs.iter().enumerate() {
                    if g.rule() == *rule {
                        scored.clear_column(c);
                    }
                }
                sessions.push(Session {
                    rule,
                    levels: lv,
                    scored,
                    eligible,
                });
            } else {
                let lv = levels(facts, &ordered, &graphs);
                let eligible = graphs
                    .iter()
                    .map(|g| vec![g.rule() != *rule; ordered.len()])
                    .collect();
                sessions.push(Session {
                    rule,
                    scored: lv.clone(),
                    levels: lv,
                    eligible,
                });
            }
        }
    }
    let mut seen: Vec<Vec<usize>> = nl.iter().map(|k| vec![0; *k]).collect();
    for s in &sessions {
        for (c, mask) in s.eligible.iter().enumerate() {
            for (r, ok) in mask.iter().enumerate() {
                let v = s.levels.get(r, c);
                if *ok && v >= 0 {
                    seen[c][v as usize] += 1;
                }
            }
        }
    }
    let mut rounds = 0;
    let mut training: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    for _ in 0..3 {
        let mut got: Vec<Vec<(Vec<f64>, f64)>> = anchors
            .iter()
            .map(|a| match (question, a) {
                (Some(_), Some(anchor)) => vec![anchor.clone()],
                _ => Vec::new(),
            })
            .collect();
        for s in &sessions {
            let mut mm = m.clone();
            let mut prior = 0.5;
            let mut p = Vec::new();
            for _ in 0..ROUNDS {
                rounds += 1;
                p = score_with(&weights_of(&graphs, &mm, &u), prior, &s.scored);
                if question.is_some() {
                    for (c, mask) in s.eligible.iter().enumerate() {
                        if mask.iter().any(|x| *x) {
                            mm[c] = dist_column(
                                (0..p.len())
                                    .filter(|r| mask[*r])
                                    .map(|r| (s.levels.get(r, c), p[r])),
                                nl[c],
                            );
                        }
                    }
                } else {
                    for (c, g) in graphs.iter().enumerate() {
                        if g.rule() != s.rule {
                            mm[c] = dist_column(
                                (0..p.len()).map(|r| (s.levels.get(r, c), p[r])),
                                nl[c],
                            );
                        }
                    }
                }
                let new_prior = (pairwise_sum_f64(&p) / p.len() as f64).clamp(EPS, 1.0 - EPS);
                if (new_prior - prior).abs() < TOL {
                    break;
                }
                prior = new_prior;
            }
            for (c, g) in graphs.iter().enumerate() {
                let mask = &s.eligible[c];
                if mask.iter().any(|x| *x) {
                    let weight = if question.is_some() {
                        let chosen: Vec<f64> =
                            (0..p.len()).filter(|r| mask[*r]).map(|r| p[r]).collect();
                        pairwise_sum_f64(&chosen)
                    } else {
                        s.levels.rows() as f64 * prior
                    };
                    got[c].push((mm[c].clone(), weight));
                    if question.is_some() {
                        training
                            .entry(s.rule)
                            .or_default()
                            .insert(g.name().to_string(), mask.iter().filter(|x| **x).count());
                    }
                }
            }
        }
        for c in 0..graphs.len() {
            if !got[c].is_empty() {
                let w: Vec<f64> = got[c].iter().map(|x| x.1 + 1e-9).collect();
                let mut avg = vec![0.0; nl[c]];
                for ((estimate, _), wi) in got[c].iter().zip(&w) {
                    for (a, e) in avg.iter_mut().zip(estimate) {
                        *a += e * wi;
                    }
                }
                let wsum = pairwise_sum_f64(&w);
                let avg: Vec<f64> = avg.into_iter().map(|a| a / wsum).collect();
                let total = pairwise_sum_f64(&avg);
                m[c] = avg.into_iter().map(|a| a / total).collect();
            }
        }
    }
    if monotone {
        for (c, g) in graphs.iter().enumerate() {
            let mut cnt = vec![1.0; nl[c]];
            for r in 0..n {
                let v = l_all.get(r, c);
                if v >= 0 {
                    cnt[v as usize] += 1.0;
                }
            }
            let mut v: Vec<f64> = m[c].iter().zip(&u[c]).map(|(m, u)| (m / u).ln()).collect();
            let mut changed = false;
            for run in g.monotone() {
                let idx: Vec<usize> = run.collect();
                let old: Vec<f64> = idx.iter().map(|i| v[*i]).collect();
                let weights: Vec<f64> = idx.iter().map(|i| cnt[*i]).collect();
                let new = non_increasing(&old, &weights);
                if !allclose(&new, &old) {
                    for (i, x) in idx.iter().zip(new) {
                        v[*i] = x;
                    }
                    changed = true;
                }
            }
            if changed {
                let raw: Vec<f64> = u[c].iter().zip(&v).map(|(u, v)| u * v.exp()).collect();
                let total = pairwise_sum_f64(&raw);
                let clipped: Vec<f64> = raw
                    .iter()
                    .map(|x| (x / total).clamp(EPS, 1.0 - EPS))
                    .collect();
                let total = pairwise_sum_f64(&clipped);
                m[c] = clipped.into_iter().map(|x| x / total).collect();
            }
        }
    }
    for (c, g) in graphs.iter().enumerate() {
        for (lvl, vote) in g.unseen() {
            if seen[c][lvl] < 20 {
                m[c][lvl] = 0.5f64.min(u[c][lvl] * vote.exp());
                let total = pairwise_sum_f64(&m[c]);
                m[c] = m[c].iter().map(|x| x / total).collect();
            }
        }
    }
    let n_all = ((facts.len() * facts.len().saturating_sub(1)) / 2).max(1) as f64;
    let mut lam = 0.5f64.min(pairs.len().max(1) as f64 / n_all);
    let weights = weights_of(&graphs, &m, &u);
    for _ in 0..30 {
        let p = score_with(&weights, lam, &l_all);
        let new_lam = (pairwise_sum_f64(&p) / n_all).clamp(1e-9, 0.5);
        if (new_lam - lam).abs() < 1e-9 + 1e-3 * lam {
            lam = new_lam;
            break;
        }
        lam = new_lam;
    }
    if let Some(trace) = trace {
        let mut row = json!({"step": "навчання ваг (EM)", "pairs": pairs.len(), "random": rnd_pairs.len(),
                             "rounds": rounds, "sessions": sessions.iter().map(|s| s.rule).collect::<Vec<_>>(),
                             "prior": significant(lam, 3)});
        if question.is_some() {
            row["training"] = json!(training);
        }
        trace.push(row);
    }
    let beta = vec![1.0; graphs.len()];
    let model = Model {
        graphs,
        m,
        u,
        prior: lam,
        rounds,
        pairs: pairs.len(),
        beta,
    };
    (model, l_all)
}

// ------------------------------------------------------------------ groups without chains

/// Average linkage by the nearest-neighbour chain (as scipy's `linkage(…, "average")`), then the flat
/// clusters whose members are at most `t` apart on average (`fcluster(…, t, "distance")`).
/// `distances` is the condensed matrix of `n` points. Returns a cluster number per point.
pub fn average_clusters(distances: &[f64], n: usize, t: f64) -> Vec<usize> {
    if n <= 1 {
        return vec![0; n];
    }
    let index = |i: usize, j: usize| {
        let (i, j) = if i < j { (i, j) } else { (j, i) };
        n * i - (i * (i + 1)) / 2 + (j - i - 1)
    };
    let mut d = distances.to_vec();
    let mut size = vec![1usize; n];
    let mut chain: Vec<usize> = Vec::with_capacity(n);
    let mut merges: Vec<(usize, usize, f64)> = Vec::with_capacity(n - 1);
    for _ in 0..n - 1 {
        if chain.is_empty() {
            chain.push((0..n).find(|i| size[*i] > 0).unwrap());
        }
        let (x, y, current) = loop {
            let x = *chain.last().unwrap();
            let (mut y, mut current) = if chain.len() > 1 {
                let y = chain[chain.len() - 2];
                (y, d[index(x, y)])
            } else {
                (usize::MAX, f64::INFINITY)
            };
            for i in 0..n {
                if size[i] == 0 || i == x {
                    continue;
                }
                let dist = d[index(x, i)];
                if dist < current {
                    current = dist;
                    y = i;
                }
            }
            if chain.len() > 1 && y == chain[chain.len() - 2] {
                break (x, y, current);
            }
            chain.push(y);
        };
        chain.truncate(chain.len() - 2);
        let (x, y) = if x > y { (y, x) } else { (x, y) };
        let (nx, ny) = (size[x] as f64, size[y] as f64);
        merges.push((x, y, current));
        size[y] += size[x];
        size[x] = 0;
        for i in 0..n {
            if size[i] == 0 || i == y {
                continue;
            }
            d[index(i, y)] = (nx * d[index(i, x)] + ny * d[index(i, y)]) / (nx + ny);
        }
    }
    // Points joined by merges no higher than t share a cluster (heights never decrease up the tree).
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for (x, y, h) in merges {
        if h <= t {
            let (rx, ry) = (find(&mut parent, x), find(&mut parent, y));
            parent[rx] = ry;
        }
    }
    (0..n).map(|i| find(&mut parent, i)).collect()
}

/// A way to score pairs that are not among the candidates.
pub type Scorer<'a> = &'a dyn Fn(&Levels) -> Vec<f64>;

/// Events from pair probabilities, without chains: lists of positions into `facts` (singles included).
pub fn groups(
    facts: &[Facts],
    pairs: &[Pair],
    probabilities: &[f64],
    model: &Model,
    cutoff: f64,
    max_full: usize,
) -> Vec<Vec<usize>> {
    let score = |l: &Levels| model.score(l);
    groups_with(facts, pairs, probabilities, model, cutoff, max_full, &score)
}

pub fn groups_with(
    facts: &[Facts],
    pairs: &[Pair],
    probabilities: &[f64],
    model: &Model,
    cutoff: f64,
    max_full: usize,
    score: Scorer,
) -> Vec<Vec<usize>> {
    let n = facts.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for ((i, j), p) in pairs.iter().zip(probabilities) {
        if *p >= cutoff {
            let (ri, rj) = (find(&mut parent, *i), find(&mut parent, *j));
            parent[ri] = rj;
        }
    }
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut slot: HashMap<usize, usize> = HashMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        let k = *slot.entry(root).or_insert_with(|| {
            comps.push(Vec::new());
            comps.len() - 1
        });
        comps[k].push(i);
    }
    let known: HashMap<Pair, f64> = pairs
        .iter()
        .copied()
        .zip(probabilities.iter().copied())
        .collect();
    let ctx = Divide {
        facts,
        model,
        known: &known,
        cutoff,
        max_full,
        score,
    };
    let mut out = Vec::new();
    for mem in comps {
        out.extend(ctx.divide(mem));
    }
    out
}

struct Divide<'a> {
    facts: &'a [Facts],
    model: &'a Model,
    known: &'a HashMap<Pair, f64>,
    cutoff: f64,
    max_full: usize,
    score: Scorer<'a>,
}

impl Divide<'_> {
    fn exact(&self, mem: &[usize]) -> Vec<Vec<usize>> {
        let k = mem.len();
        let mut distances = Vec::with_capacity(k * (k - 1) / 2);
        for (i, left) in mem[..k - 1].iter().enumerate() {
            let row: Vec<Pair> = mem[i + 1..]
                .iter()
                .map(|r| ((*left).min(*r), (*left).max(*r)))
                .collect();
            let pending: Vec<Pair> = row
                .iter()
                .filter(|p| !self.known.contains_key(p))
                .copied()
                .collect();
            let mut new = if pending.is_empty() {
                Vec::new()
            } else {
                (self.score)(&levels(self.facts, &pending, &self.model.graphs))
            }
            .into_iter();
            for pair in &row {
                let p = match self.known.get(pair) {
                    Some(p) => *p,
                    None => new.next().unwrap(),
                };
                distances.push(1.0 - p);
            }
        }
        let labels = average_clusters(&distances, k, 1.0 - self.cutoff);
        let mut partition: Vec<(usize, Vec<usize>)> = Vec::new();
        for (member, label) in mem.iter().zip(labels) {
            match partition.iter_mut().find(|(l, _)| *l == label) {
                Some((_, group)) => group.push(*member),
                None => partition.push((label, vec![*member])),
            }
        }
        partition.into_iter().map(|(_, g)| g).collect()
    }

    fn divide(&self, mem: Vec<usize>) -> Vec<Vec<usize>> {
        if mem.len() <= 1 {
            return vec![mem];
        }
        if mem.len() <= self.max_full {
            return self.exact(&mem);
        }
        let width = 2usize.max(mem.len().min((self.max_full as f64).sqrt() as usize));
        let anchors: Vec<usize> = (0..width).map(|i| mem[i * mem.len() / width]).collect();
        let anchor_groups = self.exact(&anchors);
        let mut buckets: Vec<Vec<usize>> = anchor_groups.clone();
        let anchor_set: BTreeSet<usize> = anchors.iter().copied().collect();
        let mut rejected = Vec::new();
        for &i in &mem {
            if anchor_set.contains(&i) {
                continue;
            }
            let prs: Vec<Pair> = anchors.iter().map(|j| (i, *j)).collect();
            let probs = (self.score)(&levels(self.facts, &prs, &self.model.graphs));
            let by_anchor: HashMap<usize, f64> = anchors.iter().copied().zip(probs).collect();
            let averages: Vec<f64> = anchor_groups
                .iter()
                .map(|g| g.iter().map(|j| by_anchor[j]).sum::<f64>() / g.len() as f64)
                .collect();
            let mut best = 0;
            for (k, a) in averages.iter().enumerate() {
                if *a > averages[best] {
                    best = k;
                }
            }
            if averages[best] >= self.cutoff {
                buckets[best].push(i);
            } else {
                rejected.push(i);
            }
        }
        let mut result = Vec::new();
        let single = buckets.len() == 1 && rejected.is_empty();
        for bucket in buckets {
            if single {
                result.push(bucket);
            } else {
                result.extend(self.divide(bucket));
            }
        }
        if !rejected.is_empty() {
            if rejected.len() > mem.len() / 2 {
                let middle = rejected.len() / 2;
                let rest = rejected.split_off(middle);
                result.extend(self.divide(rejected));
                result.extend(self.divide(rest));
            } else {
                result.extend(self.divide(rejected));
            }
        }
        result
    }
}

// ------------------------------------------------------------------ the rhythm of outings

/// numpy's `linspace(start, stop, num)`.
fn linspace(start: f64, stop: f64, num: usize) -> Vec<f64> {
    if num == 1 {
        return vec![start];
    }
    let step = (stop - start) / (num - 1) as f64;
    let mut out: Vec<f64> = (0..num).map(|i| i as f64 * step + start).collect();
    out[num - 1] = stop;
    out
}

/// 1-D Gaussian mixture by EM: (weights, means, sds, log-likelihood).
fn gmm1(x: &[f64], k: usize, rounds: usize) -> (Vec<f64>, Vec<f64>, Vec<f64>, f64) {
    let mut sorted = x.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mut mu: Vec<f64> = linspace(0.1, 0.95, k)
        .into_iter()
        .map(|q| crate::numeric::quantile_sorted(&sorted, q))
        .collect();
    let mean = pairwise_sum_f64(x) / x.len() as f64;
    let sq: Vec<f64> = x.iter().map(|v| (v - mean) * (v - mean)).collect();
    let std = (pairwise_sum_f64(&sq) / x.len() as f64).sqrt();
    let mut sd = vec![std / k as f64 + 1e-3; k];
    let mut w = vec![1.0 / k as f64; k];
    let mut ll = f64::NEG_INFINITY;
    let root = (2.0 * std::f64::consts::PI).sqrt();
    for _ in 0..rounds {
        let mut r = vec![0.0; x.len() * k];
        let mut logs = Vec::with_capacity(x.len());
        for (i, xi) in x.iter().enumerate() {
            let row = &mut r[i * k..(i + 1) * k];
            for j in 0..k {
                let z = (xi - mu[j]) / sd[j];
                row[j] = w[j] / (sd[j] * root) * (-0.5 * (z * z)).exp() + 1e-300;
            }
            let mut tot = 0.0;
            for v in row.iter() {
                tot += v;
            }
            logs.push(tot.ln());
            for v in row.iter_mut() {
                *v /= tot;
            }
        }
        let new_ll = pairwise_sum_f64(&logs);
        let mut nk = vec![0.0; k];
        let mut sx = vec![0.0; k];
        for i in 0..x.len() {
            for j in 0..k {
                nk[j] += r[i * k + j];
                sx[j] += r[i * k + j] * x[i];
            }
        }
        let nk: Vec<f64> = nk.into_iter().map(|v| v + 1e-9).collect();
        mu = sx.iter().zip(&nk).map(|(s, n)| s / n).collect();
        let mut sv = vec![0.0; k];
        for i in 0..x.len() {
            for j in 0..k {
                let dx = x[i] - mu[j];
                sv[j] += r[i * k + j] * (dx * dx);
            }
        }
        sd = sv
            .iter()
            .zip(&nk)
            .map(|(s, n)| (s / n).sqrt() + 1e-2)
            .collect();
        let total: f64 = {
            let mut t = 0.0;
            for v in &nk {
                t += v;
            }
            t
        };
        w = nk.iter().map(|v| v / total).collect();
        if new_ll - ll < 1e-6 {
            break;
        }
        ll = new_ll;
    }
    (w, mu, sd, ll)
}

/// erfc(x), accurate to about 1e-13 (series below 2.5, continued fraction above).
pub fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x < 2.5 {
        let (mut term, mut sum, mut n) = (x, x, 0.0);
        loop {
            n += 1.0;
            term *= -x * x / n;
            let add = term / (2.0 * n + 1.0);
            sum += add;
            if add.abs() <= 1e-17 * sum.abs() || n > 200.0 {
                break;
            }
        }
        return 1.0 - 2.0 / std::f64::consts::PI.sqrt() * sum;
    }
    // Lentz's continued fraction for erfc(x) = exp(-x²)/√π · 1/(x + (1/2)/(x + 1/(x + (3/2)/(x + …))))
    let tiny = 1e-300;
    let mut f = x;
    let mut c = x;
    let mut d = 0.0;
    for k in 1..500 {
        let a = k as f64 / 2.0;
        d = x + a * d;
        d = if d.abs() < tiny { tiny } else { d };
        c = x + a / c;
        c = if c.abs() < tiny { tiny } else { c };
        d = 1.0 / d;
        let delta = c * d;
        f *= delta;
        if (delta - 1.0).abs() < 1e-16 {
            break;
        }
    }
    (-x * x).exp() / std::f64::consts::PI.sqrt() / f
}

/// The pause that separates two outings, learned from this archive's own clock, and the share of
/// shorter pauses that are still longer than it (Python: `_pause_fit`).
pub fn pause_fit(times: &[f64]) -> Option<(f64, f64)> {
    let mut t: Vec<f64> = times.to_vec();
    t.sort_by(f64::total_cmp);
    t.dedup();
    if t.len() < 20 {
        return None;
    }
    let x: Vec<f64> = t.windows(2).map(|w| (w[1] - w[0]).ln_1p()).collect();
    let mut best: Option<(f64, Vec<f64>, Vec<f64>, Vec<f64>)> = None;
    for k in [2usize, 3, 4] {
        if x.len() < 10 * k {
            break;
        }
        let (w, mu, sd, ll) = gmm1(&x, k, 300);
        let bic = (3 * k - 1) as f64 * (x.len() as f64).ln() - 2.0 * ll;
        if best.as_ref().is_none_or(|b| bic < b.0) {
            best = Some((bic, w, mu, sd));
        }
    }
    let (_, w, mu, sd) = best?;
    let mut order: Vec<usize> = (0..mu.len()).collect();
    order.sort_by(|a, b| mu[*a].total_cmp(&mu[*b]));
    let (hi, lo) = (order[order.len() - 1], order[order.len() - 2]);
    let grid = linspace(mu[lo], mu[hi], 2000);
    let density = |i: usize, g: f64| w[i] / sd[i] * (-0.5 * ((g - mu[i]) / sd[i]).powi(2)).exp();
    let k = grid
        .iter()
        .position(|g| density(hi, *g) >= density(lo, *g))
        .unwrap_or(grid.len() - 1);
    let gap = grid[k].exp_m1();
    let short = &order[..order.len() - 1];
    let mut num = 0.0;
    let mut den = 0.0;
    for &i in short {
        num += w[i] * 0.5 * erfc((grid[k] - mu[i]) / (std::f64::consts::SQRT_2 * sd[i]));
        den += w[i];
    }
    Some((gap, num / den))
}

/// The pause that separates two outings (None with too few timed pictures).
pub fn rhythm(times: &[f64]) -> Option<f64> {
    pause_fit(times).map(|f| f.0)
}

/// Learn the outing question: a long pause has its own level whose m is capped by the fitted tail.
pub fn learn_outing(
    facts: &[Facts],
    pairs: &[Pair],
    by_rule: &Rules,
    trace: Option<&mut Trace>,
) -> (Model, Levels) {
    learn_outing_with(facts, pairs, event_graphs(true), by_rule, trace)
}

/// `learn_outing` with a given list of graphs (the first must be `Time`).
pub fn learn_outing_with(
    facts: &[Facts],
    pairs: &[Pair],
    graphs: Vec<Box<dyn Graph>>,
    by_rule: &Rules,
    trace: Option<&mut Trace>,
) -> (Model, Levels) {
    let (mut model, levels) = learn(facts, pairs, graphs, by_rule, true, None, trace);
    let inside = model.graphs[0]
        .as_any()
        .downcast_ref::<graphs::Time>()
        .and_then(|t| t.inside);
    if let Some(inside) = inside {
        let m = &mut model.m[0];
        let last = m.len() - 1;
        let mass = m[last].min(EPS.max(inside));
        let rest = pairwise_sum_f64(&m[..last]);
        for v in &mut m[..last] {
            *v *= (1.0 - mass) / rest;
        }
        m[last] = mass;
    }
    (model, levels)
}

/// Outings over parts: a pause longer than the learned rhythm ends an outing; a part is never split.
pub fn sessions(
    facts: &[Facts],
    parts: &[Vec<usize>],
    trace: Option<&mut Trace>,
) -> (Vec<Vec<usize>>, Option<f64>) {
    let mut timed: Vec<(f64, usize)> = Vec::new();
    for (p, part) in parts.iter().enumerate() {
        for &i in part {
            if let Some(t) = facts[i].t.filter(|_| facts[i].reliable()) {
                timed.push((t, p));
            }
        }
    }
    timed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let gap = rhythm(&timed.iter().map(|x| x.0).collect::<Vec<_>>());
    let mut votes: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    let (mut run, mut last) = (0usize, None::<f64>);
    for (t, p) in &timed {
        if let (Some(l), Some(g)) = (last, gap) {
            if t - l > g {
                run += 1;
            }
        }
        last = Some(*t);
        let v = votes.entry(*p).or_default();
        match v.iter_mut().find(|(r, _)| *r == run) {
            Some(slot) => slot.1 += 1,
            None => v.push((run, 1)),
        }
    }
    let mut by: Vec<((bool, usize), Vec<usize>)> = Vec::new();
    for p in 0..parts.len() {
        let key = match (votes.get(&p), gap) {
            (Some(v), Some(_)) => {
                let mut best = v[0];
                for x in v {
                    if x.1 > best.1 {
                        best = *x;
                    }
                }
                (true, best.0)
            }
            _ => (false, p),
        };
        match by.iter_mut().find(|(k, _)| *k == key) {
            Some((_, ps)) => ps.push(p),
            None => by.push((key, vec![p])),
        }
    }
    let size = |ps: &Vec<usize>| ps.iter().map(|p| parts[*p].len()).sum::<usize>();
    let mut out: Vec<Vec<usize>> = by.into_iter().map(|(_, ps)| ps).collect();
    out.sort_by_key(|ps| std::cmp::Reverse(size(ps)));
    if let Some(trace) = trace {
        trace.push(json!({"step": "зйомки (рівень 1)", "pause": gap.filter(|g| *g != 0.0).map(|g| g.round_ties_even() as i64),
                          "outings": out.iter().filter(|ps| size(ps) > 1).count()}));
    }
    (out, gap)
}

/// What `events` found.
pub struct Events {
    pub ids: Vec<String>,
    /// Parts (groups without chains) as file ids.
    pub groups: Vec<Vec<String>>,
    /// Outings as positions into `groups`.
    pub sessions: Vec<Vec<usize>>,
    pub pause: Option<f64>,
    pub outing: bool,
    /// Mean probability of each member among its observed neighbours in the same outing.
    pub member_support: BTreeMap<String, f64>,
    pub model: Model,
    /// Graphs that vote almost the same on almost every pair.
    pub echoes: Vec<crate::weigh::Echo>,
    /// His answers and his own labels were enough for the votes to learn from (step 4).
    pub taught: bool,
    pub trace: Trace,
}

impl Events {
    pub fn to_json(&self) -> Value {
        json!({"ids": self.ids, "groups": self.groups, "sessions": self.sessions, "pause": self.pause,
               "outing": self.outing, "member_support": self.member_support,
               "weights": self.model.table(),
               "params": self.model.graphs.iter().map(|g| (g.name().to_string(), g.params())).collect::<serde_json::Map<_, _>>(),
               "prior": self.model.prior, "trace": self.trace, "taught": self.taught,
               "echoes": self.echoes.iter().map(|e| json!({"a": e.a, "b": e.b, "correlation": e.correlation, "pairs": e.pairs})).collect::<Vec<_>>()})
    }
}

/// Outings and their parts from the fused graphs (Python: `fusion.events` without a previous result;
/// Rust always recomputes, see docs/rust-core.md).
pub fn events(facts: &[Facts], monotone: bool, outing: bool) -> Events {
    events_with(
        facts,
        monotone,
        outing,
        None,
        crate::weigh::default_combine(),
        &[],
    )
}

/// `events` with a chosen list of graphs (`None` = every field, time scale and label of his), a way of
/// combining their votes and his answers so far.
pub fn events_with(
    facts: &[Facts],
    monotone: bool,
    outing: bool,
    list: Option<Vec<Box<dyn Graph>>>,
    how: crate::weigh::Combine,
    answers: &[crate::weigh::Answer],
) -> Events {
    let mut trace: Trace = vec![json!({"step": "факти", "files": facts.len()})];
    let by_rule = graphs::candidates(facts, None);
    let pairs = graphs::union(&by_rule);
    trace.push(json!({"step": "пари-кандидати", "pairs": pairs.len()}));
    let list = list.unwrap_or_else(|| {
        let mut all = crate::weigh::base_graphs(outing);
        if !crate::weigh::reference() {
            all.extend(crate::fields::label_graphs(facts, &HashMap::new()));
        }
        all
    });
    let (mut model, mut l) = if outing {
        learn_outing_with(facts, &pairs, list, &by_rule, Some(&mut trace))
    } else {
        learn(
            facts,
            &pairs,
            list,
            &by_rule,
            monotone,
            None,
            Some(&mut trace),
        )
    };
    let echoes = crate::weigh::combine(&mut model, &mut l, facts, &pairs, how, answers);
    let p = model.score(&l);
    let gs = groups(facts, &pairs, &p, &model, 0.5, 2500);
    let largest = gs.iter().map(Vec::len).max().unwrap_or(0);
    trace.push(
        json!({"step": "групи без ланцюжків", "events": gs.iter().filter(|g| g.len() > 1).count(),
                      "largest": largest}),
    );
    let (outs, gap) = if outing {
        ((0..gs.len()).map(|i| vec![i]).collect(), None)
    } else {
        sessions(facts, &gs, Some(&mut trace))
    };
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut sess: Vec<Vec<usize>> = Vec::new();
    for ps in &outs {
        if ps.iter().map(|p| gs[*p].len()).sum::<usize>() < 2 {
            continue;
        }
        sess.push((parts.len()..parts.len() + ps.len()).collect());
        let mut chosen: Vec<&Vec<usize>> = ps.iter().map(|p| &gs[*p]).collect();
        chosen.sort_by_key(|g| std::cmp::Reverse(g.len()));
        parts.extend(chosen.into_iter().cloned());
    }
    let mut member_support = BTreeMap::new();
    if !outing {
        let mut owners: HashMap<usize, usize> = HashMap::new();
        for (no, ps) in outs.iter().enumerate() {
            for part in ps {
                for i in &gs[*part] {
                    owners.insert(*i, no);
                }
            }
        }
        let mut totals = vec![0.0; facts.len()];
        let mut counts = vec![0usize; facts.len()];
        for ((a, b), prob) in pairs.iter().zip(&p) {
            if owners.contains_key(a) && owners.get(a) == owners.get(b) {
                totals[*a] += prob;
                totals[*b] += prob;
                counts[*a] += 1;
                counts[*b] += 1;
            }
        }
        for i in owners.keys() {
            if counts[*i] > 0 {
                member_support.insert(
                    facts[*i].id.clone(),
                    round(totals[*i] / counts[*i] as f64, 5),
                );
            }
        }
    }
    Events {
        ids: facts.iter().map(|f| f.id.clone()).collect(),
        groups: parts
            .iter()
            .map(|g| g.iter().map(|i| facts[*i].id.clone()).collect())
            .collect(),
        sessions: sess,
        pause: gap,
        outing,
        member_support,
        model,
        echoes,
        taught: crate::weigh::taught_by(facts, answers),
        trace,
    }
}

// ------------------------------------------------------------------ the same-thing question

/// The graphs of a question: the event graphs with their same-thing variants, plus shared labels.
pub fn question_graphs(parents: &BTreeMap<String, Vec<String>>) -> Vec<Box<dyn Graph>> {
    question_graphs_from(event_graphs(false), parents)
}

/// The same-thing variants of a given list of event graphs, plus shared labels.
pub fn question_graphs_from(
    mut out: Vec<Box<dyn Graph>>,
    parents: &BTreeMap<String, Vec<String>>,
) -> Vec<Box<dyn Graph>> {
    for g in out.iter_mut() {
        if g.as_any().is::<graphs::Picture>() {
            *g = Box::new(graphs::Picture { thing: true });
        } else if g.as_any().is::<graphs::Look>() {
            *g = Box::new(graphs::Look::thing());
        }
    }
    out.push(Box::new(graphs::SharedLabels::new(parents.clone())));
    out
}

fn find_graph<T: 'static>(graphs: &mut [Box<dyn Graph>]) -> &mut T {
    graphs
        .iter_mut()
        .find_map(|g| g.as_any_mut().downcast_mut::<T>())
        .expect("graph present")
}

fn find_graph_ref<T: 'static>(graphs: &[Box<dyn Graph>]) -> &T {
    graphs
        .iter()
        .find_map(|g| g.as_any().downcast_ref::<T>())
        .expect("graph present")
}

/// What a question found about the pairs it looked at.
pub struct Affinities {
    pub model: Model,
    pub pairs: Vec<Pair>,
    pub scores: Vec<f64>,
    pub cutoff: f64,
    /// Whether the shared-labels graph was left out of `scores` (so a label never proves itself).
    pub omit_shared: bool,
    pub trace: Trace,
}

impl Question {
    /// Candidate pairs: inside narrow labels, the same picture, and nearest looks (in that order:
    /// look, picture, labels). Also reserves the independent examples the look levels calibrate on.
    pub fn candidates(
        &self,
        facts: &[Facts],
        graphs: &mut [Box<dyn Graph>],
        neighbours: usize,
    ) -> Rules {
        let labels = find_graph::<graphs::SharedLabels>(graphs);
        labels.prepare(facts);
        let shared = labels.candidates(facts, neighbours);
        let picture = graphs::picture_candidates(facts, None);
        let same_picture = graphs::Picture { thing: true };
        let mut examples: BTreeSet<Pair> = shared.clone();
        examples.extend(
            picture
                .iter()
                .filter(|(a, b)| same_picture.level(&facts[*a], &facts[*b]) == Some(0)),
        );
        find_graph::<graphs::Look>(graphs).examples = examples;
        let look: BTreeSet<Pair> = graphs::look_candidates(facts, neighbours, None, None)
            .into_iter()
            .filter(|p| !shared.contains(p) && !picture.contains(p))
            .collect();
        vec![("look", look), ("picture", picture), ("labels", shared)]
    }

    pub fn affinities(
        &self,
        facts: &[Facts],
        parents: &BTreeMap<String, Vec<String>>,
        omit_shared: bool,
    ) -> Affinities {
        self.affinities_with(
            facts,
            parents,
            omit_shared,
            crate::weigh::base_graphs(false),
            crate::weigh::default_combine(),
        )
    }

    /// `affinities` from a given list of event graphs, with a given way of combining their votes.
    pub fn affinities_with(
        &self,
        facts: &[Facts],
        parents: &BTreeMap<String, Vec<String>>,
        omit_shared: bool,
        base: Vec<Box<dyn Graph>>,
        how: crate::weigh::Combine,
    ) -> Affinities {
        let mut graphs = question_graphs_from(base, parents);
        let by_rule = self.candidates(facts, &mut graphs, 8);
        let pairs = graphs::union(&by_rule);
        let mut trace = Trace::new();
        let (mut model, mut levels) = learn(
            facts,
            &pairs,
            graphs,
            &by_rule,
            true,
            Some(self),
            Some(&mut trace),
        );
        crate::weigh::combine(&mut model, &mut levels, facts, &pairs, how, &[]);
        let cutoff = self.cutoff(facts, &model, graphs::rule(&by_rule, "labels"));
        if let Some(last) = trace.last_mut() {
            last["cutoff"] = json!(cutoff);
        }
        if omit_shared {
            let c = model
                .graphs
                .iter()
                .position(|g| g.rule() == "labels")
                .unwrap();
            levels.clear_column(c);
        }
        let scores = model.score(&levels);
        Affinities {
            model,
            pairs,
            scores,
            cutoff,
            omit_shared,
            trace,
        }
    }

    /// The probability above which a pair counts as the same thing: the boundary that best separates
    /// independent examples from random controls, with the seeds' own graphs left out.
    pub fn cutoff(&self, facts: &[Facts], model: &Model, marked: &BTreeSet<Pair>) -> f64 {
        let visual = find_graph_ref::<graphs::Look>(&model.graphs);
        let marks = find_graph_ref::<graphs::SharedLabels>(&model.graphs);
        let examples: &BTreeSet<Pair> = if marked.len() >= 20 {
            marked
        } else {
            &visual.examples
        };
        if examples.len() < 20 {
            return 0.5;
        }
        let label_seeds = self.seeds_of("labels").cloned().unwrap_or_default();
        let picture_seeds = self.seeds_of("picture").cloned().unwrap_or_default();
        let picture = graphs::Picture { thing: true };
        let in_seeds = |level: Option<usize>, seeds: &Vec<i16>| {
            level.is_some_and(|l| seeds.contains(&(l as i16)))
        };
        let controls: Vec<Pair> =
            graphs::random_pairs(facts.len(), 50_000usize.min(10 * facts.len()), 1)
                .into_iter()
                .filter(|(a, b)| {
                    !in_seeds(marks.level(&facts[*a], &facts[*b]), &label_seeds)
                        && !in_seeds(picture.level(&facts[*a], &facts[*b]), &picture_seeds)
                })
                .collect();
        let without_seeds = |prs: &[Pair]| {
            let mut l = levels(facts, prs, &model.graphs);
            for (c, g) in model.graphs.iter().enumerate() {
                if self.seeds_of(g.rule()).is_some() {
                    l.clear_column(c);
                }
            }
            model.score(&l)
        };
        let examples: Vec<Pair> = examples.iter().copied().collect();
        graphs::separation_cut(&without_seeds(&examples), &without_seeds(&controls)).unwrap_or(0.5)
    }

    /// Groups of pictures that show the same thing.
    pub fn analyse(
        &self,
        facts: &[Facts],
        parents: &BTreeMap<String, Vec<String>>,
    ) -> (Vec<Vec<usize>>, Affinities) {
        let a = self.affinities(facts, parents, false);
        let groups = groups(facts, &a.pairs, &a.scores, &a.model, a.cutoff, 2500);
        (groups, a)
    }
}

/// Parent labels the user confirmed (`label_links` from child to parent).
pub fn label_parents(
    con: &rusqlite::Connection,
) -> skrynia_store::Result<BTreeMap<String, Vec<String>>> {
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut st = con.prepare(
        "SELECT from_id,to_id FROM label_links WHERE direction='from_to' AND confirmed=1 AND strength>0 \
         AND source='user' ORDER BY from_id,to_id",
    )?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        parents.entry(r.get(0)?).or_default().push(r.get(1)?);
    }
    Ok(parents)
}

/// The same-thing review: groups of files that show the same thing in two shoots or more, largest
/// first, and the learned same-thing model (Python: `Question.review`).
pub fn review_same_thing(con: &rusqlite::Connection) -> skrynia_store::Result<Value> {
    let facts = crate::facts::load_with_user_labels(con, 1)?;
    let parents = label_parents(con)?;
    let q = same_thing();
    // the model is kept for the map; the groups come from whole parts of shoots compared across shoots
    // (single pictures found the same shoot again, not the same thing: notes/graphs-quality.md)
    let (_, a) = q.analyse(&facts, &parents);
    let grouped = crate::series::same_thing_parts(&facts);
    Ok(
        json!({"question": q.key, "files": facts.len(), "pairs": a.pairs.len(),
              "groups": grouped.iter().map(|g| g.iter().map(|i| facts[*i].id.clone()).collect::<Vec<_>>()).collect::<Vec<_>>(),
              "weights": a.model.table(), "prior": a.model.prior, "trace": a.trace,
              "params": a.model.graphs.iter().map(|g| (g.name().to_string(), g.params())).collect::<serde_json::Map<_, _>>()}),
    )
}

/// numpy's default quantile, re-exported for the series.
pub fn quantile_of(values: &[f64], q: f64) -> f64 {
    quantile(values, q)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_adjacent_violators_keeps_order() {
        assert_eq!(
            non_increasing(&[3.0, 1.0, 2.0], &[1.0, 1.0, 1.0]),
            vec![3.0, 1.5, 1.5]
        );
        assert_eq!(non_increasing(&[1.0, 2.0], &[3.0, 1.0]), vec![1.25, 1.25]);
    }

    #[test]
    fn average_linkage_cuts_without_chains() {
        // 0–1 close, 1–2 close, 0–2 far: average linkage keeps 2 apart at t = 0.5.
        let d = [0.1, 0.9, 0.4];
        let c = average_clusters(&d, 3, 0.5);
        assert_eq!(c[0], c[1]);
        assert_ne!(c[0], c[2]);
    }

    #[test]
    fn erfc_matches_known_values() {
        for (x, want) in [
            (0.0, 1.0),
            (0.5, 0.4795001221869535),
            (1.0, 0.15729920705028513),
            (2.4, 0.0006885138966450786),
            (3.0, 2.209049699858544e-05),
            (-1.0, 1.8427007929497148),
        ] {
            assert!(
                (erfc(x) - want).abs() <= 1e-12 * want.max(1e-300) + 1e-15,
                "{x}: {} vs {want}",
                erfc(x)
            );
        }
    }
}
