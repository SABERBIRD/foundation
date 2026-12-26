//! Recurring subjects across separate outings (Python: `skrynia/series.py`).
//!
//! Each outing becomes a visit (its mean look, its place, the labels most of its pictures carry, its
//! calendar). Two visits are a candidate only when their content is comparable (look, place or a rare label);
//! the calendar alone never makes a series. A series is a clique: every two visits in it are linked.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Datelike, Local, TimeZone, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::facts::{Facts, LoadOptions};
use crate::graphs::{self, Pair};
use crate::numeric::median;

/// One outing, summarised.
#[derive(Clone, Debug)]
pub struct Visit {
    pub files: Vec<String>,
    pub look: Option<Vec<f32>>,
    pub gps: Option<(f64, f64)>,
    pub labels: BTreeSet<String>,
    /// weekday, day, month, season, year, anniversary (month·100+day), hour; in that order.
    pub calendar: IndexMap<&'static str, i64>,
}

fn statistics_median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

fn local(t: f64) -> chrono::DateTime<Local> {
    let secs = t.floor();
    let nanos = ((t - secs) * 1e9).round() as u32;
    Local
        .timestamp_opt(secs as i64, nanos.min(999_999_999))
        .earliest()
        .expect("a time in range")
}

pub fn summarise(frames: &[&Facts]) -> Visit {
    let looks: Vec<&Vec<f32>> = frames.iter().filter_map(|f| f.look.as_ref()).collect();
    let look = if looks.is_empty() {
        None
    } else {
        let mut sum = vec![0f32; looks[0].len()];
        for l in &looks {
            for (s, x) in sum.iter_mut().zip(l.iter()) {
                *s += x;
            }
        }
        let mean: Vec<f32> = sum.iter().map(|s| s / looks.len() as f32).collect();
        let length = crate::numeric::dot_f32(&mean, &mean).sqrt();
        (length != 0.0).then(|| mean.iter().map(|x| x / length).collect())
    };
    let positions: Vec<(f64, f64)> = frames.iter().filter_map(|f| f.gps).collect();
    let gps = (!positions.is_empty()).then(|| {
        (
            median(&positions.iter().map(|p| p.0).collect::<Vec<_>>()),
            median(&positions.iter().map(|p| p.1).collect::<Vec<_>>()),
        )
    });
    let mut counts: BTreeMap<&String, usize> = BTreeMap::new();
    for f in frames {
        for l in &f.user_labels {
            *counts.entry(l).or_default() += 1;
        }
    }
    let labels = counts
        .into_iter()
        .filter(|(_, c)| 2 * c >= frames.len())
        .map(|(l, _)| l.clone())
        .collect();
    let mut calendar = IndexMap::new();
    let mut times: Vec<f64> = frames.iter().filter_map(|f| f.t).collect();
    if !times.is_empty() {
        let date = local(statistics_median(&mut times));
        calendar.insert("weekday", date.weekday().num_days_from_monday() as i64);
        calendar.insert("day", date.day() as i64);
        calendar.insert("month", date.month() as i64);
        calendar.insert("season", (date.month() as i64 % 12) / 3);
        calendar.insert("year", date.year() as i64);
        calendar.insert("anniversary", date.month() as i64 * 100 + date.day() as i64);
    }
    let mut clocks: Vec<f64> = frames
        .iter()
        .filter(|f| f.reliable())
        .filter_map(|f| f.t)
        .collect();
    if !clocks.is_empty() {
        calendar.insert("hour", local(statistics_median(&mut clocks)).hour() as i64);
    }
    let mut files: Vec<String> = frames.iter().map(|f| f.id.clone()).collect();
    files.sort();
    Visit {
        files,
        look,
        gps,
        labels,
        calendar,
    }
}

/// Pairs of visits whose points are at most `radius` apart (as a k-d tree's `query_pairs`).
fn close_pairs(points: &[(usize, Vec<f64>)], radius: f64) -> Vec<Pair> {
    let mut out = Vec::new();
    for (a, (i, p)) in points.iter().enumerate() {
        for (j, q) in &points[a + 1..] {
            let d2: f64 = p.iter().zip(q).map(|(x, y)| (x - y) * (x - y)).sum();
            if d2.sqrt() <= radius {
                out.push((*i, *j));
            }
        }
    }
    out
}

