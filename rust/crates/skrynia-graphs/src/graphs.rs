//! Graphs over facts (Python: `skrynia/graphs.py`). Each graph answers one narrow question about a pair of
//! files with a level ("same camera, under a minute apart", "same folder"); `None` means "don't know".
//! A graph never says how much its level is worth: that is learned per archive (`fusion`).

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use serde_json::{json, Value};

use crate::facts::Facts;
use crate::numeric::{dot_f32, median, quantile, quantile_f32, searchsorted};
use crate::rng::{NumpyRng, PyRandom};

pub const MIN: f64 = 60.0;
pub const HOUR: f64 = 3600.0;
pub const DAY: f64 = 86400.0;

/// A pair of file positions, smaller first.
pub type Pair = (usize, usize);

/// One graph between files.
pub trait Graph: Send + Sync {
    fn name(&self) -> &str;
    fn family(&self) -> &str;
    /// The blocking rule built from this graph ("" = none).
    fn rule(&self) -> &str {
        ""
    }
    /// Human-readable levels, the most "together" first.
    fn levels(&self) -> Vec<String>;
    /// Runs of levels ordered by closeness: a farther level may never vote more "together".
    fn monotone(&self) -> Vec<Range<usize>> {
        Vec::new()
    }
    /// Stated votes for levels learning cannot see.
    fn unseen(&self) -> Vec<(usize, f64)> {
        Vec::new()
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize>;
    fn votes(&self, weights: Vec<f64>) -> Vec<f64> {
        weights
    }
    /// Calibrate on this archive before scoring.
    fn prepare(&mut self, _facts: &[Facts]) {}
    /// What `prepare` found, kept with the learned weights.
    fn params(&self) -> Value {
        json!({})
    }
    fn set_params(&mut self, _params: &Value) {}
    fn boxed(&self) -> Box<dyn Graph>;
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

macro_rules! graph_boilerplate {
    () => {
        fn boxed(&self) -> Box<dyn Graph> {
            Box::new(self.clone())
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
    };
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn bin(x: f64, edges: &[f64]) -> usize {
    edges.iter().position(|e| x <= *e).unwrap_or(edges.len())
}

// ------------------------------------------------------------------ time

const SAME: [f64; 6] = [MIN, 10.0 * MIN, HOUR, 6.0 * HOUR, DAY, 7.0 * DAY];
const OTHER: [f64; 4] = [10.0 * MIN, HOUR, 6.0 * HOUR, DAY];
const WEAK: [f64; 2] = [DAY, 3.0 * DAY];

fn time_levels() -> Vec<String> {
    let mut out = Vec::new();
    for s in [
        "≤ 1 хв",
        "≤ 10 хв",
        "≤ 1 год",
        "≤ 6 год",
        "≤ доби",
        "≤ тижня",
        "> тижня",
    ] {
        out.push(format!("та сама камера, {s}"));
    }
    for s in ["≤ 10 хв", "≤ 1 год", "≤ 6 год", "≤ доби", "> доби"] {
        out.push(format!("різні камери, {s}"));
    }
    for s in ["≤ 10 хв", "≤ 1 год", "≤ 6 год", "≤ доби", "> доби"] {
        out.push(format!("камера невідома, {s}"));
    }
    for s in ["≤ доби", "≤ 3 діб", "далі"] {
        out.push(format!("неточна дата, {s}"));
    }
    out
}

/// Time gap, judged by how much the clocks can be trusted. With `gap` set (the outing question), a pause
/// longer than the pause learned between outings has a level of its own (Python: `OutingTime`).
#[derive(Clone, Default)]
pub struct Time {
    pub outing: bool,
    pub gap: Option<f64>,
    pub inside: Option<f64>,
}

impl Time {
    pub fn plain() -> Self {
        Time::default()
    }

    pub fn outing() -> Self {
        Time {
            outing: true,
            ..Time::default()
        }
    }

    fn base_level(a: &Facts, b: &Facts) -> Option<usize> {
        let (ta, tb) = (a.t?, b.t?);
        let gap = (ta - tb).abs();
        if a.reliable() && b.reliable() {
            if let (Some(ca), Some(cb)) = (&a.camera, &b.camera) {
                if ca == cb {
                    return Some(bin(gap, &SAME));
                }
                return Some(7 + bin(gap, &OTHER));
            }
            return Some(12 + bin(gap, &OTHER));
        }
        Some(17 + bin(gap, &WEAK))
    }
}

impl Graph for Time {
    fn name(&self) -> &str {
        "час"
    }
    fn family(&self) -> &str {
        "time"
    }
    fn rule(&self) -> &str {
        "time"
    }
    fn levels(&self) -> Vec<String> {
        let mut out = time_levels();
        if self.outing {
            out.push("довша за вивчену паузу між зйомками".into());
        }
        out
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..7, 7..12, 12..17, 17..20]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        let level = Self::base_level(a, b)?;
        if let Some(gap) = self.gap {
            if a.reliable() && b.reliable() && (a.t? - b.t?).abs() > gap {
                return Some(20);
            }
        }
        Some(level)
    }
    fn prepare(&mut self, facts: &[Facts]) {
        if self.outing {
            let times: Vec<f64> = facts
                .iter()
                .filter(|f| f.reliable())
                .filter_map(|f| f.t)
                .collect();
            if let Some((gap, inside)) = crate::fusion::pause_fit(&times) {
                self.gap = Some(gap);
                self.inside = Some(inside);
            }
        }
    }
    fn params(&self) -> Value {
        if self.outing {
            json!({"gap": self.gap, "inside": self.inside})
        } else {
            json!({})
        }
    }
    fn set_params(&mut self, params: &Value) {
        if self.outing {
            self.gap = params.get("gap").and_then(Value::as_f64);
            self.inside = params.get("inside").and_then(Value::as_f64);
        }
    }
    graph_boilerplate!();
}

/// Same camera model (known for both).
#[derive(Clone, Default)]
pub struct Device;

impl Graph for Device {
    fn name(&self) -> &str {
        "камера"
    }
    fn family(&self) -> &str {
        "device"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["та сама камера", "різні камери"])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        Some(if a.camera.as_ref()? == b.camera.as_ref()? {
            0
        } else {
            1
        })
    }
    graph_boilerplate!();
}

/// Where the files lay: same folder with neighbouring numbers, same folder, sibling folder, other.
#[derive(Clone, Default)]
pub struct Location;

fn parent_folders(folders: &[String]) -> BTreeSet<&str> {
    folders
        .iter()
        .filter_map(|f| f.rfind('/').map(|k| &f[..k]))
        .collect()
}

impl Graph for Location {
    fn name(&self) -> &str {
        "де лежить"
    }
    fn family(&self) -> &str {
        "location"
    }
    fn rule(&self) -> &str {
        "folder"
    }
    fn levels(&self) -> Vec<String> {
        strings(&[
            "та сама папка, номери поруч",
            "та сама папка",
            "сусідня папка",
            "інша папка",
        ])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.folders.is_empty() || b.folders.is_empty() {
            return None;
        }
        if a.folders.iter().any(|f| b.folders.contains(f)) {
            for (pa, na) in &a.seqs {
                for (pb, nb) in &b.seqs {
                    if pa == pb && (na - nb).abs() <= 10 {
                        return Some(0);
                    }
                }
            }
            return Some(1);
        }
        let (pa, pb) = (parent_folders(&a.folders), parent_folders(&b.folders));
        Some(if pa.intersection(&pb).next().is_some() {
            2
        } else {
            3
        })
    }
    graph_boilerplate!();
}

/// Bits that differ between two hex hashes (`bin(int(x,16) ^ int(y,16)).count("1")`).
fn hamming(x: &str, y: &str) -> Option<u32> {
    let (x, y): (Vec<char>, Vec<char>) = (x.chars().rev().collect(), y.chars().rev().collect());
    let mut bits = 0;
    for k in 0..x.len().max(y.len()) {
        let dx = x.get(k).map_or(Some(0), |c| c.to_digit(16))?;
        let dy = y.get(k).map_or(Some(0), |c| c.to_digit(16))?;
        bits += (dx ^ dy).count_ones();
    }
    Some(bits)
}

/// The same picture (pixels, or dHash). Its top level has a stated vote until the archive shows enough
/// such pairs. In the same-thing question (`thing`), different frames do not count against identity.
#[derive(Clone, Default)]
pub struct Picture {
    pub thing: bool,
}

impl Graph for Picture {
    fn name(&self) -> &str {
        "той самий кадр"
    }
    fn family(&self) -> &str {
        "picture"
    }
    fn rule(&self) -> &str {
        "picture"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["той самий кадр", "дуже схожий", "різні"])
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..3]
    }
    fn unseen(&self) -> Vec<(usize, f64)> {
        vec![(0, 6.0)]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.pixel.is_some() && a.pixel == b.pixel {
            return Some(0);
        }
        let h = hamming(a.dhash.as_ref()?, b.dhash.as_ref()?)?;
        Some(if h <= 6 {
            0
        } else if h <= 12 {
            1
        } else {
            2
        })
    }
    fn votes(&self, mut weights: Vec<f64>) -> Vec<f64> {
        if self.thing {
            weights[2] = 0.0;
        }
        weights
    }
    graph_boilerplate!();
}

