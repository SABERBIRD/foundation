//! What the archive learns from the user's answers about near-duplicates.
//!
//! The groups themselves come from [`crate::dups`]; this decides how sure the archive is that two files
//! of a group really are copies of one picture. Each pair gets a few plain features (how alike they
//! look, seconds between the shots, the same camera, how close the sizes are, whether one was edited)
//! and a logistic regression turns them into a probability. Its weights start as hand-set defaults that
//! keep every group the detector finds; after enough answers they are trained on this user's answers
//! alone: «Зберегти дублікати» and putting a file of a group in the bin say "copies", «Це не дублікати»
//! says "different". Only groups the model is sure enough about are shown, the surest first.
//!
//! His answers are kept with his other answers (`user_answers`, docs/layers.md); the weights learned from them
//! are the archive's own and can be learned again. Nothing here deletes, merges or moves a file.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_store::{answers, Result};

/// How many features a pair has.
pub const N: usize = 6;
/// What each feature is, in the order of [`features`].
pub const NAMES: [&str; N] = [
    "схожість",
    "секунди між кадрами",
    "та сама камера",
    "розмір файлів",
    "розміри в пікселях",
    "сліди редагування",
];
/// The weights before any training: the bias first, then one per feature. With these every pair the
/// detector links scores well above [`THRESHOLD`], so nothing is hidden until the user has answered.
pub const DEFAULT: [f64; N + 1] = [-6.0, 8.0, -3.0, 1.0, 0.5, 0.5, -0.5];
/// Groups whose score is below this are not proposed.
pub const THRESHOLD: f64 = 0.5;
/// Answers (decisions about a group) before the trained weights replace the defaults.
pub const MIN_ANSWERS: usize = 20;
/// The most pairs one answer adds (a long burst would otherwise outweigh everything else).
pub const PAIRS_PER_ANSWER: usize = 66;
/// The most examples kept; the oldest go first.
pub const MAX_EXAMPLES: usize = 5000;
/// How strongly training keeps the weights near the defaults.
const PRIOR: f64 = 0.5;
/// An hour, in the scale of the time feature.
const TIME_SCALE: f64 = 3600.0;

/// What one file contributes to the features of a pair.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub dhash: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub size: Option<f64>,
    /// Seconds of the EXIF time of taking, when the time came from EXIF.
    pub taken: Option<f64>,
    pub camera: Option<String>,
    /// The program that last saved the picture (EXIF Software).
    pub software: Option<String>,
    pub vec: Option<Vec<f32>>,
}

fn number(v: &rusqlite::types::Value) -> Option<f64> {
    match v {
        rusqlite::types::Value::Integer(i) => Some(*i as f64),
        rusqlite::types::Value::Real(r) => Some(*r),
        _ => None,
    }
}