pub fn look_neighbours(visits: &[Visit], radius: f64) -> Vec<Pair> {
    let points: Vec<(usize, Vec<f64>)> = visits
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            v.look
                .as_ref()
                .map(|l| (i, l.iter().map(|x| *x as f64).collect()))
        })
        .collect();
    close_pairs(&points, radius)
}

pub fn place_neighbours(visits: &[Visit], radius: f64) -> Vec<Pair> {
    let points: Vec<(usize, Vec<f64>)> = visits
        .iter()
        .enumerate()
        .filter_map(|(i, v)| {
            v.gps.map(|(lat, lon)| {
                let (lat, lon) = (lat.to_radians(), lon.to_radians());
                (
                    i,
                    vec![lat.cos() * lon.cos(), lat.cos() * lon.sin(), lat.sin()],
                )
            })
        })
        .collect();
    close_pairs(&points, 2.0 * (radius / 2.0).sin())
}

/// (key, whether the two visits match on it) for every calendar key both have.
pub fn calendar_levels(
    a: &IndexMap<&'static str, i64>,
    b: &IndexMap<&'static str, i64>,
) -> Vec<(&'static str, bool)> {
    let mut out = Vec::new();
    for (key, x) in a {
        let Some(y) = b.get(key) else { continue };
        if *key == "anniversary" && a.get("year") == b.get("year") {
            continue;
        }
        let matched = if *key == "hour" {
            [0, 1, 23].contains(&(x - y).rem_euclid(24))
        } else {
            x == y
        };
        out.push((*key, matched));
    }
    out
}

