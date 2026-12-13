//! From a story to proposals: which photos of the batch look like one event, and which of them fit an
//! event the archive already knows. The story is the compass: the days and labels it names weigh in on top
//! of what the graphs found (time, place, device, look), and every card says why.
//!
//! Nothing here changes the archive. A proposal is only shown; the user says «так» (all, or the photos he
//! leaves ticked), «ні», or takes photos out, and only then is anything written (the rule of 2026-12-12:
//! «користувача вважаємо розумнішим за алгоритм»).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{Local, NaiveDate, TimeZone};
use serde_json::{json, Value};

use crate::cues::{Cues, Role};

/// Seconds around a named day still counted as that day (a party runs past midnight, clocks drift).
pub const DAY_SLACK: f64 = 6.0 * 3600.0;
/// Photos this close in time to an older event are "the same time".
pub const SAME_TIME: f64 = 12.0 * 3600.0;
/// Photos this close in time to an older event are "near it".
pub const NEAR_TIME: f64 = 3.0 * 86400.0;
/// Photos dated further than this from an event are never offered to it.
pub const FAR_TIME: f64 = 30.0 * 86400.0;
/// Kilometres within which two places count as one.
pub const SAME_PLACE_KM: f64 = 2.0;
/// The least score of a proposal to join an older event.
pub const JOIN_MIN: f64 = 0.7;

/// A file as the proposals see it.
#[derive(Debug, Clone, Default)]
pub struct Photo {
    pub id: String,
    /// Seconds since the epoch, read in local time (as [`skrynia_graphs::facts::timestamp`] reads them).
    pub t: Option<f64>,
    pub gps: Option<(f64, f64)>,
    /// The labels that are really on the file (applied memberships and the user's statements).
    pub labels: BTreeSet<String>,
}

/// An event the archive already knows: an event label with its files, or an outing the graphs found
/// among older files that no event label holds yet.
#[derive(Debug, Clone, Default)]
pub struct Known {
    pub key: String,
    pub label: Option<String>,
    pub name: Option<String>,
    pub files: Vec<Photo>,
}

impl Known {
    fn span(&self) -> Option<(f64, f64)> {
        span(self.files.iter())
    }
}

/// What a proposal offers.
#[derive(Debug, Clone, PartialEq)]
pub enum Offer {
    /// These photos look like one event (a new one: the user names it on «так»).
    Together { told: bool },
    /// These photos fit an event the archive knows.
    Join {
        key: String,
        label: Option<String>,
        name: Option<String>,
        files: usize,
        from: Option<f64>,
        to: Option<f64>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// Stable while the same photos are proposed for the same thing (a «ні» is remembered by it).
    pub key: String,
    pub offer: Offer,
    pub files: Vec<String>,
    /// Why, in plain words, strongest first.
    pub why: Vec<String>,
    pub score: f64,
    /// A name for the event the story suggests (an event it named), for the user to keep or change.
    pub name: Option<String>,
}

impl Proposal {
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "key": self.key, "files": self.files, "why": self.why, "score": (self.score * 100.0).round() / 100.0,
            "name": self.name,
        });
        match &self.offer {
            Offer::Together { told } => {
                v["kind"] = json!("together");
                v["told"] = json!(told);
            }
            Offer::Join {
                key,
                label,
                name,
                files,
                from,
                to,
            } => {
                v["kind"] = json!("join");
                v["event"] = json!({"key": key, "label": label, "name": name, "files": files,
                                    "from": from.map(day_text), "to": to.map(day_text)});
            }
        }
        v
    }
}

/// What the proposals are made from.
pub struct Input<'a> {
    pub batch: &'a [Photo],
    /// The batch's outings as the graphs found them (file ids).
    pub groups: &'a [Vec<String>],
    pub known: &'a [Known],
    pub cues: &'a Cues,
    /// Where a place label lies (the middle of its files with coordinates).
    pub places: &'a HashMap<String, (f64, f64)>,
    /// Proposals the user said «ні» to.
    pub declined: &'a BTreeSet<String>,
}

