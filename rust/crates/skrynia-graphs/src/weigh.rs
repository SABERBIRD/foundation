//! How much each graph's vote counts when many graphs vote at once (the user, 2026-12-13 15:58: all
//! graphs vote; which of them repeat each other is learned, not set by rules).
//!
//! Adding every graph's vote as if each were an independent witness (Fellegi–Sunter, naive Bayes)
//! counts one cause as many times as there are graphs that see it: two photos five minutes apart are
//! "same day", "same month", "same year", "same decade" … all for one reason. The known remedy is
//! weighted naive Bayes: each graph's vote is multiplied by a share between 0 and 1, and the shares are
//! learned by the same likelihood that logistic regression maximises (Zaidi, Cerquides, Carman, Webb,
//! «Alleviating naive Bayes attribute independence assumption by attribute weighting», JMLR 2013).
//!
//! 1. Before he has answered anything, the shares come from the archive itself: inside each class
//!    (together / apart, as the graphs' own answer weighs it) a graph whose vote rises and falls with
//!    others' is not news. Its share is 1 / (1 + the sum of its positive correlations with the others),
//!    the effective number of witnesses for correlated evidence (Kish's design effect). Nothing is
//!    named: two graphs that never move together keep their whole vote.
//! 2. Each «Так» / «Ні» of his about files belonging together is a labelled pair. The shares are then
//!    fitted to his answers by logistic regression, pulled toward the shares of step 1 so that a few
//!    answers move them a little and many answers decide.
//! 3. Graphs that vote almost the same on almost every pair are reported (`echoes`): either his labels
//!    lie on the same files, or the same data is read twice.

use crate::fusion::{Levels, Model};

/// Rows used to measure how graphs move together (a sample keeps it fast on a large archive).
const SAMPLE: usize = 20_000;
/// Pairs two graphs must both know before their correlation counts.
const SEEN: f64 = 30.0;
/// Two graphs this correlated are reported as repeating each other.
const ECHO: f64 = 0.95;

/// Two graphs that vote almost the same.
#[derive(Clone, Debug, PartialEq)]
pub struct Echo {
    pub a: String,
    pub b: String,
    pub correlation: f64,
    pub pairs: usize,
}

/// Every graph's vote on every row; `NaN` where it does not know.
fn votes(model: &Model, levels: &Levels, rows: &[usize]) -> Vec<Vec<f64>> {
    let w = model.raw_weights();
    rows.iter()
        .map(|&r| {
            (0..levels.cols)
                .map(|c| {
                    let v = levels.get(r, c);
                    if v >= 0 {
                        w[c][v as usize]
                    } else {
                        f64::NAN
                    }
                })
                .collect()
        })
        .collect()
}

fn sample(n: usize) -> Vec<usize> {
    let step = n.div_ceil(SAMPLE).max(1);
    (0..n).step_by(step).collect()
}

/// Correlation of every two graphs' votes inside the classes, over the rows both know.
fn within_class(model: &Model, levels: &Levels) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let g = levels.cols;
    let rows = sample(levels.rows());
    let x = votes(model, levels, &rows);
    let p = model.score(&levels.select(&rows));
    // each graph's mean vote among "together" and among "apart"
    let (mut s1, mut n1, mut s0, mut n0) = (vec![0.0; g], vec![0.0; g], vec![0.0; g], vec![0.0; g]);
    for (r, row) in x.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            if v.is_finite() {
                s1[c] += p[r] * v;
                n1[c] += p[r];
                s0[c] += (1.0 - p[r]) * v;
                n0[c] += 1.0 - p[r];
            }
        }
    }
    let mu1: Vec<f64> = s1.iter().zip(&n1).map(|(s, n)| s / n.max(1e-9)).collect();
    let mu0: Vec<f64> = s0.iter().zip(&n0).map(|(s, n)| s / n.max(1e-9)).collect();
    let (mut sxy, mut sxx, mut syy, mut n) = (
        vec![vec![0.0; g]; g],
        vec![vec![0.0; g]; g],
        vec![vec![0.0; g]; g],
        vec![vec![0.0; g]; g],
    );
    for (r, row) in x.iter().enumerate() {
        let known: Vec<(usize, f64)> = row
            .iter()
            .enumerate()
            .filter(|(_, v)| v.is_finite())
            .map(|(c, v)| (c, v - (p[r] * mu1[c] + (1.0 - p[r]) * mu0[c])))
            .collect();
        for (i, &(a, ea)) in known.iter().enumerate() {
            for &(b, eb) in &known[i + 1..] {
                sxy[a][b] += ea * eb;
                sxx[a][b] += ea * ea;
                syy[a][b] += eb * eb;
                n[a][b] += 1.0;
            }
        }
    }
    let mut r = vec![vec![0.0; g]; g];
    for a in 0..g {
        for b in a + 1..g {
            if n[a][b] >= SEEN && sxx[a][b] > 1e-12 && syy[a][b] > 1e-12 {
                let v = sxy[a][b] / (sxx[a][b] * syy[a][b]).sqrt();
                r[a][b] = v;
                r[b][a] = v;
            }
            n[b][a] = n[a][b];
        }
    }
    (r, n)
}