/// Separate smoothed likelihood ratios from content anchors against background pairs.
pub fn calendar_weights(
    visits: &[Visit],
    examples: &[Pair],
    controls: &[Pair],
) -> HashMap<(&'static str, bool), f64> {
    let frequencies = |pairs: &[Pair]| {
        let mut counts: IndexMap<(&'static str, bool), f64> = IndexMap::new();
        for (a, b) in pairs {
            for level in calendar_levels(&visits[*a].calendar, &visits[*b].calendar) {
                *counts.entry(level).or_default() += 1.0;
            }
        }
        counts
    };
    let (positive, background) = (frequencies(examples), frequencies(controls));
    let get = |c: &IndexMap<(&'static str, bool), f64>, k: &'static str, m: bool| {
        c.get(&(k, m)).copied().unwrap_or(0.0)
    };
    let mut weights = HashMap::new();
    for (key, matched) in positive.keys() {
        let n = get(&positive, key, true) + get(&positive, key, false);
        let m = get(&background, key, true) + get(&background, key, false);
        if m != 0.0 {
            let base = (get(&background, key, *matched) + 1.0) / (m + 2.0);
            let observed = (get(&positive, key, *matched) + 4.0 * base) / (n + 4.0);
            weights.insert((*key, *matched), (observed / base).ln().tanh());
        }
    }
    weights
}

/// Why two visits were linked.
#[derive(Clone, Debug)]
pub struct Edge {
    pub cues: BTreeSet<&'static str>,
    pub look: f64,
    pub label: f64,
    pub calendar: f64,
    pub score: f64,
}

/// Series of visits (positions into `visits`, two or more each) and the links that made them.
pub fn find(visits: &[Visit]) -> (Vec<Vec<usize>>, BTreeMap<Pair, Edge>) {
    let mut signals: BTreeMap<Pair, BTreeSet<&'static str>> = BTreeMap::new();
    for pair in look_neighbours(visits, (2.0 * (1.0 - 0.83f64)).sqrt()) {
        signals.entry(pair).or_default().insert("вигляд");
    }
    for pair in place_neighbours(visits, 0.3 / 6371.0) {
        signals.entry(pair).or_default().insert("місце");
    }
    let mut labels: BTreeMap<&String, Vec<usize>> = BTreeMap::new();
    for (i, v) in visits.iter().enumerate() {
        for l in &v.labels {
            labels.entry(l).or_default().push(i);
        }
    }
    let rarity: HashMap<&String, f64> = labels
        .iter()
        .map(|(l, ix)| {
            (
                *l,
                1.0 - (ix.len() as f64 - 1.0) / 1usize.max(visits.len().saturating_sub(1)) as f64,
            )
        })
        .collect();
    for (label, ix) in &labels {
        if rarity[label] + 0.4 >= 0.95 {
            for (k, a) in ix.iter().enumerate() {
                for b in &ix[k + 1..] {
                    signals.entry((*a, *b)).or_default().insert("мітки");
                }
            }
        }
    }
    let label_vote = |a: &Visit, b: &Visit| {
        a.labels
            .intersection(&b.labels)
            .map(|l| rarity[l])
            .fold(0.0, f64::max)
    };
    let anchors: Vec<Pair> = signals
        .iter()
        .filter(|(_, c)| c.len() >= 2)
        .map(|(p, _)| *p)
        .collect();
    let controls = graphs::random_pairs(visits.len(), 10_000, 1);
    let weights = calendar_weights(visits, &anchors, &controls);
    let mut edges: BTreeMap<Pair, Edge> = BTreeMap::new();
    for (pair, cues) in &signals {
        let (a, b) = (&visits[pair.0], &visits[pair.1]);
        let calendar: f64 = calendar_levels(&a.calendar, &b.calendar)
            .into_iter()
            .map(|l| weights.get(&l).copied().unwrap_or(0.0))
            .sum();
        let shared = label_vote(a, b);
        let look = if cues.contains("вигляд") {
            crate::numeric::dot_f32(a.look.as_ref().unwrap(), b.look.as_ref().unwrap()) as f64
        } else {
            0.0
        };
        let content =
            look + if cues.contains("місце") {
                0.75
            } else {
                0.0
            } + shared;
        let score = content + 0.4 * calendar.tanh();
        if score >= 0.95 || shared >= 0.95 {
            edges.insert(
                *pair,
                Edge {
                    cues: cues.clone(),
                    look,
                    label: shared,
                    calendar,
                    score,
                },
            );
        }
    }
    let mut owners: Vec<usize> = (0..visits.len()).collect();
    let mut groups: BTreeMap<usize, BTreeSet<usize>> = (0..visits.len())
        .map(|i| (i, BTreeSet::from([i])))
        .collect();
    let mut order: Vec<(&Pair, f64)> = edges.iter().map(|(p, e)| (p, e.score)).collect();
    order.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(y.0)));
    for ((a, b), _) in order {
        let (x, y) = (owners[*a], owners[*b]);
        if x == y {
            continue;
        }
        let complete = groups[&x].iter().all(|i| {
            groups[&y]
                .iter()
                .all(|j| edges.contains_key(&((*i).min(*j), (*i).max(*j))))
        });
        if !complete {
            continue;
        }
        let moved = groups.remove(&y).unwrap();
        for j in &moved {
            owners[*j] = x;
        }
        groups.get_mut(&x).unwrap().extend(moved);
    }
    let series = groups
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|g| g.into_iter().collect())
        .collect();
    (series, edges)
}

/// Visits joined through any link (connected parts of the link graph), groups of two or more.
fn joined(n: usize, edges: &BTreeMap<Pair, Edge>) -> Vec<Vec<usize>> {
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut parent: Vec<usize> = (0..n).collect();
    for (a, b) in edges.keys() {
        let (x, y) = (find(&mut parent, *a), find(&mut parent, *b));
        if x != y {
            parent[x.max(y)] = x.min(y);
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

/// A day in seconds.
const DAY: f64 = 86_400.0;

/// Pieces of one import a few days apart are one shoot, not separate visits: consecutive outings whose
/// files nearly all (nine in ten) came in the same import, from the same folder, with at most three days
/// between them, are merged. A shoot spread over a few days and brought in at once stays whole.
pub fn merge_import_pieces<'a>(mut pieces: Vec<Vec<&'a Facts>>) -> Vec<Vec<&'a Facts>> {
    let span = |g: &Vec<&Facts>| {
        g.iter()
            .filter_map(|f| f.t)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), t| {
                (lo.min(t), hi.max(t))
            })
    };
    pieces.sort_by(|a, b| span(a).0.total_cmp(&span(b).0));
    let arrival = |g: &Vec<&Facts>| -> Option<(i64, String)> {
        let mut c: BTreeMap<&(i64, String), usize> = BTreeMap::new();
        for f in g {
            for a in &f.arrivals {
                *c.entry(a).or_default() += 1;
            }
        }
        c.into_iter()
            .max_by(|x, y| x.1.cmp(&y.1).then(y.0.cmp(x.0)))
            .filter(|x| x.1 * 10 >= g.len() * 9)
            .map(|x| x.0.clone())
    };
    let mut merged: Vec<Vec<&Facts>> = Vec::new();
    for g in pieces {
        if let Some(last) = merged.last_mut() {
            let same = arrival(last).is_some() && arrival(last) == arrival(&g);
            if same && span(&g).0 - span(last).1 <= 3.0 * DAY {
                last.extend(g);
                continue;
            }
        }
        merged.push(g);
    }
    merged
}