fn span<'a>(photos: impl Iterator<Item = &'a Photo>) -> Option<(f64, f64)> {
    photos.filter_map(|p| p.t).fold(None, |acc, t| match acc {
        None => Some((t, t)),
        Some((a, b)) => Some((a.min(t), b.max(t))),
    })
}

/// The local midnight a day starts at, in seconds.
pub fn day_start(d: NaiveDate) -> f64 {
    let naive = d.and_hms_opt(0, 0, 0).unwrap();
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.timestamp() as f64)
        .unwrap_or_else(|| naive.and_utc().timestamp() as f64)
}

fn day_text(t: f64) -> String {
    Local
        .timestamp_opt(t as i64, 0)
        .single()
        .map(|d| d.format("%d.%m.%Y").to_string())
        .unwrap_or_default()
}

fn km(p: (f64, f64), q: (f64, f64)) -> f64 {
    let r = 6371.0;
    let (la1, lo1, la2, lo2) = (
        p.0.to_radians(),
        p.1.to_radians(),
        q.0.to_radians(),
        q.1.to_radians(),
    );
    let a = ((la2 - la1) / 2.0).sin().powi(2)
        + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().asin()
}

fn middle<'a>(photos: impl Iterator<Item = &'a Photo>) -> Option<(f64, f64)> {
    let pts: Vec<(f64, f64)> = photos.filter_map(|p| p.gps).collect();
    if pts.is_empty() {
        return None;
    }
    let n = pts.len() as f64;
    Some((
        pts.iter().map(|p| p.0).sum::<f64>() / n,
        pts.iter().map(|p| p.1).sum::<f64>() / n,
    ))
}

/// A short stable fingerprint (FNV-1a) for keys.
fn fnv(parts: &[&str]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for b in p.bytes().chain([0u8]) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    format!("{h:016x}")
}

/// «фото» does not change with the number; kept as a function so the cards read naturally if a word that
/// does is ever used.
fn photos_word(_n: usize) -> &'static str {
    "фото"
}

/// How well a set of photos fits the story, with the reasons.
struct Fit {
    score: f64,
    why: Vec<String>,
    /// The kinds of evidence the story has (dates, labels, places) — the score is their mean.
    kinds: usize,
}

fn in_days(t: f64, cues: &Cues) -> Option<&str> {
    cues.days.iter().find_map(|s| {
        let from = day_start(s.from) - DAY_SLACK;
        let to = day_start(s.to.succ_opt().unwrap_or(s.to)) + DAY_SLACK;
        (t >= from && t <= to).then_some(s.heard.as_str())
    })
}

fn fit(photos: &[&Photo], cues: &Cues, places: &HashMap<String, (f64, f64)>) -> Fit {
    let mut parts = Vec::new();
    let mut why = Vec::new();
    // days
    if !cues.days.is_empty() {
        let dated: Vec<&&Photo> = photos.iter().filter(|p| p.t.is_some()).collect();
        if !dated.is_empty() {
            let mut heard = BTreeMap::new();
            for p in &dated {
                if let Some(h) = in_days(p.t.unwrap(), cues) {
                    *heard.entry(h.to_string()).or_insert(0usize) += 1;
                }
            }
            let inside: usize = heard.values().sum();
            parts.push(inside as f64 / dated.len() as f64);
            if inside > 0 {
                let said: Vec<String> = heard.keys().map(|h| format!("«{h}»")).collect();
                why.push(format!(
                    "{inside} з {} {} знято {}, як ти сказав",
                    dated.len(),
                    photos_word(dated.len()),
                    said.join(" і ")
                ));
            }
        }
    }
    // labels named (people, places, the rest) that are on these photos
    let named: Vec<_> = cues
        .labels()
        .filter(|(_, _, role, _)| *role != Role::Event)
        .collect();
    if !named.is_empty() {
        let mut total = 0.0;
        for (id, name, role, n) in &named {
            let on = photos.iter().filter(|p| p.labels.contains(*id)).count();
            let near = match (role, places.get(*id)) {
                (Role::Place, Some(at)) => photos
                    .iter()
                    .filter(|p| {
                        !p.labels.contains(*id)
                            && p.gps.is_some_and(|g| km(g, *at) <= SAME_PLACE_KM)
                    })
                    .count(),
                _ => 0,
            };
            let share = ((on + near) as f64 / photos.len().max(1) as f64).min(1.0);
            total += if n.loose { share * 0.7 } else { share };
            if on > 0 {
                why.push(match role {
                    Role::Person => format!("на {on} {} є {name}", photos_word(on)),
                    Role::Place => format!("{on} {} позначено місцем «{name}»", photos_word(on)),
                    _ => format!("{on} {} мають мітку «{name}»", photos_word(on)),
                });
            }
            if near > 0 {
                why.push(format!(
                    "{near} {} знято поруч із місцем «{name}»",
                    photos_word(near)
                ));
            }
        }
        parts.push(total / named.len() as f64);
    }
    let kinds = parts.len();
    let score = if kinds == 0 {
        0.0
    } else {
        parts.iter().sum::<f64>() / kinds as f64
    };
    Fit { score, why, kinds }
}