/// Distance between two GPS points in kilometres (haversine).
pub fn km(p: (f64, f64), q: (f64, f64)) -> f64 {
    let (la1, lo1, la2, lo2) = (
        p.0.to_radians(),
        p.1.to_radians(),
        q.0.to_radians(),
        q.1.to_radians(),
    );
    let h = ((la2 - la1) / 2.0).sin().powi(2)
        + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    6371.0 * 2.0 * h.min(1.0).sqrt().asin()
}

#[derive(Clone, Default)]
pub struct Place;

impl Graph for Place {
    fn name(&self) -> &str {
        "GPS"
    }
    fn family(&self) -> &str {
        "gps"
    }
    fn rule(&self) -> &str {
        "gps"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["≤ 300 м", "≤ 3 км", "≤ 30 км", "далі"])
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..4]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        Some(bin(km(a.gps?, b.gps?), &[0.3, 3.0, 30.0]))
    }
    graph_boilerplate!();
}

/// Named colours of the picture: share of colours in common.
#[derive(Clone, Default)]
pub struct Colour;

impl Graph for Colour {
    fn name(&self) -> &str {
        "кольори"
    }
    fn family(&self) -> &str {
        "colour"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["майже ті самі", "частково", "різні"])
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..3]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.colours.is_empty() || b.colours.is_empty() {
            return None;
        }
        let common = a
            .colours
            .keys()
            .filter(|k| b.colours.contains_key(*k))
            .count();
        let union = a.colours.len() + b.colours.len() - common;
        let j = common as f64 / union as f64;
        Some(if j >= 0.6 {
            0
        } else if j >= 0.3 {
            1
        } else {
            2
        })
    }
    graph_boilerplate!();
}