/// The archive's own bar for "these two look alike as a whole": the 97th percentile of the cosines
/// between the mean looks of every two visits, never below 0.8.
fn look_bar(visits: &[Visit]) -> f64 {
    let mut c = Vec::new();
    for a in 0..visits.len() {
        for b in a + 1..visits.len() {
            if let (Some(x), Some(y)) = (&visits[a].look, &visits[b].look) {
                c.push(crate::numeric::dot_f32(x, y) as f64);
            }
        }
    }
    if c.is_empty() {
        return 0.8;
    }
    c.sort_by(f64::total_cmp);
    c[((c.len() - 1) as f64 * 0.97) as usize].max(0.8)
}

/// Visits that show the same thing (positions into `visits`; `sizes` is how many files each has; with
/// `outing`, two visits of the same outing are never linked; with `place`, being at the same place
/// counts). Two visits are linked when their mean
/// looks are alike more than the archive's own bar (a plain threshold: a thing shot three times or more
/// has more than one close neighbour, so the old "each other's nearest" condition split it; the user,
/// 2026-12-23, notes/clustering-compare.md), or they were at the same place (≤300 m) and look alike
/// (≥0.7), or they share a label of his that few visits carry. The calendar never decides. A group here is
/// a clique: every two visits in it are linked, so nothing joins by a chain (the series review, where the
/// place cue could chain landscapes); [`same_thing_parts`] joins the links itself. Measured on a test
/// archive with known answers (notes/graphs-quality.md).
pub fn linked(
    visits: &[Visit],
    sizes: &[usize],
    outing: Option<&[usize]>,
    place: bool,
) -> (Vec<Vec<usize>>, BTreeMap<Pair, Edge>) {
    let n = visits.len();
    let bar = look_bar(visits);
    let cos = |a: usize, b: usize| match (&visits[a].look, &visits[b].look) {
        (Some(x), Some(y)) => crate::numeric::dot_f32(x, y) as f64,
        _ => f64::NAN,
    };
    let big = |a: usize| sizes.get(a).copied().unwrap_or(0) >= 2;
    let apart = |a: usize, b: usize| outing.is_none_or(|o| o[a] != o[b]);
    // a label counts only when few visits carry it (a broad one like «товар» says nothing about the thing)
    let mut carriers: BTreeMap<&String, usize> = BTreeMap::new();
    for v in visits {
        for l in &v.labels {
            *carriers.entry(l).or_default() += 1;
        }
    }
    let rare = |l: &String| carriers.get(l).is_some_and(|c| *c <= 2usize.max(n / 10));
    let mut edges: BTreeMap<Pair, Edge> = BTreeMap::new();
    for a in 0..n {
        for b in a + 1..n {
            if !big(a) || !big(b) || !apart(a, b) {
                continue;
            }
            let c = cos(a, b);
            let mut cues = BTreeSet::new();
            if c >= bar {
                cues.insert("вигляд");
            }
            let same_place = place
                && match (visits[a].gps, visits[b].gps) {
                    (Some(p), Some(q)) => graphs::km(p, q) <= 0.3,
                    _ => false,
                };
            if same_place && c >= 0.7 {
                cues.insert("місце");
            }
            let label = visits[a]
                .labels
                .intersection(&visits[b].labels)
                .any(|l| rare(l));
            if label {
                cues.insert("мітки");
            }
            if !cues.is_empty() {
                edges.insert(
                    (a, b),
                    Edge {
                        cues,
                        look: if c.is_finite() { c } else { 0.0 },
                        label: if label { 1.0 } else { 0.0 },
                        calendar: 0.0,
                        score: if c.is_finite() { c } else { 0.0 } + if label { 1.0 } else { 0.0 },
                    },
                );
            }
        }
    }
    let mut owners: Vec<usize> = (0..n).collect();
    let mut groups: BTreeMap<usize, BTreeSet<usize>> =
        (0..n).map(|i| (i, BTreeSet::from([i]))).collect();
    let mut order: Vec<(&Pair, f64)> = edges.iter().map(|(p, e)| (p, e.score)).collect();
    order.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(y.0)));
    for ((a, b), _) in order {
        let (x, y) = (owners[*a], owners[*b]);
        if x == y {
            continue;
        }
        let complete = groups[&x].iter().all(|i| {
            groups[&y]
                .iter()
                .all(|j| edges.contains_key(&((*i).min(*j), (*i).max(*j))))
        });
        if !complete {
            continue;
        }
        let moved = groups.remove(&y).unwrap();
        for j in &moved {
            owners[*j] = x;
        }
        groups.get_mut(&x).unwrap().extend(moved);
    }
    let found = groups
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|g| g.into_iter().collect())
        .collect();
    (found, edges)
}