/// The prior for random pairs, as `learn` finds it, with the shares in place.
fn refit_prior(model: &mut Model, levels: &Levels, files: usize) {
    let n_all = ((files * files.saturating_sub(1)) / 2).max(1) as f64;
    let mut lam = model.prior;
    for _ in 0..30 {
        model.prior = lam;
        let p = model.score(levels);
        let new_lam = (p.iter().sum::<f64>() / n_all).clamp(1e-9, 0.5);
        if (new_lam - lam).abs() < 1e-9 + 1e-3 * lam {
            lam = new_lam;
            break;
        }
        lam = new_lam;
    }
    model.prior = lam;
}

/// Step 1: shares from the archive itself. Returns the graphs that repeat each other.
pub fn decorrelate(model: &mut Model, levels: &Levels, files: usize) -> Vec<Echo> {
    let g = levels.cols;
    if g == 0 || levels.rows() == 0 {
        return Vec::new();
    }
    let mut last = (Vec::new(), Vec::new());
    for _ in 0..2 {
        let (r, n) = within_class(model, levels);
        model.beta = (0..g)
            .map(|a| {
                1.0 / (1.0
                    + (0..g)
                        .filter(|b| *b != a)
                        .map(|b| r[a][b].max(0.0))
                        .sum::<f64>())
            })
            .collect();
        refit_prior(model, levels, files);
        last = (r, n);
    }
    let (r, n) = last;
    let mut out = Vec::new();
    for a in 0..g {
        for b in a + 1..g {
            if r[a][b] >= ECHO {
                out.push(Echo {
                    a: model.graphs[a].name().to_string(),
                    b: model.graphs[b].name().to_string(),
                    correlation: (r[a][b] * 1000.0).round() / 1000.0,
                    pairs: n[a][b] as usize,
                });
            }
        }
    }
    out.sort_by(|x, y| y.correlation.total_cmp(&x.correlation));
    out
}

/// Step 2: fit the shares to his answers (`yes[i]` for row `i` of `answered`), pulled toward the
/// shares the model has now. `pull` is how many answers it takes to move a share as much as the pull
/// holds it.
pub fn teach(model: &mut Model, answered: &Levels, yes: &[bool], pull: f64) {
    let g = answered.cols;
    if answered.rows() == 0 || g == 0 {
        return;
    }
    let rows: Vec<usize> = (0..answered.rows()).collect();
    let x = votes(model, answered, &rows);
    let prior = model.beta.clone();
    let mut beta = prior.clone();
    let mut a = (model.prior / (1.0 - model.prior)).ln();
    let n = rows.len() as f64;
    let mut step = 0.5;
    let loss = |beta: &[f64], a: f64| -> f64 {
        let mut l = 0.0;
        for (row, y) in x.iter().zip(yes) {
            let s: f64 = a + row
                .iter()
                .zip(beta)
                .filter(|(v, _)| v.is_finite())
                .map(|(v, b)| v * b)
                .sum::<f64>();
            l += if *y { softplus(-s) } else { softplus(s) };
        }
        l / n
            + beta
                .iter()
                .zip(&prior)
                .map(|(b, p)| (b - p).powi(2))
                .sum::<f64>()
                * pull
                / n
    };
    let mut current = loss(&beta, a);
    for _ in 0..300 {
        let (mut gb, mut ga) = (vec![0.0; g], 0.0);
        for (row, y) in x.iter().zip(yes) {
            let s: f64 = a + row
                .iter()
                .zip(&beta)
                .filter(|(v, _)| v.is_finite())
                .map(|(v, b)| v * b)
                .sum::<f64>();
            let e = 1.0 / (1.0 + (-s).exp()) - if *y { 1.0 } else { 0.0 };
            ga += e / n;
            for (c, v) in row.iter().enumerate() {
                if v.is_finite() {
                    gb[c] += e * v / n;
                }
            }
        }
        for c in 0..g {
            gb[c] += 2.0 * (beta[c] - prior[c]) * pull / n;
        }
        // a step that lowers the loss, halved until it does
        loop {
            let cand: Vec<f64> = beta
                .iter()
                .zip(&gb)
                .map(|(b, d)| (b - step * d).clamp(0.0, 1.0))
                .collect();
            let ca = a - step * ga;
            let l = loss(&cand, ca);
            if l <= current {
                beta = cand;
                a = ca;
                current = l;
                step *= 1.2;
                break;
            }
            step *= 0.5;
            if step < 1e-8 {
                break;
            }
        }
        if step < 1e-8 {
            break;
        }
    }
    model.beta = beta;
}