/// Format and resolution.
#[derive(Clone, Default)]
pub struct Format;

impl Graph for Format {
    fn name(&self) -> &str {
        "формат"
    }
    fn family(&self) -> &str {
        "format"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["той самий формат і розмір", "той самий формат", "різні"])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.ext.is_empty() || b.ext.is_empty() {
            return None;
        }
        if a.ext != b.ext {
            return Some(2);
        }
        let truthy = |w: Option<i64>| w.is_some_and(|v| v != 0);
        if truthy(a.w) && truthy(b.w) {
            let sa: BTreeSet<Option<i64>> = [a.w, a.h].into_iter().collect();
            let sb: BTreeSet<Option<i64>> = [b.w, b.h].into_iter().collect();
            if sa == sb {
                return Some(0);
            }
        }
        Some(1)
    }
    graph_boilerplate!();
}

/// Cosine of two looks, as numpy gives it for float32 vectors.
pub fn cosine(a: &[f32], b: &[f32]) -> f64 {
    dot_f32(a, b) as f64
}

/// Choose the observed boundary with the largest sensitivity minus false-positive rate.
pub fn separation_cut(matches: &[f64], controls: &[f64]) -> Option<f64> {
    if matches.is_empty() || controls.is_empty() {
        return None;
    }
    let mut matched = matches.to_vec();
    matched.sort_by(f64::total_cmp);
    let mut chance = controls.to_vec();
    chance.sort_by(f64::total_cmp);
    let mut choices: Vec<f64> = matched.iter().chain(&chance).copied().collect();
    choices.sort_by(f64::total_cmp);
    choices.dedup();
    let mut best: Option<(f64, f64)> = None;
    for c in choices {
        let contrast = searchsorted(&chance, c) as f64 / chance.len() as f64
            - searchsorted(&matched, c) as f64 / matched.len() as f64;
        if best.is_none_or(|(b, _)| contrast > b) {
            best = Some((contrast, c));
        }
    }
    best.filter(|(c, _)| *c > 0.0).map(|(_, v)| v)
}

/// How alike two pictures look (CLIP cosine), with levels calibrated on this archive by how rare such a
/// likeness is among random pairs. In the same-thing question (`thing`) the levels are calibrated with
/// independent examples of one thing (`examples`) against random controls.
#[derive(Clone, Default)]
pub struct Look {
    pub thing: bool,
    pub edges: Option<Vec<f64>>,
    pub examples: BTreeSet<Pair>,
}