/// What the features need for each of `ids`. Files in the bin are read too (an answer can be about one).
pub fn infos(con: &Connection, ids: &[String]) -> Result<HashMap<String, Info>> {
    let clip = if std::env::var("SKRYNIA_FAKE_CLIP").as_deref() == Ok("1") {
        "clip:fake"
    } else {
        crate::dups::CLIP_MODEL
    };
    let mut file = con.prepare(
        "SELECT dhash, width, height, size, taken_at, date_source, json_extract(extra,'$.camera')
         FROM files WHERE id=?",
    )?;
    let mut soft = con.prepare(
        "SELECT json_extract(data,'$.software') FROM results WHERE file_id=? AND step='image' LIMIT 1",
    )?;
    let mut emb = con.prepare("SELECT vec FROM embeddings WHERE file_id=? AND model=?")?;
    let mut out = HashMap::new();
    for id in ids {
        if out.contains_key(id) {
            continue;
        }
        let row = file
            .query_row([id], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    number(&r.get(1)?),
                    number(&r.get(2)?),
                    number(&r.get(3)?),
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .optional()?;
        let Some((dhash, width, height, size, taken, source, camera)) = row else {
            continue;
        };
        let taken = taken
            .filter(|_| source.as_deref() == Some("exif"))
            .and_then(|t| {
                let t: String = t.chars().take(19).collect();
                chrono::NaiveDateTime::parse_from_str(&t, "%Y-%m-%dT%H:%M:%S").ok()
            })
            .map(|d| crate::pytime::naive_timestamp(&d));
        let software = soft
            .query_row([id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let vec = emb
            .query_row(rusqlite::params![id, clip], |r| r.get::<_, Vec<u8>>(0))
            .optional()?
            .filter(|b| !b.is_empty() && b.len() % 4 == 0)
            .map(|b| {
                b.chunks_exact(4)
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect()
            });
        out.insert(
            id.clone(),
            Info {
                dhash,
                width,
                height,
                size,
                taken,
                camera: camera.filter(|c| !c.is_empty()),
                software,
                vec,
            },
        );
    }
    Ok(out)
}

fn ratio(a: Option<f64>, b: Option<f64>) -> f64 {
    match (a, b) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => a.min(b) / a.max(b),
        _ => 0.5,
    }
}

/// The features of a pair, each from 0 to 1. Unknown values sit in the middle (or at "no difference"
/// for the time: a copy saved again often loses its EXIF).
pub fn features(a: &Info, b: &Info) -> [f64; N] {
    let look = match (&a.vec, &b.vec) {
        (Some(x), Some(y)) if x.len() == y.len() => x
            .iter()
            .zip(y)
            .map(|(p, q)| f64::from(*p) * f64::from(*q))
            .sum::<f64>()
            .clamp(0.0, 1.0),
        _ => match (a.dhash.as_deref(), b.dhash.as_deref()) {
            (Some(x), Some(y)) => crate::dups::hamming(x, y)
                .map(|d| 1.0 - f64::from(d) / 64.0)
                .unwrap_or(0.5),
            _ => 0.5,
        },
    };
    let apart = match (a.taken, b.taken) {
        (Some(x), Some(y)) => ((x - y).abs().ln_1p() / TIME_SCALE.ln_1p()).min(1.0),
        _ => 0.0,
    };
    let camera = match (&a.camera, &b.camera) {
        (Some(x), Some(y)) => f64::from(u8::from(x == y)),
        _ => 0.5,
    };
    let area = |i: &Info| match (i.width, i.height) {
        (Some(w), Some(h)) => Some(w * h),
        _ => None,
    };
    let edited = f64::from(u8::from(a.software != b.software));
    [
        look,
        apart,
        camera,
        ratio(a.size, b.size),
        ratio(area(a), area(b)),
        edited,
    ]
}

/// One answer about one pair: `y` is 1 for copies, 0 for different files.
#[derive(Debug, Clone, PartialEq)]
pub struct Example {
    pub a: String,
    pub b: String,
    pub y: f64,
    pub x: [f64; N],
    /// Which answer it came from: the pairs of one answer weigh together as much as one pair.
    pub answer: u64,
}

/// The answers and the trained weights.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub examples: Vec<Example>,
    pub trained: Option<[f64; N + 1]>,
    pub next_answer: u64,
}

fn sigmoid(z: f64) -> f64 {
    1.0 / (1.0 + (-z).exp())
}

fn logit(w: &[f64; N + 1], x: &[f64; N]) -> f64 {
    w[0] + w[1..].iter().zip(x).map(|(a, b)| a * b).sum::<f64>()
}

/// The `meta` row of the learned weights.
const WEIGHTS: &str = "dups_weights";
/// The `meta` row that says the file of the older versions was read ([`take_file`]).
const TAKEN: &str = "dups_file_taken";

/// What an example is about: its two files in a fixed order.
pub fn about(a: &str, b: &str) -> String {
    if a <= b {
        format!("{a}|{b}")
    } else {
        format!("{b}|{a}")
    }
}

impl Example {
    /// An example out of its row of answers.
    pub fn from_row(about: &str, v: &Value) -> Option<Example> {
        let (a, b) = about.split_once('|')?;
        let x: Vec<f64> = v["x"].as_array()?.iter().filter_map(Value::as_f64).collect();
        Some(Example {
            a: a.to_owned(),
            b: b.to_owned(),
            y: v["y"].as_f64()?,
            x: x.try_into().ok()?,
            answer: v["answer"].as_u64().unwrap_or(0),
        })
    }

    pub fn to_row(&self) -> (String, Value) {
        (about(&self.a, &self.b), json!({"y": self.y, "x": self.x, "answer": self.answer}))
    }
}

impl Model {
    /// The model of an archive: his newest answers and the weights learned from them.
    pub fn load(con: &Connection) -> Result<Model> {
        let mut all = answers::all(con, answers::COPY_EXAMPLES)?;
        let next = all.iter().filter_map(|(_, v)| v["answer"].as_u64()).max().map_or(0, |n| n.saturating_add(1));
        all.drain(..all.len().saturating_sub(MAX_EXAMPLES));
        let mut m = Model {
            examples: all.iter().filter_map(|(id, v)| Example::from_row(id, v)).collect(),
            trained: None,
            next_answer: next,
        };
        let weights: Option<String> = con
            .query_row("SELECT value FROM meta WHERE key=?", [WEIGHTS], |r| r.get(0))
            .optional()?;
        m.trained = weights
            .and_then(|t| serde_json::from_str::<Vec<f64>>(&t).ok())
            .and_then(|w| w.try_into().ok());
        if m.trained.is_none() {
            m.retrain();
        }
        Ok(m)
    }

    /// Write his answers that changed, and the weights. Runs inside a write.
    pub fn save(&self, con: &Connection) -> Result<()> {
        let now: HashSet<String> = self.examples.iter().map(|e| about(&e.a, &e.b)).collect();
        let mut old = answers::all(con, answers::COPY_EXAMPLES)?;
        // older ones than are learned from stay as they are
        old.drain(..old.len().saturating_sub(MAX_EXAMPLES));
        for (id, _) in old {
            if !now.contains(&id) {
                answers::take_back(con, answers::COPY_EXAMPLES, &id)?;
            }
        }
        for e in &self.examples {
            let (id, v) = e.to_row();
            answers::say(con, answers::COPY_EXAMPLES, &id, &v)?;
        }
        match self.trained {
            Some(w) => con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)", params![WEIGHTS, json!(w).to_string()])?,
            None => con.execute("DELETE FROM meta WHERE key=?", [WEIGHTS])?,
        };
        Ok(())
    }

    /// Learn again from the answers as they are now (answers given on another device).
    pub fn learn_again(con: &Connection) -> Result<()> {
        con.execute("DELETE FROM meta WHERE key=?", [WEIGHTS])?;
        Model::load(con)?.save(con)
    }

    /// How many answers the examples come from.
    pub fn answers(&self) -> usize {
        self.examples
            .iter()
            .map(|e| e.answer)
            .collect::<HashSet<_>>()
            .len()
    }

    /// The weights in use: the trained ones once there are enough answers, the defaults before.
    pub fn weights(&self) -> [f64; N + 1] {
        match self.trained {
            Some(w) if self.answers() >= MIN_ANSWERS => w,
            _ => DEFAULT,
        }
    }

    /// How sure the archive is that a pair with these features is two copies of one picture.
    pub fn prob(&self, x: &[f64; N]) -> f64 {
        sigmoid(logit(&self.weights(), x))
    }

    /// Remember one answer about these pairs (`y` 1: copies, 0: different) and train again. A newer
    /// answer about the same pair replaces the older one.
    pub fn answer(&mut self, pairs: &[(String, String, [f64; N])], y: f64) {
        if pairs.is_empty() {
            return;
        }
        let id = self.next_answer;
        self.next_answer += 1;
        let key = |a: &str, b: &str| {
            if a < b {
                (a.to_owned(), b.to_owned())
            } else {
                (b.to_owned(), a.to_owned())
            }
        };
        let new: HashSet<(String, String)> = pairs.iter().map(|(a, b, _)| key(a, b)).collect();
        self.examples.retain(|e| !new.contains(&key(&e.a, &e.b)));
        for (a, b, x) in pairs.iter().take(PAIRS_PER_ANSWER) {
            let (a, b) = key(a, b);
            self.examples.push(Example {
                a,
                b,
                y,
                x: *x,
                answer: id,
            });
        }
        let over = self.examples.len().saturating_sub(MAX_EXAMPLES);
        self.examples.drain(..over);
        self.retrain();
    }

    /// Forget the answers about `file` (only those with this `y`, when given) and train again.
    pub fn forget(&mut self, file: &str, y: Option<f64>) -> bool {
        let before = self.examples.len();
        self.examples
            .retain(|e| !((e.a == file || e.b == file) && y.is_none_or(|y| e.y == y)));
        let changed = self.examples.len() != before;
        if changed {
            self.retrain();
        }
        changed
    }

    /// Logistic regression by gradient descent: each answer weighs as much as one pair, and the weights
    /// are pulled toward the defaults, so a few answers move them a little and many answers a lot.
    fn retrain(&mut self) {
        if self.examples.is_empty() {
            self.trained = None;
            return;
        }
        let mut per: HashMap<u64, f64> = HashMap::new();
        for e in &self.examples {
            *per.entry(e.answer).or_default() += 1.0;
        }
        let total: f64 = per.len() as f64;
        let mut w = DEFAULT;
        let rate = 2.0 / (total + PRIOR);
        for _ in 0..1500 {
            let mut g = [0.0; N + 1];
            for e in &self.examples {
                let c = 1.0 / per[&e.answer];
                let d = c * (sigmoid(logit(&w, &e.x)) - e.y);
                g[0] += d;
                for j in 0..N {
                    g[j + 1] += d * e.x[j];
                }
            }
            for j in 0..=N {
                g[j] += PRIOR * (w[j] - DEFAULT[j]);
                w[j] -= rate * g[j];
            }
        }
        self.trained = Some(w);
    }
}

