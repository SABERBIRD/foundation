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
    let all = crate::facts::load(con, &LoadOptions::default())?;
    let outings = crate::fusion::events(&all, true, true);
    let things = crate::facts::load_with_user_labels(con, 1)?;
    let by_id: HashMap<&str, &Facts> = things.iter().map(|f| (f.id.as_str(), f)).collect();
    let mut visits = Vec::new();
    for session in &outings.sessions {
        let frames: Vec<&Facts> = session
            .iter()
            .flat_map(|p| outings.groups[*p].iter())
            .filter_map(|id| by_id.get(id.as_str()).copied())
            .collect();
        if !frames.is_empty() {
            visits.push(summarise(&frames));
        }
    }
    let (series, edges) = find(&visits);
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