const RARE: [f64; 4] = [0.001, 0.01, 0.05, 0.25];

impl Look {
    pub fn plain() -> Self {
        Look::default()
    }

    pub fn thing() -> Self {
        Look {
            thing: true,
            ..Look::default()
        }
    }

    fn prepare_random(&mut self, facts: &[Facts], k: usize, seed: u64) {
        let idx: Vec<usize> = (0..facts.len())
            .filter(|i| facts[*i].look.is_some())
            .collect();
        if idx.len() < 50 {
            self.edges = None;
            return;
        }
        let mut rng = NumpyRng::new(seed);
        let a = rng.choice(&idx, k);
        let b = rng.choice(&idx, k);
        let cos: Vec<f32> = a
            .iter()
            .zip(&b)
            .filter(|(x, y)| x != y)
            .map(|(x, y)| {
                dot_f32(
                    facts[*x].look.as_ref().unwrap(),
                    facts[*y].look.as_ref().unwrap(),
                )
            })
            .collect();
        self.edges = Some(
            RARE.iter()
                .map(|r| quantile_f32(&cos, 1.0 - r) as f64)
                .collect(),
        );
    }

    fn prepare_thing(&mut self, facts: &[Facts], k: usize, seed: u64) {
        let cos = |a: usize, b: usize| match (&facts[a].look, &facts[b].look) {
            (Some(x), Some(y)) => Some(cosine(x, y)),
            _ => None,
        };
        let controls: Vec<f64> = random_pairs(facts.len(), k.min(10 * facts.len()), seed)
            .into_iter()
            .filter(|p| !self.examples.contains(p))
            .filter_map(|(a, b)| cos(a, b))
            .collect();
        let examples: Vec<f64> = self
            .examples
            .iter()
            .filter_map(|(a, b)| cos(*a, *b))
            .collect();
        let Some(boundary) = separation_cut(&examples, &controls) else {
            self.prepare_random(facts, k, seed);
            return;
        };
        self.edges = Some(vec![
            boundary.max(quantile(&examples, 0.75)),
            boundary.max(quantile(&examples, 0.5)),
            boundary,
            boundary.min(median(&controls)),
        ]);
    }
}

impl Graph for Look {
    fn name(&self) -> &str {
        "вигляд"
    }
    fn family(&self) -> &str {
        "look"
    }
    fn rule(&self) -> &str {
        "look"
    }
    fn levels(&self) -> Vec<String> {
        if self.thing {
            strings(&[
                "найвища схожість",
                "дуже схожі",
                "схожі",
                "звичайно",
                "різні",
            ])
        } else {
            strings(&[
                "дуже схожі (як 1 з 1000 випадкових пар)",
                "схожі (1 зі 100)",
                "трохи схожі (1 з 20)",
                "звичайно",
                "різні",
            ])
        }
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..5]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        let edges = self.edges.as_ref()?;
        let c = cosine(a.look.as_ref()?, b.look.as_ref()?);
        Some(edges.iter().position(|e| c >= *e).unwrap_or(edges.len()))
    }
    fn prepare(&mut self, facts: &[Facts]) {
        if self.thing {
            self.prepare_thing(facts, 20_000, 7);
        } else {
            self.prepare_random(facts, 20_000, 7);
        }
    }
    fn params(&self) -> Value {
        json!({"edges": self.edges})
    }
    fn set_params(&mut self, params: &Value) {
        self.edges = params
            .get("edges")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_f64).collect());
    }
    graph_boilerplate!();
}

/// What kind of picture (CLIP, nearest of a few prompts).
#[derive(Clone, Default)]
pub struct Kind;

impl Graph for Kind {
    fn name(&self) -> &str {
        "що це"
    }
    fn family(&self) -> &str {
        "kind"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["той самий вид", "різний вид"])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        Some(if a.kind_pic.as_ref()? == b.kind_pic.as_ref()? {
            0
        } else {
            1
        })
    }
    graph_boilerplate!();
}

/// Import batch and folder together (probe only).
#[derive(Clone, Default)]
pub struct Arrival;