fn told_name(cues: &Cues) -> Option<String> {
    cues.labels()
        .find(|(_, _, role, _)| *role == Role::Event)
        .map(|(_, name, _, _)| name.to_string())
}

/// How well a set of batch photos fits a known event; `None` when nothing ties them.
fn join_fit(photos: &[&Photo], k: &Known, cues: &Cues) -> Option<(f64, Vec<String>)> {
    let name = k.name.clone().unwrap_or_else(|| "подія".into());
    let mut score = 0.0;
    let mut why = Vec::new();
    let mut tied = false;
    let ks = k.span();
    // photos dated far from the event are not of it, whatever is said (a wrong camera clock is for the
    // user to see, not for the archive to guess)
    if let (Some((a0, a1)), Some((b0, b1))) = (span(photos.iter().copied()), ks) {
        if (a0 - b1).max(b0 - a1) > FAR_TIME {
            return None;
        }
    }
    // the story names this event (a little less than the photos' own time: a story may cover two events)
    if let Some(label) = &k.label {
        if let Some((_, _, _, n)) = cues.labels().find(|(id, _, _, _)| id == label) {
            score += if n.loose { 0.7 } else { 0.9 };
            why.push(format!("ти назвав подію «{name}»"));
            tied = true;
        }
    }
    // the photos' own time
    if let (Some((a0, a1)), Some((b0, b1))) = (span(photos.iter().copied()), ks) {
        let gap = (a0 - b1).max(b0 - a1).max(0.0);
        if gap <= SAME_TIME {
            score += 1.0;
            why.push(format!("знято в той самий час, що й «{name}»"));
            tied = true;
        } else if gap <= NEAR_TIME {
            score += 0.4;
            why.push(format!("знято за кілька днів від «{name}»"));
            tied = true;
        }
    }
    // the days the story names
    if let Some((b0, b1)) = ks {
        if let Some(s) = cues.days.iter().find(|s| {
            let from = day_start(s.from) - DAY_SLACK;
            let to = day_start(s.to.succ_opt().unwrap_or(s.to)) + DAY_SLACK;
            b0 <= to && b1 >= from
        }) {
            score += if s.day { 0.8 } else { 0.4 };
            why.push(format!("«{name}» було «{}», як ти сказав", s.heard));
            tied = true;
        }
    }
    if !tied {
        return None;
    }
    // people the story names who are on that event's photos
    for (id, pname, role, _) in cues.labels() {
        if role == Role::Event {
            continue;
        }
        if k.files.iter().any(|p| p.labels.contains(id)) {
            score += 0.3;
            why.push(match role {
                Role::Person => format!("на фото «{name}» теж є {pname}"),
                _ => format!("«{name}» теж має мітку «{pname}»"),
            });
        }
    }
    // the same place by coordinates
    if let (Some(a), Some(b)) = (middle(photos.iter().copied()), middle(k.files.iter())) {
        if km(a, b) <= SAME_PLACE_KM {
            score += 0.3;
            why.push(format!("знято там само, де «{name}»"));
        }
    }
    Some((score, why))
}