/// The answers of an archive of an older version lie in a file of the space, `.skrynia/dups/learning.json`: they
/// are taken from it once, when the archive has none and the journal knows of none. The file stays.
pub fn take_file(con: &Connection, space: &Path) -> Result<()> {
    if con.query_row("SELECT 1 FROM meta WHERE key=?", [TAKEN], |_| Ok(())).optional()?.is_some() {
        return Ok(());
    }
    con.execute("INSERT INTO meta(key,value) VALUES(?,?)", [TAKEN, "1"])?;
    let journal: bool = con.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='log_state')",
        [],
        |r| r.get(0),
    )?;
    let known = !answers::all(con, answers::COPY_EXAMPLES)?.is_empty()
        || (journal
            && con.query_row("SELECT EXISTS(SELECT 1 FROM log_state WHERE kind='example' AND here=0)", [], |r| r.get(0))?);
    let file = std::fs::read_to_string(space.join(".skrynia").join("dups").join("learning.json"));
    let Some(v) = file.ok().filter(|_| !known).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Ok(());
    };
    for e in v["examples"].as_array().into_iter().flatten() {
        if let (Some(a), Some(b)) = (e["a"].as_str(), e["b"].as_str()) {
            let id = about(a, b);
            if let Some(e) = Example::from_row(&id, e) {
                answers::say(con, answers::COPY_EXAMPLES, &id, &e.to_row().1)?;
            }
        }
    }
    Model::learn_again(con)
}

