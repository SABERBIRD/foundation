//! Graphs made from the archive's fields by their type, with no list of graphs written by hand
//! (the user, 2026-12-13 15:37 and 15:58: every metadata field is its own graph; every time scale is
//! its own graph; every label is its own graph; all of them vote, and how much each one is worth is
//! learned, not decided by rules).
//!
//! The ways to compare come from the field's type, as in record linkage (Splink's comparison levels,
//! Fellegi–Sunter) and in automatic feature making (Deep Feature Synthesis): a number is compared by
//! ratio, a name by being the same (and how common it is), a moment by the calendar at every scale,
//! a label by whether both files carry it.

use std::any::Any;
use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Local, TimeZone, Timelike};

use crate::facts::{Facts, Field};
use crate::graphs::Graph;

macro_rules! boilerplate {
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

/// The camera settings the archive reads (skrynia-parse `exif::SHOT`) and their names in the window.
pub const SHOT_NAMES: [(&str, &str); 11] = [
    ("exposure", "витримка"),
    ("aperture", "діафрагма"),
    ("iso", "ISO"),
    ("focal", "фокусна відстань"),
    ("focal35", "фокусна відстань (35 мм)"),
    ("white_balance", "баланс білого"),
    ("flash", "спалах"),
    ("lens", "об'єктив"),
    ("exposure_program", "режим зйомки"),
    ("metering", "замір світла"),
    ("exposure_bias", "поправка експозиції"),
];

/// Where a field's value comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A camera setting by its key in [`SHOT_NAMES`].
    Shot(String),
    /// The file's type (its extension).
    FileType,
    /// Width × height in pixels.
    Resolution,
    /// The file's size in bytes.
    Size,
}

impl Source {
    fn value(&self, f: &Facts) -> Option<Field> {
        match self {
            Source::Shot(k) => f.shot.get(k).cloned(),
            Source::FileType => (!f.ext.is_empty()).then(|| Field::Name(f.ext.clone())),
            Source::Resolution => match (f.w, f.h) {
                (Some(w), Some(h)) if w > 0 && h > 0 => Some(Field::Number((w * h) as f64)),
                _ => None,
            },
            Source::Size => f.size.filter(|s| *s > 0).map(|s| Field::Number(s as f64)),
        }
    }
}

/// One field compared by its type. A number: the same, within 1.2 times, within 2 times, farther.
/// A name: the same and rare in this archive, the same and common, different.
#[derive(Clone)]
pub struct FieldGraph {
    pub source: Source,
    pub title: String,
    family: &'static str,
    /// Share of files with each name (set by `prepare`).
    share: HashMap<String, f64>,
    numeric: bool,
}

/// Of files with this field, a name on at most this share of them is rare.
const RARE: f64 = 0.05;

impl FieldGraph {
    pub fn new(source: Source, title: &str, family: &'static str, numeric: bool) -> Self {
        FieldGraph {
            source,
            title: title.to_string(),
            family,
            share: HashMap::new(),
            numeric,
        }
    }
}

impl Graph for FieldGraph {
    fn name(&self) -> &str {
        &self.title
    }
    fn family(&self) -> &str {
        self.family
    }
    fn levels(&self) -> Vec<String> {
        let l: &[&str] = if self.numeric {
            &["те саме", "до 1,2 раза", "до 2 разів", "далі"]
        } else {
            &["те саме, рідкісне", "те саме, звичне", "різне"]
        };
        l.iter().map(|s| s.to_string()).collect()
    }
    fn monotone(&self) -> Vec<std::ops::Range<usize>> {
        if self.numeric {
            vec![0..4]
        } else {
            Vec::new()
        }
    }
    fn prepare(&mut self, facts: &[Facts]) {
        if self.numeric {
            return;
        }
        let mut n: HashMap<String, f64> = HashMap::new();
        let mut total = 0.0f64;
        for f in facts {
            if let Some(Field::Name(v)) = self.source.value(f) {
                *n.entry(v).or_default() += 1.0;
                total += 1.0;
            }
        }
        self.share = n
            .into_iter()
            .map(|(k, c)| (k, c / total.max(1.0)))
            .collect();
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        match (self.source.value(a)?, self.source.value(b)?) {
            (Field::Number(x), Field::Number(y)) => {
                let r = (x.max(y) / x.min(y)).max(1.0);
                Some(if r <= 1.0 + 1e-9 {
                    0
                } else if r <= 1.2 {
                    1
                } else if r <= 2.0 {
                    2
                } else {
                    3
                })
            }
            (Field::Name(x), Field::Name(y)) if !self.numeric => Some(if x != y {
                2
            } else if self.share.get(&x).copied().unwrap_or(0.0) <= RARE {
                0
            } else {
                1
            }),
            _ => None,
        }
    }
    boilerplate!();
}