/// The proposals of a story, the most likely first.
pub fn proposals(input: &Input) -> Vec<Proposal> {
    let by_id: HashMap<&str, &Photo> = input.batch.iter().map(|p| (p.id.as_str(), p)).collect();
    let cues = input.cues;
    let event_name = told_name(cues);
    let mut out: Vec<Proposal> = Vec::new();

    // the batch's groups as the graphs found them
    let groups: Vec<Vec<&Photo>> = input
        .groups
        .iter()
        .map(|g| {
            g.iter()
                .filter_map(|id| by_id.get(id.as_str()).copied())
                .collect::<Vec<_>>()
        })
        .filter(|g| g.len() > 1)
        .collect();

    // the photos the story is about: those of the named days; with no day named, the groups the named
    // labels fit
    let told: Vec<&Photo> = if !cues.days.is_empty() {
        input
            .batch
            .iter()
            .filter(|p| p.t.is_some_and(|t| in_days(t, cues).is_some()))
            .collect()
    } else if cues.labels().any(|(_, _, r, _)| r != Role::Event) {
        groups
            .iter()
            .filter(|g| fit(g, cues, input.places).score > 0.0)
            .flatten()
            .copied()
            .collect()
    } else {
        Vec::new()
    };
    let same_as_group = |set: &[&Photo]| {
        let ids: BTreeSet<&str> = set.iter().map(|p| p.id.as_str()).collect();
        groups
            .iter()
            .any(|g| g.iter().map(|p| p.id.as_str()).collect::<BTreeSet<_>>() == ids)
    };
    let together = |set: &[&Photo], told: bool, out: &mut Vec<Proposal>| {
        let mut ids: Vec<String> = set.iter().map(|p| p.id.clone()).collect();
        ids.sort();
        let f = fit(set, cues, input.places);
        let mut why = f.why;
        if told {
            why.insert(0, "ти розповідав саме про ці фото".into());
        } else {
            why.push("за часом, місцем і виглядом вони схожі на одну подію".into());
        }
        let key = format!(
            "together:{}",
            fnv(&ids.iter().map(String::as_str).collect::<Vec<_>>())
        );
        out.push(Proposal {
            key,
            offer: Offer::Together { told },
            files: ids,
            why,
            score: if told { 1.0 + f.score } else { f.score },
            name: if told || f.kinds > 0 && f.score > 0.0 {
                event_name.clone()
            } else {
                None
            },
        });
    };
    if told.len() > 1 {
        together(&told, true, &mut out);
    }
    for g in &groups {
        if told.len() > 1
            && same_as_group(&told)
            && g.iter().map(|p| &p.id).collect::<BTreeSet<_>>()
                == told.iter().map(|p| &p.id).collect::<BTreeSet<_>>()
        {
            continue;
        }
        together(g, false, &mut out);
    }

    // older events: each set of batch photos to the event it fits best, then one card per event
    let undated: Vec<&Photo> = input.batch.iter().filter(|p| p.t.is_none()).collect();
    let mut sets: Vec<&[&Photo]> = groups.iter().map(Vec::as_slice).collect();
    if told.len() > 1 && !same_as_group(&told) {
        sets.push(&told);
    }
    if !undated.is_empty() {
        sets.push(&undated);
    }
    // a batch of one photo, or photos the graphs left alone, are still worth a look against old events
    let grouped: BTreeSet<&str> = groups.iter().flatten().map(|p| p.id.as_str()).collect();
    let alone: Vec<&Photo> = input
        .batch
        .iter()
        .filter(|p| p.t.is_some() && !grouped.contains(p.id.as_str()))
        .collect();
    let alone_sets: Vec<Vec<&Photo>> = alone.iter().map(|p| vec![*p]).collect();
    for s in &alone_sets {
        sets.push(s);
    }
    let mut by_event: BTreeMap<usize, (f64, Vec<String>, BTreeSet<String>)> = BTreeMap::new();
    for set in sets {
        let best = input
            .known
            .iter()
            .enumerate()
            .filter_map(|(i, k)| join_fit(set, k, cues).map(|(s, w)| (i, s, w)))
            .filter(|(_, s, _)| *s >= JOIN_MIN)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, s, w)) = best {
            let e = by_event
                .entry(i)
                .or_insert((0.0, Vec::new(), BTreeSet::new()));
            e.0 = e.0.max(s);
            for r in w {
                if !e.1.contains(&r) {
                    e.1.push(r);
                }
            }
            e.2.extend(set.iter().map(|p| p.id.clone()));
        }
    }
    for (i, (score, why, files)) in by_event {
        let k = &input.known[i];
        // photos already in that event are not offered again
        let have: BTreeSet<&str> = k.files.iter().map(|p| p.id.as_str()).collect();
        let files: Vec<String> = files
            .into_iter()
            .filter(|f| !have.contains(f.as_str()))
            .collect();
        if files.is_empty() {
            continue;
        }
        let (from, to) = match k.span() {
            Some((a, b)) => (Some(a), Some(b)),
            None => (None, None),
        };
        let ids: Vec<&str> = files.iter().map(String::as_str).collect();
        out.push(Proposal {
            key: format!("join:{}:{}", k.key, fnv(&ids)),
            offer: Offer::Join {
                key: k.key.clone(),
                label: k.label.clone(),
                name: k.name.clone(),
                files: k.files.len(),
                from,
                to,
            },
            files,
            why,
            score: score + 0.5,
            name: k.name.clone().or_else(|| event_name.clone()),
        });
    }
    out.retain(|p| !input.declined.contains(&p.key));
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.files.len().cmp(&a.files.len()))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cues::Named;
    use crate::dates::Span;

    fn at(d: NaiveDate, hour: f64) -> f64 {
        day_start(d) + hour * 3600.0
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn photo(id: &str, t: Option<f64>, labels: &[&str]) -> Photo {
        Photo {
            id: id.into(),
            t,
            gps: None,
            labels: labels.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn named(id: &str, name: &str, role: Role) -> Named {
        Named {
            labels: vec![id.into()],
            names: vec![name.into()],
            role,
            heard: name.to_lowercase(),
            loose: false,
        }
    }

    /// A batch of two days: a walk on the 5th (with Andrii) and a dinner on the 6th.
    fn batch() -> (Vec<Photo>, Vec<Vec<String>>) {
        let d5 = day(2026, 12, 5);
        let d6 = day(2026, 12, 6);
        let mut b = Vec::new();
        for i in 0..4 {
            b.push(photo(
                &format!("w{i}"),
                Some(at(d5, 11.0 + i as f64 * 0.2)),
                if i < 2 { &["andrii"] } else { &[] },
            ));
        }
        for i in 0..3 {
            b.push(photo(
                &format!("d{i}"),
                Some(at(d6, 19.0 + i as f64 * 0.1)),
                &[],
            ));
        }
        b.push(photo("scan", None, &[]));
        let groups = vec![
            vec!["w0".into(), "w1".into(), "w2".into(), "w3".into()],
            vec!["d0".into(), "d1".into(), "d2".into()],
        ];
        (b, groups)
    }

    #[test]
    fn the_day_said_picks_the_photos() {
        let (b, groups) = batch();
        let cues = Cues {
            days: vec![Span {
                from: day(2026, 12, 5),
                to: day(2026, 12, 5),
                heard: "5 грудня".into(),
                day: true,
            }],
            named: vec![named("andrii", "Андрій", Role::Person)],
        };
        let places = HashMap::new();
        let declined = BTreeSet::new();
        let p = proposals(&Input {
            batch: &b,
            groups: &groups,
            known: &[],
            cues: &cues,
            places: &places,
            declined: &declined,
        });
        // the walk is what he told about: one card for it (the same as the graphs' group), first
        assert_eq!(p[0].offer, Offer::Together { told: true });
        assert_eq!(p[0].files, vec!["w0", "w1", "w2", "w3"]);
        assert!(
            p[0].why.iter().any(|w| w.contains("«5 грудня»")),
            "{:?}",
            p[0].why
        );
        assert!(
            p[0].why.iter().any(|w| w.contains("Андрій")),
            "{:?}",
            p[0].why
        );
        // the dinner is still offered, lower, as the graphs' own group
        assert_eq!(p[1].offer, Offer::Together { told: false });
        assert_eq!(p[1].files, vec!["d0", "d1", "d2"]);
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn photos_join_an_older_event_by_time_by_name_or_by_the_day_said() {
        let (b, groups) = batch();
        let d5 = day(2026, 12, 5);
        // an older event on the same afternoon, labelled; another one long ago that the story names
        let walk = Known {
            key: "label:walk".into(),
            label: Some("walk".into()),
            name: Some("Прогулянка в парку".into()),
            files: (0..5)
                .map(|i| {
                    photo(
                        &format!("old{i}"),
                        Some(at(d5, 12.0 + i as f64 * 0.1)),
                        &["andrii"],
                    )
                })
                .collect(),
        };
        let wedding = Known {
            key: "label:wedding".into(),
            label: Some("wedding".into()),
            name: Some("Весілля Олі".into()),
            files: vec![photo("ow", Some(at(day(2019, 8, 17), 15.0)), &[])],
        };
        let cues = Cues {
            days: vec![],
            named: vec![named("wedding", "Весілля Олі", Role::Event)],
        };
        let places = HashMap::new();
        let declined = BTreeSet::new();
        let known = [walk, wedding];
        let p = proposals(&Input {
            batch: &b,
            groups: &groups,
            known: &known,
            cues: &cues,
            places: &places,
            declined: &declined,
        });
        let joins: Vec<&Proposal> = p
            .iter()
            .filter(|p| matches!(p.offer, Offer::Join { .. }))
            .collect();
        // the walk photos fit the walk by their time
        let walk = joins
            .iter()
            .find(|p| matches!(&p.offer, Offer::Join { key, .. } if key == "label:walk"))
            .unwrap();
        assert_eq!(walk.files, vec!["w0", "w1", "w2", "w3"]);
        assert!(walk.why[0].contains("той самий час"));
        // the scan has no date: only the name said ties it to the wedding
        let wedding = joins
            .iter()
            .find(|p| matches!(&p.offer, Offer::Join { key, .. } if key == "label:wedding"))
            .unwrap();
        assert!(wedding.files.contains(&"scan".to_string()));
        assert!(wedding.why[0].contains("ти назвав подію"));
    }

    #[test]
    fn a_no_is_remembered_and_nothing_is_said_without_a_reason() {
        let (b, groups) = batch();
        let cues = Cues::default();
        let places = HashMap::new();
        let none = BTreeSet::new();
        let input = Input {
            batch: &b,
            groups: &groups,
            known: &[],
            cues: &cues,
            places: &places,
            declined: &none,
        };
        let p = proposals(&input);
        // no cues: the graphs' groups, each with its reason
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|p| !p.why.is_empty()));
        let declined: BTreeSet<String> = [p[0].key.clone()].into();
        let p2 = proposals(&Input {
            declined: &declined,
            ..input
        });
        assert_eq!(p2.len(), 1);
        assert_ne!(p2[0].key, p[0].key);
        // an old event nothing ties to the batch is never offered
        let far = Known {
            key: "label:x".into(),
            label: Some("x".into()),
            name: Some("Х".into()),
            files: vec![photo("o", Some(at(day(2010, 1, 1), 10.0)), &[])],
        };
        let declined = BTreeSet::new();
        let known = [far];
        let p = proposals(&Input {
            batch: &b,
            groups: &groups,
            known: &known,
            cues: &cues,
            places: &places,
            declined: &declined,
        });
        assert!(p.iter().all(|p| matches!(p.offer, Offer::Together { .. })));
    }
}