impl Graph for Arrival {
    fn name(&self) -> &str {
        "надійшли разом"
    }
    fn family(&self) -> &str {
        "location"
    }
    fn levels(&self) -> Vec<String> {
        strings(&[
            "спільна папка в одному імпорті",
            "спільний імпорт",
            "окремі імпорти",
        ])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.arrivals.is_empty() || b.arrivals.is_empty() {
            return None;
        }
        if a.arrivals.intersection(&b.arrivals).next().is_some() {
            return Some(0);
        }
        let ba: BTreeSet<i64> = a.arrivals.iter().map(|x| x.0).collect();
        Some(if b.arrivals.iter().any(|x| ba.contains(&x.0)) {
            1
        } else {
            2
        })
    }
    graph_boilerplate!();
}

/// Presence from a person detector (probe only).
#[derive(Clone, Default)]
pub struct People;

impl Graph for People {
    fn name(&self) -> &str {
        "люди в кадрі"
    }
    fn family(&self) -> &str {
        "people"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["люди в обох кадрах", "в одному з двох", "немає в обох"])
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        Some(2 - a.people? as usize - b.people? as usize)
    }
    graph_boilerplate!();
}

/// Brightness and sharpness, scaled to the archive's observed variation (probe only).
#[derive(Clone, Default)]
pub struct ImageQuality {
    pub edges: Vec<f64>,
    pub scale: Vec<(&'static str, f64)>,
}

impl ImageQuality {
    fn difference(field: &str, a: &Facts, b: &Facts) -> Option<f64> {
        let (x, y) = match field {
            "sharp" => (a.sharp?.ln_1p(), b.sharp?.ln_1p()),
            _ => (a.brightness?, b.brightness?),
        };
        Some((x - y).abs())
    }

    fn distance(&self, a: &Facts, b: &Facts) -> Option<f64> {
        let known: Vec<f64> = self
            .scale
            .iter()
            .filter_map(|(field, scale)| Self::difference(field, a, b).map(|d| d / scale))
            .collect();
        if known.is_empty() {
            None
        } else {
            Some(known.iter().sum::<f64>() / known.len() as f64)
        }
    }
}

impl Graph for ImageQuality {
    fn name(&self) -> &str {
        "світло й різкість"
    }
    fn family(&self) -> &str {
        "quality"
    }
    fn levels(&self) -> Vec<String> {
        strings(&["ближча чверть", "ближча половина", "дальша половина"])
    }
    fn prepare(&mut self, facts: &[Facts]) {
        let pairs = random_pairs(facts.len(), facts.len().min(20_000), 1);
        self.scale.clear();
        for field in ["brightness", "sharp"] {
            let d: Vec<f64> = pairs
                .iter()
                .filter_map(|(a, b)| Self::difference(field, &facts[*a], &facts[*b]))
                .collect();
            if !d.is_empty() {
                let m = median(&d);
                if m > 0.0 {
                    self.scale.push((field, m));
                }
            }
        }
        let distances: Vec<f64> = pairs
            .iter()
            .filter_map(|(a, b)| self.distance(&facts[*a], &facts[*b]))
            .collect();
        self.edges = if distances.is_empty() {
            Vec::new()
        } else {
            vec![quantile(&distances, 0.25), quantile(&distances, 0.5)]
        };
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        Some(bin(self.distance(a, b)?, &self.edges))
    }
    graph_boilerplate!();
}

/// One vote from the rarest explicitly endorsed label shared by the pair.
#[derive(Clone, Default)]
pub struct SharedLabels {
    pub counts: BTreeMap<String, usize>,
    pub files: usize,
    pub parents: BTreeMap<String, Vec<String>>,
}

const RARITY: [f64; 4] = [1.0 / 256.0, 1.0 / 64.0, 1.0 / 16.0, 1.0 / 4.0];

impl SharedLabels {
    pub fn new(parents: BTreeMap<String, Vec<String>>) -> Self {
        SharedLabels {
            parents,
            ..SharedLabels::default()
        }
    }

    pub fn ancestors(&self, label: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut pending: Vec<String> = self.parents.get(label).cloned().unwrap_or_default();
        while let Some(parent) = pending.pop() {
            if seen.insert(parent.clone()) {
                pending.extend(self.parents.get(&parent).cloned().unwrap_or_default());
            }
        }
        seen
    }

    pub fn level_for(&self, count: usize) -> usize {
        let files = self.files as f64;
        let chance = (count * count.saturating_sub(1)) as f64 / (files * (files - 1.0)).max(1.0);
        bin(chance, &RARITY)
    }