/// Every field graph: the camera settings, the file's type, its resolution and its size.
pub fn field_graphs() -> Vec<Box<dyn Graph>> {
    let numeric = |k: &str| matches!(k, "exposure" | "aperture" | "iso" | "focal" | "focal35");
    let mut out: Vec<Box<dyn Graph>> = vec![
        Box::new(FieldGraph::new(
            Source::FileType,
            "тип файлу",
            "format",
            false,
        )),
        Box::new(FieldGraph::new(
            Source::Resolution,
            "роздільність",
            "format",
            true,
        )),
        Box::new(FieldGraph::new(
            Source::Size,
            "розмір файлу",
            "format",
            true,
        )),
    ];
    for (k, title) in SHOT_NAMES {
        out.push(Box::new(FieldGraph::new(
            Source::Shot(k.to_string()),
            title,
            "shot",
            numeric(k),
        )));
    }
    out
}

// ------------------------------------------------------------------ the calendar at every scale

/// One scale of the calendar. A cycle (hour of the day, day of the week, day of the year, month,
/// season) is compared around its circle; a count (year, decade) along its line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    HourOfDay,
    DayOfWeek,
    DayOfYear,
    Month,
    Season,
    Year,
    Decade,
}

pub const SCALES: [Scale; 7] = [
    Scale::HourOfDay,
    Scale::DayOfWeek,
    Scale::DayOfYear,
    Scale::Month,
    Scale::Season,
    Scale::Year,
    Scale::Decade,
];

impl Scale {
    fn title(self) -> &'static str {
        match self {
            Scale::HourOfDay => "година доби",
            Scale::DayOfWeek => "день тижня",
            Scale::DayOfYear => "день року",
            Scale::Month => "місяць",
            Scale::Season => "пора року",
            Scale::Year => "рік",
            Scale::Decade => "десятиліття",
        }
    }

    /// The position on this scale and the length of its circle (`None`: a line).
    fn place(self, t: f64) -> (i64, Option<i64>) {
        let d = Local
            .timestamp_opt(t.floor() as i64, 0)
            .earliest()
            .unwrap_or_else(|| {
                Local
                    .timestamp_opt(0, 0)
                    .earliest()
                    .expect("the epoch exists")
            });
        match self {
            Scale::HourOfDay => (d.hour() as i64, Some(24)),
            Scale::DayOfWeek => (d.weekday().num_days_from_monday() as i64, Some(7)),
            Scale::DayOfYear => (d.ordinal0() as i64, Some(365)),
            Scale::Month => (d.month0() as i64, Some(12)),
            Scale::Season => ((d.month() as i64 % 12) / 3, Some(4)),
            Scale::Year => (d.year() as i64, None),
            Scale::Decade => (d.year().div_euclid(10) as i64, None),
        }
    }
}

/// Levels of a distance in units of the scale: the same, 1 apart, up to 3, up to 10, farther; a level a
/// short circle cannot reach is left out.
fn steps(circle: Option<i64>) -> Vec<(i64, String)> {
    let reach = circle.map_or(i64::MAX, |c| c / 2);
    let mut out = vec![(0, "те саме".to_string())];
    for (d, name) in [(1, "поруч"), (3, "до 3"), (10, "до 10")] {
        if d <= reach {
            out.push((d, name.to_string()));
        }
    }
    if reach > out.last().map_or(0, |x| x.0) {
        out.push((i64::MAX, "далі".to_string()));
    }
    out
}

/// One scale of the calendar as a graph. Only a clock that knows the moment counts.
#[derive(Clone)]
pub struct Calendar {
    pub scale: Scale,
}

impl Graph for Calendar {
    fn name(&self) -> &str {
        self.scale.title()
    }
    fn family(&self) -> &str {
        "calendar"
    }
    fn levels(&self) -> Vec<String> {
        steps(self.scale.place(0.0).1)
            .into_iter()
            .map(|(_, n)| n)
            .collect()
    }
    fn monotone(&self) -> Vec<std::ops::Range<usize>> {
        vec![0..self.levels().len()]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        if !(a.reliable() && b.reliable()) {
            return None;
        }
        let ((x, circle), (y, _)) = (self.scale.place(a.t?), self.scale.place(b.t?));
        let mut d = (x - y).abs();
        if let Some(c) = circle {
            d = d.min(c - d);
        }
        steps(circle).iter().position(|(max, _)| d <= *max)
    }
    boilerplate!();
}