thread_local! {
    static REFERENCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The old way, kept for the check against the Python program: its eight graphs, votes added whole.
/// Applies to the current thread only.
pub fn use_reference(on: bool) {
    REFERENCE.with(|r| r.set(on));
}

pub fn reference() -> bool {
    REFERENCE.with(|r| r.get())
}

/// The graphs events and the same-thing question start from.
pub fn base_graphs(outing: bool) -> Vec<Box<dyn crate::graphs::Graph>> {
    if reference() {
        crate::graphs::python_event_graphs(outing)
    } else {
        crate::graphs::event_graphs(outing)
    }
}

/// How votes are put together by default.
pub fn default_combine() -> Combine {
    if reference() {
        Combine::SUM
    } else {
        Combine::ALL
    }
}

/// Answers that start to move the shares (fewer are kept and wait for more).
pub const MIN_ANSWERS: usize = 10;
/// Whether his answers alone are enough to learn from: enough pairs, with a «так» and a «ні». The archive
/// asks `taught_by`, which counts his own labels too.
pub fn taught(answers: &[Answer]) -> bool {
    enough(&answers.iter().map(|a| a.yes).collect::<Vec<_>>())
}
/// How sure the fused graphs must be that a group's files belong together before it is proposed: the
/// mean of every member's probability among the other files of the group.
pub const SURE: f64 = 0.9;
/// How strongly the shares hold to their start against his answers (in answers).
pub const PULL: f64 = 5.0;
/// Neighbours kept per file for the neighbour step.
const NEIGHBOURS: usize = 10;

/// Step 3 (Similarity Network Fusion, Wang et al. 2014; its one-step form Affinity Network Fusion, Ma &
/// Zhang 2017): two files are more likely together when the files close to one are also close to the
/// other. Each file keeps its closest neighbours by the fused answer, weighted so they sum to one; a
/// pair's support is the chance that a two-step walk from one reaches the other. That support becomes one
/// more graph («спільні сусіди») whose vote and share are learned like every other's (collective entity
/// resolution, Bhattacharya & Getoor 2007, adds neighbourhood similarity to attribute similarity the same
/// way).
#[derive(Clone)]
pub struct Neighbours {
    pub level_of: std::sync::Arc<std::collections::HashMap<(String, String), usize>>,
}

impl crate::graphs::Graph for Neighbours {
    fn name(&self) -> &str {
        "спільні сусіди"
    }
    fn family(&self) -> &str {
        "neighbours"
    }
    fn levels(&self) -> Vec<String> {
        [
            "багато спільних",
            "кілька спільних",
            "мало спільних",
            "жодного спільного",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }
    fn level(&self, a: &crate::facts::Facts, b: &crate::facts::Facts) -> Option<usize> {
        let key = if a.id <= b.id {
            (a.id.clone(), b.id.clone())
        } else {
            (b.id.clone(), a.id.clone())
        };
        self.level_of.get(&key).copied()
    }
    fn boxed(&self) -> Box<dyn crate::graphs::Graph> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// The two-step support of every candidate pair, as levels (`None` where a file has no neighbours).
pub fn neighbour_levels(n: usize, pairs: &[crate::graphs::Pair], p: &[f64]) -> Vec<Option<usize>> {
    use std::collections::HashMap;
    let mut near: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for ((a, b), w) in pairs.iter().zip(p) {
        near[*a].push((*b, *w));
        near[*b].push((*a, *w));
    }
    let rows: Vec<HashMap<usize, f64>> = near
        .into_iter()
        .map(|mut v| {
            v.sort_by(|x, y| y.1.total_cmp(&x.1));
            v.truncate(NEIGHBOURS);
            let total: f64 = v.iter().map(|x| x.1).sum();
            if total <= 1e-12 {
                return HashMap::new();
            }
            v.into_iter().map(|(c, w)| (c, w / total)).collect()
        })
        .collect();
    let walk = |a: usize, b: usize| -> f64 {
        rows[a]
            .iter()
            .filter(|(c, _)| **c != b)
            .map(|(c, w)| w * rows[*c].get(&b).copied().unwrap_or(0.0))
            .sum()
    };
    let q: Vec<Option<f64>> = pairs
        .iter()
        .map(|(a, b)| {
            if rows[*a].is_empty() || rows[*b].is_empty() {
                None
            } else {
                Some(0.5 * (walk(*a, *b) + walk(*b, *a)))
            }
        })
        .collect();
    let mut positive: Vec<f64> = q.iter().flatten().copied().filter(|x| *x > 0.0).collect();
    positive.sort_by(f64::total_cmp);
    let at = |f: f64| {
        positive
            .get(((positive.len() as f64 - 1.0) * f).round().max(0.0) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    let (hi, mid) = (at(2.0 / 3.0), at(1.0 / 3.0));
    q.into_iter()
        .map(|x| {
            x.map(|v| {
                if v <= 0.0 {
                    3
                } else if v >= hi {
                    0
                } else if v >= mid {
                    1
                } else {
                    2
                }
            })
        })
        .collect()
}

/// Adds the neighbour graph to a learned model: its vote is learned from the pairs as the other graphs
/// now weigh them (how often each level falls on pairs that are together, against pairs that are not).
pub fn add_neighbours(
    model: &mut Model,
    levels: &mut Levels,
    facts: &[crate::facts::Facts],
    pairs: &[crate::graphs::Pair],
) {
    let p = model.score(levels);
    let lv = neighbour_levels(facts.len(), pairs, &p);
    let mut level_of = std::collections::HashMap::new();
    let (mut m, mut u) = (vec![0.5; 4], vec![0.5; 4]);
    for (((a, b), l), w) in pairs.iter().zip(&lv).zip(&p) {
        if let Some(l) = l {
            let (x, y) = (&facts[*a].id, &facts[*b].id);
            let key = if x <= y {
                (x.clone(), y.clone())
            } else {
                (y.clone(), x.clone())
            };
            level_of.insert(key, *l);
            m[*l] += w;
            u[*l] += 1.0 - w;
        }
    }
    let (sm, su): (f64, f64) = (m.iter().sum(), u.iter().sum());
    m.iter_mut().for_each(|x| *x /= sm);
    u.iter_mut().for_each(|x| *x /= su);
    let cols = levels.cols + 1;
    let mut data = Vec::with_capacity(levels.rows() * cols);
    for (r, l) in lv.iter().enumerate() {
        data.extend_from_slice(levels.row(r));
        data.push(l.map_or(-1, |v| v as i16));
    }
    *levels = Levels { cols, data };
    model.graphs.push(Box::new(Neighbours {
        level_of: std::sync::Arc::new(level_of),
    }));
    model.m.push(m);
    model.u.push(u);
    model.beta.push(1.0);
}

/// How the graphs' votes are put together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Combine {
    /// Shares from the archive itself (step 1); off = every vote counts whole.
    pub shares: bool,
    /// The neighbour step (step 3).
    pub neighbours: bool,
}

impl Combine {
    pub const ALL: Combine = Combine {
        shares: true,
        neighbours: true,
    };
    pub const SUM: Combine = Combine {
        shares: false,
        neighbours: false,
    };
}

/// His answer about two files: belong together or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub a: String,
    pub b: String,
    pub yes: bool,
}

/// All steps on a learned model: shares, neighbours, then his answers. Returns the repeating graphs.
pub fn combine(
    model: &mut Model,
    levels: &mut Levels,
    facts: &[crate::facts::Facts],
    pairs: &[crate::graphs::Pair],
    how: Combine,
    answers: &[Answer],
) -> Vec<Echo> {
    let mut echoes = Vec::new();
    if how.shares {
        echoes = decorrelate(model, levels, facts.len());
    }
    if how.neighbours {
        add_neighbours(model, levels, facts, pairs);
        if how.shares {
            echoes = decorrelate(model, levels, facts.len());
        } else {
            refit_prior(model, levels, facts.len());
        }
    }
    let (asked, yes, from_labels) = examples(facts, answers);
    if enough(&yes) {
        let mut answered = crate::fusion::levels(facts, &asked, &model.graphs);
        // a pair taken from his labels says nothing about the label graphs themselves: they would only
        // repeat the answer, so they are left out of those rows and the other graphs learn from them
        let label_cols: Vec<usize> = (0..model.graphs.len())
            .filter(|c| model.graphs[*c].family() == "label")
            .collect();
        for row in asked.len() - from_labels..asked.len() {
            for c in &label_cols {
                answered.set(row, *c, -1);
            }
        }
        teach(model, &answered, &yes, PULL);
        refit_prior(model, levels, facts.len());
    }
    echoes
}

/// Pairs of files his own labels already answer, at most this many of each kind.
const FROM_LABELS: usize = 300;
/// Pairs inside one label at most (so one big label does not speak for all).
const PER_LABEL: usize = 40;

/// What his labels already say about pairs of files, with no button pressed (the user, 2026-12-14: the
/// archive learns from the labels he sets himself). Two files that carry one label of his: «так». Two
/// labelled files that share no label of his: «ні». A bounded, even sample, always the same for the same
/// labels.
pub fn label_examples(facts: &[crate::facts::Facts]) -> Vec<(usize, usize, bool)> {
    let mut by_label: std::collections::BTreeMap<&str, Vec<usize>> = Default::default();
    for (i, f) in facts.iter().enumerate() {
        for l in &f.user_labels {
            by_label.entry(l.as_str()).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // «так»: inside each label, files a step apart (neighbours and far ones alike)
    for files in by_label.values().filter(|f| f.len() >= 2) {
        let n = files.len();
        let want = PER_LABEL.min(n * (n - 1) / 2);
        let mut got = 0;
        'label: for gap in 1..n {
            let stride = (n / want.max(1)).max(1);
            let mut i = 0;
            while i + gap < n {
                let (a, b) = (files[i].min(files[i + gap]), files[i].max(files[i + gap]));
                if seen.insert((a, b)) {
                    out.push((a, b, true));
                    got += 1;
                    if got >= want || out.len() >= FROM_LABELS {
                        break 'label;
                    }
                }
                i += stride;
            }
        }
        if out.len() >= FROM_LABELS {
            break;
        }
    }
    let yes = out.len();
    // «ні»: labelled files with no label in common, as many as the «так» (at least a few)
    let labelled: Vec<usize> = (0..facts.len())
        .filter(|i| !facts[*i].user_labels.is_empty())
        .collect();
    let n = labelled.len();
    let want = yes.max(MIN_ANSWERS).min(FROM_LABELS);
    let mut got = 0;
    'no: for gap in 1..n {
        let stride = (n / want.max(1)).max(1);
        let mut i = 0;
        while i + gap < n {
            let (a, b) = (labelled[i], labelled[i + gap]);
            if facts[a].user_labels.is_disjoint(&facts[b].user_labels) && seen.insert((a.min(b), a.max(b))) {
                out.push((a.min(b), a.max(b), false));
                got += 1;
                if got >= want {
                    break 'no;
                }
            }
            i += stride;
        }
    }
    out
}

/// His answers and what his labels say, as rows to learn from: (pairs, «так»/«ні», how many of the last
/// rows come from his labels). An answer he gave wins over his labels for the same two files.
fn examples(facts: &[crate::facts::Facts], answers: &[Answer]) -> (Vec<(usize, usize)>, Vec<bool>, usize) {
    let index: std::collections::HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let mut asked = Vec::new();
    let mut yes = Vec::new();
    for x in answers {
        if let (Some(a), Some(b)) = (index.get(x.a.as_str()), index.get(x.b.as_str())) {
            if a != b {
                asked.push(((*a).min(*b), (*a).max(*b)));
                yes.push(x.yes);
            }
        }
    }
    let given: std::collections::HashSet<(usize, usize)> = asked.iter().copied().collect();
    let mut from_labels = 0;
    // the check against the Python program learns from answers only, as it did
    let labels = if reference() { Vec::new() } else { label_examples(facts) };
    for (a, b, y) in labels {
        if !given.contains(&(a, b)) {
            asked.push((a, b));
            yes.push(y);
            from_labels += 1;
        }
    }
    (asked, yes, from_labels)
}

fn enough(yes: &[bool]) -> bool {
    yes.len() >= MIN_ANSWERS && yes.iter().any(|y| *y) && yes.iter().any(|y| !*y)
}

/// Whether his answers and his own labels together are enough for the votes to learn from (step 4).
/// Until then the archive proposes no group of files at all (the user, 2026-12-14).
pub fn taught_by(facts: &[crate::facts::Facts], answers: &[Answer]) -> bool {
    enough(&examples(facts, answers).1)
}

/// Answers kept (the newest win).
const KEEP: usize = 5000;

/// His answers so far about files belonging together (kept in the archive's meta table).
pub fn answers(con: &rusqlite::Connection) -> Vec<Answer> {
    let raw: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key='pair_answers'", [], |r| {
            r.get(0)
        })
        .ok();
    let Some(raw) = raw else { return Vec::new() };
    let Ok(rows) = serde_json::from_str::<Vec<(String, String, bool)>>(&raw) else {
        return Vec::new();
    };
    rows.into_iter()
        .map(|(a, b, yes)| Answer { a, b, yes })
        .collect()
}

/// Keeps new answers (a newer answer about the same two files replaces the older one).
pub fn remember(con: &rusqlite::Connection, new: &[Answer]) -> rusqlite::Result<()> {
    if new.is_empty() {
        return Ok(());
    }
    let key = |x: &Answer| {
        if x.a <= x.b {
            (x.a.clone(), x.b.clone())
        } else {
            (x.b.clone(), x.a.clone())
        }
    };
    let fresh: std::collections::HashSet<(String, String)> = new.iter().map(key).collect();
    let mut all: Vec<Answer> = answers(con)
        .into_iter()
        .filter(|x| !fresh.contains(&key(x)))
        .collect();
    all.extend(new.iter().filter(|x| x.a != x.b).cloned());
    if all.len() > KEEP {
        all.drain(..all.len() - KEEP);
    }
    let rows: Vec<(String, String, bool)> = all.into_iter().map(|x| (x.a, x.b, x.yes)).collect();
    con.execute(
        "INSERT OR REPLACE INTO meta VALUES('pair_answers', ?)",
        [serde_json::to_string(&rows).unwrap_or_else(|_| "[]".into())],
    )?;
    Ok(())
}

/// Answers from one decision of his: each of `files` against each of `others` (a few of each).
pub fn answers_between(files: &[String], others: &[String], yes: bool) -> Vec<Answer> {
    let mut out = Vec::new();
    for a in files.iter().take(30) {
        for b in others.iter().filter(|b| !files.contains(b)).take(5) {
            out.push(Answer {
                a: a.clone(),
                b: b.clone(),
                yes,
            });
        }
    }
    out
}

/// Answers from a group he called one set: pairs inside it (a bounded number).
pub fn answers_within(files: &[String], yes: bool) -> Vec<Answer> {
    let mut out = Vec::new();
    for (i, a) in files.iter().enumerate().take(30) {
        for b in files.iter().skip(i + 1).take(5) {
            out.push(Answer {
                a: a.clone(),
                b: b.clone(),
                yes,
            });
        }
    }
    out
}

fn softplus(x: f64) -> f64 {
    if x > 30.0 {
        x
    } else {
        x.exp().ln_1p()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::Facts;
    use crate::graphs::Graph;

    /// A graph that reads one number of the file's size, to build exact copies of a witness.
    #[derive(Clone)]
    struct Bit(u32, String);
    impl Graph for Bit {
        fn name(&self) -> &str {
            &self.1
        }
        fn family(&self) -> &str {
            "test"
        }
        fn levels(&self) -> Vec<String> {
            vec!["так".into(), "ні".into()]
        }
        fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
            let bit = |f: &Facts| f.size.unwrap_or(0) >> self.0 & 1;
            Some(if bit(a) == bit(b) { 0 } else { 1 })
        }
        fn boxed(&self) -> Box<dyn Graph> {
            Box::new(self.clone())
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    #[test]
    fn his_own_labels_teach_with_no_button_pressed() {
        // nine files: four with «Море», four with «Гори», one with none
        let mut facts: Vec<Facts> = (0..9)
            .map(|i| Facts {
                id: format!("f{i}"),
                ..Default::default()
            })
            .collect();
        for (i, f) in facts.iter_mut().enumerate().take(8) {
            f.user_labels.insert(if i < 4 { "sea" } else { "hills" }.to_string());
        }
        let got = label_examples(&facts);
        assert!(got.iter().any(|x| x.2) && got.iter().any(|x| !x.2));
        for (a, b, yes) in &got {
            let shared = !facts[*a].user_labels.is_disjoint(&facts[*b].user_labels);
            assert_eq!(*yes, shared, "{a}-{b}");
            assert!(*a != 8 && *b != 8, "a file with no label says nothing");
        }
        assert!(taught_by(&facts, &[]), "labels alone are enough to start learning");
        // no labels and no answers: nothing to learn from, nothing proposed
        let bare: Vec<Facts> = facts
            .iter()
            .map(|f| Facts {
                user_labels: Default::default(),
                ..f.clone()
            })
            .collect();
        assert!(!taught_by(&bare, &[]));
        // the same labels always give the same pairs
        assert_eq!(label_examples(&facts), got);
    }

    fn model(graphs: Vec<Box<dyn Graph>>) -> Model {
        let k = graphs.len();
        Model {
            graphs,
            m: vec![vec![0.8, 0.2]; k],
            u: vec![vec![0.3, 0.7]; k],
            prior: 0.3,
            rounds: 0,
            pairs: 0,
            beta: vec![1.0; k],
        }
    }

    #[test]
    fn copies_of_one_witness_share_one_vote() {
        // three graphs read the same bit (one cause), one reads another bit (its own cause)
        let graphs: Vec<Box<dyn Graph>> = vec![
            Box::new(Bit(0, "a".into())),
            Box::new(Bit(0, "a2".into())),
            Box::new(Bit(0, "a3".into())),
            Box::new(Bit(1, "b".into())),
        ];
        let facts: Vec<Facts> = (0..40)
            .map(|i| Facts {
                size: Some(i * 7 % 13),
                ..Facts::default()
            })
            .collect();
        let pairs: Vec<(usize, usize)> = (0..40)
            .flat_map(|i| (i + 1..40).map(move |j| (i, j)))
            .collect();
        let mut m = model(graphs);
        let levels = crate::fusion::levels(&facts, &pairs, &m.graphs);
        let echoes = decorrelate(&mut m, &levels, facts.len());
        assert!((m.beta[0] - 1.0 / 3.0).abs() < 0.05, "{:?}", m.beta);
        assert!(m.beta[3] > 0.8, "{:?}", m.beta);
        assert_eq!(echoes.len(), 3, "{echoes:?}");
    }

    #[test]
    fn answers_move_the_shares() {
        let graphs: Vec<Box<dyn Graph>> =
            vec![Box::new(Bit(0, "a".into())), Box::new(Bit(1, "b".into()))];
        let mut m = model(graphs);
        m.beta = vec![1.0, 1.0];
        // his answers follow bit 0 and ignore bit 1
        let facts: Vec<Facts> = (0..4)
            .map(|i| Facts {
                size: Some(i),
                ..Facts::default()
            })
            .collect();
        let mut pairs = Vec::new();
        let mut yes = Vec::new();
        for _ in 0..50 {
            for i in 0..4usize {
                for j in i + 1..4 {
                    pairs.push((i, j));
                    yes.push(i % 2 == j % 2);
                }
            }
        }
        let answered = crate::fusion::levels(&facts, &pairs, &m.graphs);
        teach(&mut m, &answered, &yes, 5.0);
        assert!(m.beta[0] > 0.9 && m.beta[1] < 0.3, "{:?}", m.beta);
    }
}