    pub fn select(&self, shared: &BTreeSet<String>) -> Option<String> {
        let known: BTreeSet<&String> = shared
            .iter()
            .filter(|l| self.counts.contains_key(*l))
            .collect();
        let ancestors: HashMap<&String, BTreeSet<String>> =
            known.iter().map(|l| (*l, self.ancestors(l))).collect();
        let covered: BTreeSet<&String> = known
            .iter()
            .flat_map(|child| {
                known
                    .iter()
                    .filter(|parent| {
                        ancestors[child].contains(**parent) && !ancestors[*parent].contains(*child)
                    })
                    .copied()
                    .collect::<Vec<_>>()
            })
            .collect();
        known
            .into_iter()
            .filter(|l| !covered.contains(l))
            .min_by(|a, b| (self.counts[*a], a).cmp(&(self.counts[*b], b)))
            .cloned()
    }

    pub fn witness(&self, a: &Facts, b: &Facts) -> Option<String> {
        let shared: BTreeSet<String> = a
            .user_labels
            .intersection(&b.user_labels)
            .cloned()
            .collect();
        self.select(&shared)
    }

    /// Pairs inside each narrow label: a bounded, evenly spaced ring through its files.
    pub fn candidates(&self, facts: &[Facts], neighbours: usize) -> BTreeSet<Pair> {
        let mut buckets: BTreeMap<&String, Vec<usize>> = BTreeMap::new();
        for (i, f) in facts.iter().enumerate() {
            for label in &f.user_labels {
                if let Some(count) = self.counts.get(label) {
                    if self.level_for(*count) <= 2 {
                        buckets.entry(label).or_default().push(i);
                    }
                }
            }
        }
        let mut pairs = BTreeSet::new();
        for members in buckets.values() {
            if members.len() <= 1 {
                continue;
            }
            let n = members.len();
            let steps = neighbours.min(((n - 1) / 4).max(1));
            let offsets: BTreeSet<usize> = (0..steps).map(|k| 1 + k * (n - 1) / steps).collect();
            for (i, a) in members.iter().enumerate() {
                for offset in &offsets {
                    let b = members[(i + offset) % n];
                    pairs.insert(((*a).min(b), (*a).max(b)));
                }
            }
        }
        pairs
    }
}

impl Graph for SharedLabels {
    fn name(&self) -> &str {
        "спільні мітки"
    }
    fn family(&self) -> &str {
        "labels"
    }
    fn rule(&self) -> &str {
        "labels"
    }
    fn levels(&self) -> Vec<String> {
        strings(&[
            "до 1 з 256 пар",
            "до 1 з 64 пар",
            "до 1 з 16 пар",
            "до 1 з 4 пар",
            "поширена мітка",
        ])
    }
    fn monotone(&self) -> Vec<Range<usize>> {
        vec![0..5]
    }
    fn votes(&self, weights: Vec<f64>) -> Vec<f64> {
        weights.into_iter().map(|w| w.max(0.0)).collect()
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if a.user_labels.is_empty() || b.user_labels.is_empty() {
            return None;
        }
        let label = self.witness(a, b)?;
        Some(self.level_for(self.counts[&label]))
    }
    fn prepare(&mut self, facts: &[Facts]) {
        self.files = facts.iter().filter(|f| !f.user_labels.is_empty()).count();
        self.counts.clear();
        for f in facts {
            for label in &f.user_labels {
                *self.counts.entry(label.clone()).or_default() += 1;
            }
        }
    }
    fn params(&self) -> Value {
        json!({"counts": self.counts, "files": self.files, "parents": self.parents})
    }
    fn set_params(&mut self, params: &Value) {
        self.counts = params
            .get("counts")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0) as usize))
                    .collect()
            })
            .unwrap_or_default();
        self.files = params.get("files").and_then(Value::as_u64).unwrap_or(0) as usize;
        self.parents = params
            .get("parents")
            .and_then(Value::as_object)
            .map(|o| {
                o.iter()
                    .map(|(k, v)| {
                        let list = v
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(|x| x.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        (k.clone(), list)
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    graph_boilerplate!();
}

/// The graphs of the event question (the camera is already inside Time).
pub fn event_graphs(outing: bool) -> Vec<Box<dyn Graph>> {
    let mut out: Vec<Box<dyn Graph>> = vec![
        Box::new(if outing {
            Time::outing()
        } else {
            Time::plain()
        }),
        Box::new(Location),
        Box::new(Picture::default()),
        Box::new(Place),
        Box::new(Colour),
        Box::new(Device),
    ];
    // every field the archive reads, compared by its type, and the calendar at every scale
    out.extend(crate::fields::field_graphs());
    out.extend(crate::fields::calendar_graphs());
    out.push(Box::new(Look::plain()));
    out.push(Box::new(Kind));
    out
}

/// The graphs as the Python app had them (kept so the port can still be checked against it).
pub fn python_event_graphs(outing: bool) -> Vec<Box<dyn Graph>> {
    vec![
        Box::new(if outing {
            Time::outing()
        } else {
            Time::plain()
        }),
        Box::new(Location),
        Box::new(Picture::default()),
        Box::new(Place),
        Box::new(Colour),
        Box::new(Format),
        Box::new(Look::plain()),
        Box::new(Kind),
    ]
}

// ------------------------------------------------------------------ candidate pairs (blocking)

/// Candidate pairs per blocking rule, in the rules' order.
pub type Rules = Vec<(&'static str, BTreeSet<Pair>)>;

/// The pairs of one rule.
pub fn rule<'a>(rules: &'a Rules, name: &str) -> &'a BTreeSet<Pair> {
    static EMPTY: BTreeSet<Pair> = BTreeSet::new();
    rules
        .iter()
        .find(|(r, _)| *r == name)
        .map_or(&EMPTY, |(_, p)| p)
}

/// Pairs worth scoring, per blocking rule: time, folder, picture, gps, look.
pub fn candidates(facts: &[Facts], focus: Option<&BTreeSet<usize>>) -> Rules {
    let (k_time, k_name, max_gap, k_look) = (12usize, 8usize, 3.0 * DAY, 8usize);
    let mut rules: BTreeMap<&'static str, BTreeSet<Pair>> = BTreeMap::new();
    for rule in ["time", "folder", "picture", "gps", "look"] {
        rules.insert(rule, BTreeSet::new());
    }
    if focus.is_some_and(|f| f.is_empty()) {
        return rules.into_iter().collect();
    }
    let keep = |i: usize, j: usize| focus.is_none_or(|f| f.contains(&i) || f.contains(&j));
    let mut add = |rule: &'static str, i: usize, j: usize| {
        if i != j && keep(i, j) {
            rules.get_mut(rule).unwrap().insert((i.min(j), i.max(j)));
        }
    };
    let mut timed: Vec<(f64, usize)> = facts
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.t.map(|t| (t, i)))
        .collect();
    timed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut by_cam: BTreeMap<Option<&str>, Vec<(f64, usize)>> = BTreeMap::new();
    for (t, i) in &timed {
        let f = &facts[*i];
        let key = if f.reliable() {
            f.camera.as_deref()
        } else {
            None
        };
        by_cam.entry(key).or_default().push((*t, *i));
    }
    for seq in by_cam.values().chain(std::iter::once(&timed)) {
        for x in 0..seq.len() {
            for y in x + 1..seq.len().min(x + 1 + k_time) {
                if seq[y].0 - seq[x].0 > max_gap {
                    break;
                }
                add("time", seq[x].1, seq[y].1);
            }
        }
    }
    let mut by_folder: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for (i, f) in facts.iter().enumerate() {
        for (path, name) in f.paths.iter().zip(&f.names) {
            let folder = path
                .rfind('/')
                .map_or(String::new(), |k| path[..k].to_string());
            by_folder
                .entry(folder)
                .or_default()
                .push((name.to_lowercase(), i));
        }
    }
    for seq in by_folder.values_mut() {
        seq.sort();
        for x in 0..seq.len() {
            for y in x + 1..seq.len().min(x + 1 + k_name) {
                add("folder", seq[x].1, seq[y].1);
            }
        }
    }
    let mut cells: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
    for (i, f) in facts.iter().enumerate() {
        if let Some((lat, lon)) = f.gps {
            cells
                .entry((format!("{lat:.2}"), format!("{lon:.2}")))
                .or_default()
                .push(i);
        }
    }
    for b in cells.values() {
        if b.len() <= 50 {
            for x in 0..b.len() {
                for y in x + 1..b.len() {
                    add("gps", b[x], b[y]);
                }
            }
        }
    }
    rules.insert("picture", picture_candidates(facts, focus));
    rules.insert(
        "look",
        look_candidates(facts, k_look, Some(7.0 * DAY), focus),
    );
    ["time", "folder", "picture", "gps", "look"]
        .into_iter()
        .map(|r| (r, rules.remove(r).unwrap_or_default()))
        .collect()
}

/// Every pair of any rule, sorted.
pub fn union(rules: &Rules) -> Vec<Pair> {
    let all: BTreeSet<Pair> = rules.iter().flat_map(|(_, p)| p.iter()).copied().collect();
    all.into_iter().collect()
}

/// Pairs with the same pixels or a shared quarter of their dHash.
pub fn picture_candidates(facts: &[Facts], focus: Option<&BTreeSet<usize>>) -> BTreeSet<Pair> {
    let keep = |i: usize, j: usize| focus.is_none_or(|f| f.contains(&i) || f.contains(&j));
    let mut buckets: BTreeMap<(i8, String), Vec<usize>> = BTreeMap::new();
    for (i, f) in facts.iter().enumerate() {
        if let Some(p) = &f.pixel {
            buckets.entry((-1, p.clone())).or_default().push(i);
        }
        if let Some(d) = &f.dhash {
            if d.chars().count() == 16 {
                let chars: Vec<char> = d.chars().collect();
                for q in 0..4 {
                    let part: String = chars[4 * q..4 * q + 4].iter().collect();
                    buckets.entry((q as i8, part)).or_default().push(i);
                }
            }
        }
    }
    let mut pairs = BTreeSet::new();
    for ((kind, _), members) in &buckets {
        if members.len() > 50 {
            if *kind == -1 {
                let anchor = match focus {
                    Some(f) => members
                        .iter()
                        .copied()
                        .find(|i| f.contains(i))
                        .unwrap_or(members[0]),
                    None => members[0],
                };
                for b in members {
                    if anchor != *b && keep(anchor, *b) {
                        pairs.insert((anchor.min(*b), anchor.max(*b)));
                    }
                }
            }
            continue;
        }
        for (x, a) in members.iter().enumerate() {
            for b in &members[x + 1..] {
                if keep(*a, *b) {
                    pairs.insert((*a, *b));
                }
            }
        }
    }
    pairs
}

/// Exact nearest neighbours by look; a `None` gap includes all dates.
pub fn look_candidates(
    facts: &[Facts],
    k: usize,
    max_gap: Option<f64>,
    focus: Option<&BTreeSet<usize>>,
) -> BTreeSet<Pair> {
    let idx: Vec<usize> = (0..facts.len())
        .filter(|i| facts[*i].look.is_some())
        .collect();
    let mut pairs = BTreeSet::new();
    if idx.len() < 2 || k == 0 {
        return pairs;
    }
    let k = k.min(idx.len() - 1);
    for (x, &fx) in idx.iter().enumerate() {
        if focus.is_some_and(|f| !f.contains(&fx)) {
            continue;
        }
        let lx = facts[fx].look.as_ref().unwrap();
        let mut scores: Vec<(f32, usize)> = idx
            .iter()
            .enumerate()
            .filter(|(y, _)| *y != x)
            .map(|(y, &fy)| (dot_f32(lx, facts[fy].look.as_ref().unwrap()), y))
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, y) in scores.into_iter().take(k) {
            let fy = idx[y];
            let close = match (max_gap, facts[fx].t, facts[fy].t) {
                (Some(gap), Some(tx), Some(ty)) => (tx - ty).abs() <= gap,
                _ => true,
            };
            if close {
                pairs.insert((fx.min(fy), fx.max(fy)));
            }
        }
    }
    pairs
}

/// Random pairs (almost none belong together): the anchor for how often a level happens by chance.
/// Python's `random.Random(seed)`, so both sides draw the same pairs; returned sorted.
pub fn random_pairs(n: usize, k: usize, seed: u64) -> Vec<Pair> {
    if n < 2 {
        return Vec::new();
    }
    let k = k.min(n * (n - 1) / 2);
    let mut rnd = PyRandom::new(seed);
    let mut out = BTreeSet::new();
    while out.len() < k {
        let i = rnd.randrange(n as u64) as usize;
        let j = rnd.randrange(n as u64) as usize;
        if i != j {
            out.insert((i.min(j), i.max(j)));
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes_differ_by_their_bits() {
        assert_eq!(hamming("00ff", "00f0"), Some(4));
        assert_eq!(hamming("1", "0001"), Some(0));
        assert_eq!(hamming("zz", "00"), None);
    }

    #[test]
    fn separation_cut_picks_the_widest_gap() {
        assert_eq!(separation_cut(&[0.9, 0.95], &[0.1, 0.2, 0.3]), Some(0.9));
        assert_eq!(separation_cut(&[0.1], &[0.9]), None);
    }
}