pub fn calendar_graphs() -> Vec<Box<dyn Graph>> {
    SCALES
        .iter()
        .map(|s| Box::new(Calendar { scale: *s }) as Box<dyn Graph>)
        .collect()
}

// ------------------------------------------------------------------ every label

/// One of his labels as a graph: both files carry it, or only one does. A pair where neither carries
/// it gets no vote from it (most labels know nothing about most pairs).
#[derive(Clone)]
pub struct LabelGraph {
    pub label: String,
    pub title: String,
}

impl Graph for LabelGraph {
    fn name(&self) -> &str {
        &self.title
    }
    fn family(&self) -> &str {
        "label"
    }
    fn levels(&self) -> Vec<String> {
        vec!["в обох".to_string(), "лише в одного".to_string()]
    }
    fn level(&self, a: &Facts, b: &Facts) -> Option<usize> {
        match (
            a.user_labels.contains(&self.label),
            b.user_labels.contains(&self.label),
        ) {
            (true, true) => Some(0),
            (true, false) | (false, true) => Some(1),
            (false, false) => None,
        }
    }
    boilerplate!();
}

/// A graph for every label of his that sits on at least two files.
pub fn label_graphs(facts: &[Facts], names: &HashMap<String, String>) -> Vec<Box<dyn Graph>> {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for f in facts {
        for l in &f.user_labels {
            *count.entry(l).or_default() += 1;
        }
    }
    count
        .into_iter()
        .filter(|(_, n)| *n >= 2)
        .map(|(l, _)| {
            let title = format!("мітка «{}»", names.get(l).map_or(l, String::as_str));
            Box::new(LabelGraph {
                label: l.to_string(),
                title,
            }) as Box<dyn Graph>
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(iso: &str) -> Facts {
        Facts {
            t: crate::facts::timestamp(iso),
            t_src: Some("exif".into()),
            ..Facts::default()
        }
    }

    #[test]
    fn every_scale_says_its_own() {
        // a birthday moved by a month to a holiday, ten years later
        let (a, b) = (at("2016-05-14T15:00:00"), at("2026-06-13T15:00:00"));
        let level = |s: Scale| {
            let g = Calendar { scale: s };
            g.levels()[g.level(&a, &b).unwrap()].clone()
        };
        assert_eq!(level(Scale::HourOfDay), "те саме");
        assert_eq!(level(Scale::DayOfWeek), "те саме", "both are Saturdays");
        assert_eq!(level(Scale::DayOfYear), "далі");
        assert_eq!(level(Scale::Month), "поруч");
        assert_eq!(
            level(Scale::Season),
            "поруч",
            "late spring and early summer"
        );
        assert_eq!(level(Scale::Year), "до 10");
        assert_eq!(level(Scale::Decade), "поруч");
        // a copy date is not a moment
        let copy = Facts {
            t_src: Some("mtime".into()),
            ..at("2016-05-14T15:00:00")
        };
        assert_eq!(Calendar { scale: Scale::Year }.level(&a, &copy), None);
    }

    #[test]
    fn fields_compare_by_type() {
        let mut a = Facts::default();
        let mut b = Facts::default();
        a.shot.insert("exposure".into(), Field::Number(1.0 / 250.0));
        b.shot.insert("exposure".into(), Field::Number(1.0 / 220.0));
        a.shot.insert("lens".into(), Field::Name("XF23".into()));
        b.shot.insert("lens".into(), Field::Name("XF23".into()));
        let gs = field_graphs();
        let by = |n: &str| gs.iter().find(|g| g.name() == n).unwrap();
        assert_eq!(by("витримка").level(&a, &b), Some(1));
        let mut lens = by("об'єктив").boxed();
        lens.prepare(&[a.clone(), b.clone()]);
        assert_eq!(
            lens.level(&a, &b),
            Some(1),
            "on every file of a two-file archive it is common"
        );
        assert_eq!(by("ISO").level(&a, &b), None, "unknown is no vote");
        a.w = Some(4000);
        a.h = Some(3000);
        b.w = Some(3000);
        b.h = Some(4000);
        assert_eq!(
            by("роздільність").level(&a, &b),
            Some(0),
            "a turned picture has the same pixels"
        );
    }

    #[test]
    fn a_label_votes_only_where_it_is() {
        let mut a = Facts::default();
        let b = Facts::default();
        a.user_labels.insert("L".into());
        let g = LabelGraph {
            label: "L".into(),
            title: "мітка".into(),
        };
        assert_eq!(g.level(&a, &b), Some(1));
        assert_eq!(g.level(&b, &b), None);
        assert_eq!(g.level(&a, &a), Some(0));
    }
}