/// The pairs of a group with their features (the first [`PAIRS_PER_ANSWER`]).
pub fn pairs(infos: &HashMap<String, Info>, ids: &[String]) -> Vec<(String, String, [f64; N])> {
    let mut out = Vec::new();
    for i in 0..ids.len() {
        for j in i + 1..ids.len() {
            if let (Some(a), Some(b)) = (infos.get(&ids[i]), infos.get(&ids[j])) {
                out.push((ids[i].clone(), ids[j].clone(), features(a, b)));
                if out.len() == PAIRS_PER_ANSWER {
                    return out;
                }
            }
        }
    }
    out
}

/// The pairs of `one` file with each of `others`.
pub fn pairs_with(
    infos: &HashMap<String, Info>,
    one: &str,
    others: &[String],
) -> Vec<(String, String, [f64; N])> {
    let Some(a) = infos.get(one) else {
        return Vec::new();
    };
    others
        .iter()
        .filter(|o| o.as_str() != one)
        .filter_map(|o| Some((one.to_owned(), o.clone(), features(a, infos.get(o)?))))
        .take(PAIRS_PER_ANSWER)
        .collect()
}

/// How sure the archive is about a whole group: every file needs one partner it is sure about, so the
/// score is the weakest of the files' best pairs. 1 for fewer than two known files.
pub fn group_score(model: &Model, infos: &HashMap<String, Info>, ids: &[String]) -> f64 {
    let known: Vec<&Info> = ids.iter().take(40).filter_map(|i| infos.get(i)).collect();
    if known.len() < 2 {
        return 1.0;
    }
    let mut worst: f64 = 1.0;
    for (i, a) in known.iter().enumerate() {
        let best = known
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, b)| model.prob(&features(a, b)))
            .fold(0.0, f64::max);
        worst = worst.min(best);
    }
    worst
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(look: &[f32], taken: f64, camera: &str, size: f64) -> Info {
        Info {
            width: Some(4000.0),
            height: Some(3000.0),
            size: Some(size),
            taken: Some(taken),
            camera: Some(camera.into()),
            vec: Some(look.to_vec()),
            ..Info::default()
        }
    }

    fn unit(a: f32) -> Vec<f32> {
        vec![a.cos(), a.sin()]
    }

    #[test]
    fn defaults_keep_what_the_detector_finds() {
        let m = Model::default();
        // a version saved again: almost the same look, no time
        let mut a = info(&unit(0.0), 0.0, "X", 3e6);
        let mut b = info(&unit(0.3), 0.0, "X", 1e6);
        a.taken = None;
        b.taken = None;
        assert!(m.prob(&features(&a, &b)) > 0.85);
        // a burst: one second apart, looks very alike
        let a = info(&unit(0.0), 100.0, "X", 3e6);
        let b = info(&unit(0.37), 101.0, "X", 3e6);
        assert!(m.prob(&features(&a, &b)) > 0.85);
    }

    #[test]
    fn answers_teach_the_model_after_enough_of_them() {
        let mut m = Model::default();
        let burst = || {
            let a = info(&unit(0.0), 100.0, "X", 3e6);
            let b = info(&unit(0.37), 101.5, "X", 3e6);
            features(&a, &b)
        };
        let copy = || {
            let a = info(&unit(0.0), 100.0, "X", 3e6);
            let b = info(&unit(0.15), 100.0, "X", 2e6);
            features(&a, &b)
        };
        let before = m.prob(&burst());
        for i in 0..12 {
            m.answer(&[(format!("b{i}"), format!("c{i}"), burst())], 0.0);
            m.answer(&[(format!("d{i}"), format!("e{i}"), copy())], 1.0);
        }
        assert!(m.answers() >= MIN_ANSWERS);
        assert!(m.prob(&burst()) < THRESHOLD, "{}", m.prob(&burst()));
        assert!(m.prob(&copy()) > THRESHOLD);
        assert!(before > THRESHOLD);
        // undoing forgets the answers about that file
        assert!(m.forget("b0", Some(0.0)));
        assert!(!m.examples.iter().any(|e| e.a == "b0"));
    }

    #[test]
    fn a_newer_answer_replaces_the_older_one_and_the_file_round_trips() {
        let mut m = Model::default();
        let x = [0.9, 0.0, 1.0, 1.0, 1.0, 0.0];
        m.answer(&[("a".into(), "b".into(), x)], 1.0);
        m.answer(&[("b".into(), "a".into(), x)], 0.0);
        assert_eq!(m.examples.len(), 1);
        assert_eq!(m.examples[0].y, 0.0);
        let dir = tempfile::tempdir().unwrap();
        let mut a = skrynia_store::Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
        a.write(|con| m.save(con)).unwrap();
        assert_eq!(Model::load(a.connection()).unwrap(), m);
        // the weights are only learned from the answers: without them the same come out
        a.write(|con| Ok(con.execute("DELETE FROM meta WHERE key=?", [WEIGHTS])?)).unwrap();
        assert_eq!(Model::load(a.connection()).unwrap(), m);
        // one forgotten leaves the archive too
        a.write(|con| {
            let mut m = Model::load(con)?;
            m.forget("a", None);
            m.save(con)
        })
        .unwrap();
        assert!(Model::load(a.connection()).unwrap().examples.is_empty());
    }

    #[test]
    fn the_file_of_an_older_version_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join(".skrynia/dups");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("learning.json"),
            r#"{"weights":null,"next_answer":2,"examples":[{"a":"b","b":"a","y":1.0,"x":[0.9,0,1,1,1,0],"answer":1}]}"#,
        )
        .unwrap();
        let mut a = skrynia_store::Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
        a.write(|con| take_file(con, dir.path())).unwrap();
        let mut m = Model::load(a.connection()).unwrap();
        assert_eq!((m.examples[0].a.as_str(), m.examples[0].y, m.next_answer), ("a", 1.0, 2));
        m.forget("a", None);
        a.write(|con| m.save(con)).unwrap();
        a.write(|con| take_file(con, dir.path())).unwrap();
        assert!(Model::load(a.connection()).unwrap().examples.is_empty(), "what he took back stays taken back");
    }
}