/// Files that show the same content in separate shoots: whole parts of shoots (the event parts, two
/// files or more), not single pictures, compared across shoots by the same rule as the outings, but
/// never by place: being at the same place says the background is the same, not what is in front of it. Groups of positions into
/// `facts`, each spanning two shoots or more.
pub fn same_thing_parts(facts: &[Facts]) -> Vec<Vec<usize>> {
    let ev = crate::fusion::events(facts, true, false);
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let mut outing_of = vec![usize::MAX; ev.groups.len()];
    for (o, s) in ev.sessions.iter().enumerate() {
        for p in s {
            outing_of[*p] = o;
        }
    }
    let mut parts: Vec<Vec<usize>> = Vec::new();
    let mut outings: Vec<usize> = Vec::new();
    for (p, g) in ev.groups.iter().enumerate() {
        let ix: Vec<usize> = g
            .iter()
            .filter_map(|id| index.get(id.as_str()).copied())
            .collect();
        if ix.len() >= 2 {
            // a part outside every outing is an outing of its own
            outings.push(if outing_of[p] == usize::MAX {
                usize::MAX - p
            } else {
                outing_of[p]
            });
            parts.push(ix);
        }
    }
    let visits: Vec<Visit> = parts
        .iter()
        .map(|m| summarise(&m.iter().map(|i| &facts[*i]).collect::<Vec<_>>()))
        .collect();
    let sizes: Vec<usize> = parts.iter().map(Vec::len).collect();
    // the same thing shot many times: every part above the archive's bar joins its thing (connected
    // parts, not cliques: lighting differs between shoots, so not every two parts of a thing pass the bar;
    // measured F1 85 as cliques, 99 joined; the bar is high and nothing was joined wrongly; 2026-12-23)
    let (_, edges) = linked(&visits, &sizes, Some(&outings), false);
    let found = joined(visits.len(), &edges);
    let mut out: Vec<Vec<usize>> = found
        .into_iter()
        .map(|g| {
            let mut files: Vec<usize> = g.into_iter().flat_map(|v| parts[v].clone()).collect();
            files.sort_unstable();
            files
        })
        .collect();
    out.sort_by(|x, y| y.len().cmp(&x.len()).then(x[0].cmp(&y[0])));
    out
}

/// The series review: visits from the outings, series from the visits, with when each was first found and
/// why every two visits were linked. Python keeps the same shape in meta `fusion_series`.
pub fn review(con: &Connection) -> skrynia_store::Result<Value> {
    let revision = crate::suggest::thing_revision(con)?;
    let cached: Value = con
        .query_row(
            "SELECT value FROM meta WHERE key='fusion_series'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}));
    if cached.get("inputs") == Some(&json!(revision)) {
        return Ok(cached);
    }
    compute(con, &revision, &cached)
}

/// The series review computed afresh; `cached` gives when earlier series were first found.
pub fn compute(con: &Connection, revision: &[i64], cached: &Value) -> skrynia_store::Result<Value> {
    compute_with(con, revision, cached, false)
}

/// The series review the way the Python app found it (calendar-weighted links between outings), kept
/// to check the port against the Python reference.
pub fn compute_python(
    con: &Connection,
    revision: &[i64],
    cached: &Value,
) -> skrynia_store::Result<Value> {
    compute_with(con, revision, cached, true)
}

fn compute_with(
    con: &Connection,
    revision: &[i64],
    cached: &Value,
    python: bool,
) -> skrynia_store::Result<Value> {
    let all = crate::facts::load(con, &LoadOptions::default())?;
    let outings = crate::fusion::events(&all, true, true);
    let things = crate::facts::load_with_user_labels(con, 1)?;
    let by_id: HashMap<&str, &Facts> = things.iter().map(|f| (f.id.as_str(), f)).collect();
    let mut pieces: Vec<Vec<&Facts>> = Vec::new();
    for session in &outings.sessions {
        let frames: Vec<&Facts> = session
            .iter()
            .flat_map(|p| outings.groups[*p].iter())
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        if !frames.is_empty() {
            pieces.push(frames);
        }
    }
    if !python {
        pieces = merge_import_pieces(pieces);
    }
    let visits: Vec<Visit> = pieces.iter().map(|f| summarise(f)).collect();
    let (series, edges) = if python {
        find(&visits)
    } else {
        let sizes: Vec<usize> = pieces.iter().map(Vec::len).collect();
        linked(&visits, &sizes, None, true)
    };
    let now = skrynia_store::now();
    let signature = |group: &Vec<Vec<String>>| {
        let mut s: Vec<Vec<String>> = group
            .iter()
            .map(|v| {
                let mut v = v.clone();
                v.sort();
                v
            })
            .collect();
        s.sort();
        s
    };
    let mut previous: HashMap<Vec<Vec<String>>, Value> = HashMap::new();
    for g in cached
        .get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Ok(v) = serde_json::from_value::<Vec<Vec<String>>>(g["visits"].clone()) {
            previous.insert(signature(&v), g["found"].clone());
        }
    }
    let groups: Vec<Value> = series
        .iter()
        .map(|members| {
            let files: Vec<Vec<String>> =
                members.iter().map(|i| visits[*i].files.clone()).collect();
            let mut why = Vec::new();
            for (k, a) in members.iter().enumerate() {
                for b in &members[k + 1..] {
                    let e = &edges[&(*a, *b)];
                    why.push(
                        json!({"visits": [a, b], "cues": e.cues, "look": e.look, "label": e.label,
                                    "calendar": e.calendar, "score": e.score}),
                    );
                }
            }
            let found = previous
                .get(&signature(&files))
                .cloned()
                .unwrap_or(json!(now));
            json!({"visits": files, "found": found, "why": why})
        })
        .collect();
    Ok(json!({"inputs": revision, "groups": groups}))
}

/// Keep the review in meta when the archive has not changed since it was computed (through the writer).
pub fn store(con: &Connection, result: &Value) -> skrynia_store::Result<bool> {
    if result.get("inputs") != Some(&json!(crate::suggest::thing_revision(con)?)) {
        return Ok(false);
    }
    con.execute(
        "INSERT OR REPLACE INTO meta VALUES('fusion_series',?)",
        [skrynia_store::dumps(result)],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(look: [f32; 2], cal: &[(&'static str, i64)]) -> Visit {
        let n = (look[0] * look[0] + look[1] * look[1]).sqrt();
        Visit {
            files: vec![format!("{look:?}")],
            look: Some(vec![look[0] / n, look[1] / n]),
            gps: None,
            labels: BTreeSet::new(),
            calendar: cal.iter().copied().collect(),
        }
    }

    #[test]
    fn hours_wrap_around_midnight() {
        let a: IndexMap<&str, i64> = [("hour", 23)].into_iter().collect();
        let b: IndexMap<&str, i64> = [("hour", 0)].into_iter().collect();
        assert_eq!(calendar_levels(&a, &b), vec![("hour", true)]);
    }

    #[test]
    fn a_series_is_a_clique_of_alike_visits() {
        let v = vec![
            visit([1.0, 0.0], &[]),
            visit([1.0, 0.01], &[]),
            visit([0.0, 1.0], &[]),
            visit([1.0, 0.02], &[]),
        ];
        let (series, _) = find(&v);
        assert_eq!(series, vec![vec![0, 1, 3]]);
    }
}
