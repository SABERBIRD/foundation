//! Quality check of the graphs on a made-up archive whose right answers are known.
//!
//! Run: `cargo run --release -p skrynia-graphs --example graphs_quality`
//!
//! Nothing here touches a real archive. The archive is built in memory: studio shoots of leather goods
//! (the same things shot again weeks apart, different things shot one after another on one day, a camera
//! dump with several shoots in one folder, one big import of a single bag over three days), phone photos
//! (four visits to one dacha, park walks, a party) and screenshots. The CLIP looks are simulated: each
//! picture's vector is a sum of shared parts (every photo, its category, the background or place, the
//! model, the thing, the shoot's light) and noise, weighted so that cosines land where real CLIP cosines
//! land (≈0.25–0.3 for unrelated pictures, ≈0.8 for one thing on two days, ≈0.9 inside one shoot).
//!
//! It prints: the learned weights and how often they hit ±99 on the map, how well the proposals match the
//! truth (pairwise precision and recall), whether more graphs help, and the same numbers for the fixes
//! tried on this branch.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use skrynia_graphs::facts::Field;
use skrynia_graphs::facts::{name_sequence, Facts};
use skrynia_graphs::fusion::{self, groups_with, learn, sessions, Levels, Model, Question};
use skrynia_graphs::graphs::{self, candidates, event_graphs, union, Graph, Pair};
use skrynia_graphs::labelcheck::{self, Ask};
use skrynia_graphs::series;
use skrynia_graphs::weigh;

// ------------------------------------------------------------------ randomness

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    fn int(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit().max(1e-12), self.unit());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    fn direction(&mut self, dim: usize) -> Vec<f64> {
        let v: Vec<f64> = (0..dim).map(|_| self.normal()).collect();
        let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        v.into_iter().map(|x| x / n).collect()
    }
}

const DIM: usize = 512;
/// 2026-01-01 00:00 UTC.
const T0: f64 = 1_767_225_600.0;
const DAY: f64 = 86_400.0;

// ------------------------------------------------------------------ the made-up archive

/// The right answers for one file.
#[derive(Clone, Debug)]
struct Truth {
    /// One shoot or outing, as the owner sees it (the 3-day import is one shoot).
    shoot: usize,
    /// The same shoot cut by calendar day.
    shoot_day: usize,
    /// Which thing the picture shows (product photos only).
    thing: Option<usize>,
    /// What a series would be about: a thing, or the dacha.
    series: Option<usize>,
    product: bool,
}

struct Builder {
    rng: Rng,
    facts: Vec<Facts>,
    truth: Vec<Truth>,
    parts: HashMap<String, Vec<f64>>,
    shoot: usize,
    canon_seq: i64,
    phone_seq: i64,
}

/// Squared weights of the look's parts (they add up to 1, so a cosine is the sum of the shared ones).
struct Mix {
    all: f64,
    category: f64,
    background: f64,
    model: f64,
    thing: f64,
    light: f64,
    noise: f64,
}

const STUDIO: Mix = Mix {
    all: 0.25,
    category: 0.15,
    background: 0.15,
    model: 0.10,
    thing: 0.15,
    light: 0.10,
    noise: 0.10,
};

const OUTDOOR: Mix = Mix {
    all: 0.25,
    category: 0.15,
    background: 0.15,
    model: 0.0,
    thing: 0.0,
    light: 0.12,
    noise: 0.33,
};

/// A number from a text, the same every run, without touching the archive's own random stream.
fn hashed(key: &str) -> f64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// What the camera wrote about how each picture was taken: set once per light (shoot and day), with a
/// little drift from frame to frame, as a person shooting one thing in one place does.
fn camera_settings(s: &Shoot, light: &str, k: usize) -> BTreeMap<String, Field> {
    let pick = |what: &str, items: &[f64]| {
        items[(hashed(&format!("{light}:{what}")) * items.len() as f64) as usize % items.len()]
    };
    let drift = |what: &str| 1.0 + 0.3 * (hashed(&format!("{light}:{what}:{k}")) - 0.5);
    let mut out = BTreeMap::new();
    let exposure = pick(
        "exp",
        &[
            1.0 / 30.0,
            1.0 / 60.0,
            1.0 / 125.0,
            1.0 / 250.0,
            1.0 / 500.0,
        ],
    ) * drift("exp");
    out.insert("exposure".into(), Field::Number(exposure));
    out.insert(
        "iso".into(),
        Field::Number(pick("iso", &[100.0, 200.0, 400.0, 800.0, 1600.0])),
    );
    let canon = s.camera.starts_with("Canon");
    out.insert(
        "aperture".into(),
        Field::Number(if canon {
            pick("f", &[2.8, 4.0, 5.6, 8.0])
        } else {
            1.6
        }),
    );
    out.insert(
        "focal".into(),
        Field::Number(if canon {
            pick("mm", &[24.0, 35.0, 50.0, 85.0])
        } else {
            5.1
        }),
    );
    let wb = if hashed(&format!("{light}:wb")) < 0.8 {
        "авто"
    } else {
        "ручний"
    };
    out.insert("white_balance".into(), Field::Name(wb.into()));
    out.insert(
        "flash".into(),
        Field::Name(
            if hashed(&format!("{light}:flash:{k}")) < 0.1 {
                "так"
            } else {
                "ні"
            }
            .into(),
        ),
    );
    if canon {
        let lens = if hashed(&format!("{light}:lens")) < 0.5 {
            "EF-S 18-135mm"
        } else {
            "EF 50mm f/1.8"
        };
        out.insert("lens".into(), Field::Name(lens.into()));
    }
    out
}

struct Shoot<'a> {
    camera: &'a str,
    ext: &'a str,
    size: (i64, i64),
    folder: String,
    arrival: i64,
    start: f64,
    frames: usize,
    minutes: f64,
    mix: &'a Mix,
    category: &'a str,
    background: String,
    model: Option<usize>,
    thing: Option<usize>,
    series: Option<usize>,
    colours: Vec<&'a str>,
    palette: Vec<&'a str>,
    gps: Option<(f64, f64)>,
    people: f64,
    day_split: Option<Vec<(f64, usize)>>,
}

impl Builder {
    fn part(&mut self, key: &str) -> Vec<f64> {
        if let Some(v) = self.parts.get(key) {
            return v.clone();
        }
        let v = self.rng.direction(DIM);
        self.parts.insert(key.to_string(), v.clone());
        v
    }

    fn hash(&mut self) -> u64 {
        self.rng.next()
    }

    fn flip(&mut self, h: u64, bits: u64) -> u64 {
        let mut h = h;
        for _ in 0..bits {
            h ^= 1 << self.rng.int(0, 63);
        }
        h
    }

    fn look(&mut self, s: &Shoot, light_key: &str) -> Vec<f32> {
        let mut v = vec![0.0f64; DIM];
        let noise = self.rng.direction(DIM);
        let jitter = self.rng.range(0.6, 1.4);
        let mut add = |part: &[f64], w2: f64| {
            for (a, b) in v.iter_mut().zip(part) {
                *a += w2.sqrt() * b;
            }
        };
        add(&self.part("all"), s.mix.all);
        add(
            &self.part(&format!("category:{}", s.category)),
            s.mix.category,
        );
        add(
            &self.part(&format!("background:{}", s.background)),
            s.mix.background,
        );
        if let Some(m) = s.model {
            add(&self.part(&format!("model:{m}")), s.mix.model);
        }
        if let Some(t) = s.thing {
            add(&self.part(&format!("thing:{t}")), s.mix.thing);
        }
        add(&self.part(&format!("light:{light_key}")), s.mix.light);
        add(&noise, s.mix.noise * jitter);
        let n = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        v.into_iter().map(|x| (x / n) as f32).collect()
    }

    fn add_shoot(&mut self, s: Shoot) -> Vec<usize> {
        let shoot = self.shoot;
        self.shoot += 1;
        let angles: Vec<u64> = (0..self.rng.int(3, 5)).map(|_| self.hash()).collect();
        let sharp_mean = self.rng.range(50.0, 400.0);
        let bright_mean = self.rng.range(0.3, 0.8);
        let mut made = Vec::new();
        let span = s.minutes * 60.0;
        let mut times: Vec<(f64, usize)> = Vec::new();
        match &s.day_split {
            Some(days) => {
                for (d, (offset, n)) in days.iter().enumerate() {
                    for k in 0..*n {
                        times.push((
                            s.start
                                + offset
                                + span * k as f64 / *n as f64
                                + self.rng.range(0.0, 30.0),
                            d,
                        ));
                    }
                }
            }
            None => {
                for k in 0..s.frames {
                    times.push((
                        s.start + span * k as f64 / s.frames as f64 + self.rng.range(0.0, 20.0),
                        0,
                    ));
                }
            }
        }
        for (k, (t, day)) in times.into_iter().enumerate() {
            let light_key = format!("{shoot}:{day}");
            let look = self.look(&s, &light_key);
            let angle = angles[k * angles.len() / (k + 1).max(1) % angles.len()];
            let angle = if self.rng.unit() < 0.5 {
                angle
            } else {
                angles[self.rng.int(0, angles.len() as u64 - 1) as usize]
            };
            let bits = self.rng.int(2, 10);
            let dhash = self.flip(angle, bits);
            let mut colours: BTreeMap<String, f64> = BTreeMap::new();
            for c in &s.colours {
                colours.insert(c.to_string(), 0.3);
            }
            if !s.palette.is_empty() {
                for _ in 0..self.rng.int(1, 3) {
                    let c = s.palette[self.rng.int(0, s.palette.len() as u64 - 1) as usize];
                    colours.insert(c.to_string(), 0.15);
                }
            }
            let (name, seq_counter) = if s.camera.starts_with("Canon") {
                self.canon_seq += 1;
                (
                    format!("IMG_{:04}.{}", self.canon_seq, s.ext.to_uppercase()),
                    0,
                )
            } else {
                self.phone_seq += 1;
                (
                    format!("IMG_{:04}.{}", self.phone_seq, s.ext.to_uppercase()),
                    1,
                )
            };
            let _ = seq_counter;
            let gps = s.gps.map(|(la, lo)| {
                (
                    la + self.rng.range(-0.0008, 0.0008),
                    lo + self.rng.range(-0.0008, 0.0008),
                )
            });
            let f = Facts {
                id: format!("f{:04}", self.facts.len()),
                size: Some(self.rng.int(2_000_000, 9_000_000) as i64),
                ext: s.ext.to_string(),
                kind: Some("image".into()),
                w: Some(s.size.0),
                h: Some(s.size.1),
                t: Some(t),
                t_src: Some("exif".into()),
                camera: Some(s.camera.to_string()),
                gps,
                paths: vec![format!("{}/{}", s.folder, name)],
                folders: vec![s.folder.clone()],
                names: vec![name.clone()],
                seqs: name_sequence(&name).into_iter().collect(),
                pixel: Some(format!("px{:016x}", self.rng.next())),
                dhash: Some(format!("{dhash:016x}")),
                colours,
                sharp: Some(sharp_mean * self.rng.range(0.8, 1.2)),
                contrast: Some(self.rng.range(0.2, 0.6)),
                brightness: Some(bright_mean + self.rng.range(-0.05, 0.05)),
                look: Some(look),
                kind_pic: Some("фото".into()),
                arrivals: [(s.arrival, s.folder.clone())].into_iter().collect(),
                people: Some(self.rng.unit() < s.people),
                shot: camera_settings(&s, &light_key, k),
                ..Facts::default()
            };
            made.push(self.facts.len());
            self.facts.push(f);
            self.truth.push(Truth {
                shoot,
                shoot_day: shoot * 10 + day,
                thing: s.thing,
                series: s.series,
                product: s.thing.is_some(),
            });
        }
        made
    }

    /// An edited copy of a picture (export from an editor): almost the same dHash, its own pixels.
    fn add_edit(&mut self, of: usize, folder: &str, exact: bool) {
        let mut f = self.facts[of].clone();
        let mut t = self.truth[of].clone();
        let h = u64::from_str_radix(f.dhash.as_ref().unwrap(), 16).unwrap();
        let bits = self.rng.int(0, 3);
        if !exact {
            f.dhash = Some(format!("{:016x}", self.flip(h, bits)));
            f.pixel = Some(format!("px{:016x}", self.rng.next()));
            f.ext = "jpg".into();
            f.w = Some(2048);
            f.h = Some(1365);
        }
        let name = format!("{}-edit.jpg", f.names[0].split('.').next().unwrap());
        f.id = format!("f{:04}", self.facts.len());
        f.paths = vec![format!("{folder}/{name}")];
        f.folders = vec![folder.to_string()];
        f.names = vec![name.clone()];
        f.seqs = name_sequence(&name).into_iter().collect();
        f.arrivals = [(90, folder.to_string())].into_iter().collect();
        if let Some(l) = &f.look {
            let v: Vec<f32> = l
                .iter()
                .map(|x| x + 0.002 * self.rng.normal() as f32)
                .collect();
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            f.look = Some(v.into_iter().map(|x| x / n).collect());
        }
        t.shoot = self.truth[of].shoot;
        self.facts.push(f);
        self.truth.push(t);
    }

    fn add_screenshots(&mut self, n: usize) {
        for k in 0..n {
            let shoot = self.shoot;
            self.shoot += 1;
            let app = self.rng.int(0, 4);
            let s = Shoot {
                camera: "",
                ext: "png",
                size: (1080, 2400),
                folder: "Screenshots".into(),
                arrival: 50,
                start: 0.0,
                frames: 1,
                minutes: 1.0,
                mix: &OUTDOOR,
                category: "screen",
                background: format!("app{app}"),
                model: None,
                thing: None,
                series: None,
                colours: vec!["білий", "чорний"],
                palette: vec!["синій", "сірий"],
                gps: None,
                people: 0.0,
                day_split: None,
            };
            let look = self.look(&s, &format!("ss{k}"));
            let t = T0 + self.rng.range(0.0, 300.0) * DAY;
            let name = format!("Screenshot_{k:03}.png");
            self.facts.push(Facts {
                id: format!("f{:04}", self.facts.len()),
                size: Some(300_000),
                ext: "png".into(),
                kind: Some("image".into()),
                w: Some(1080),
                h: Some(2400),
                t: Some(t),
                t_src: Some("mtime".into()),
                paths: vec![format!("Screenshots/{name}")],
                folders: vec!["Screenshots".into()],
                names: vec![name.clone()],
                seqs: name_sequence(&name).into_iter().collect(),
                pixel: Some(format!("px{:016x}", self.rng.next())),
                dhash: Some(format!("{:016x}", self.rng.next())),
                colours: [("білий".to_string(), 0.6), ("чорний".to_string(), 0.2)]
                    .into_iter()
                    .collect(),
                brightness: Some(0.8),
                sharp: Some(900.0),
                look: Some(look),
                kind_pic: Some("скріншот".into()),
                arrivals: [(50, "Screenshots".to_string())].into_iter().collect(),
                people: Some(false),
                ..Facts::default()
            });
            self.truth.push(Truth {
                shoot,
                shoot_day: shoot * 10,
                thing: None,
                series: None,
                product: false,
            });
        }
    }
}

/// The made-up archive and its right answers.
fn archive(seed: u64) -> (Vec<Facts>, Vec<Truth>, Vec<&'static str>) {
    let mut b = Builder {
        rng: Rng(seed),
        facts: Vec::new(),
        truth: Vec::new(),
        parts: HashMap::new(),
        shoot: 0,
        canon_seq: 1000,
        phone_seq: 5000,
    };
    let things = vec![
        "Shrike чорний рюкзак",
        "Shrike червоний рюкзак",
        "Mimi коричневий гаманець",
        "Graham руда сумка",
        "Mimi чорний гаманець",
        "Cube картхолдер",
    ];
    let model = |t: usize| [0, 0, 1, 2, 1, 3][t];
    let colour = |t: usize| {
        [
            "чорний",
            "червоний",
            "коричневий",
            "помаранчевий",
            "чорний",
            "коричневий",
        ][t]
    };
    let studio =
        |folder: &str, arrival: i64, day: f64, hour: f64, frames: usize, thing: usize| Shoot {
            camera: "Canon EOS 90D",
            ext: "jpg",
            size: (6000, 4000),
            folder: folder.to_string(),
            arrival,
            start: T0 + day * DAY + hour * 3600.0,
            frames,
            minutes: 35.0,
            mix: &STUDIO,
            category: "product",
            background: "studio".into(),
            model: Some(model(thing)),
            thing: Some(thing),
            series: Some(thing),
            colours: vec!["білий", "сірий", colour(thing)],
            palette: vec!["бежевий", "сріблястий"],
            gps: None,
            people: 0.0,
            day_split: None,
        };
    let s1 = b.add_shoot(studio("Зйомки/Shrike чорний", 1, 33.0, 11.0, 18, 0));
    // a camera dump: three shoots of three things one after another, one folder, numbers run on
    let s2 = studio("DCIM/100CANON", 2, 78.0, 15.0, 12, 0);
    b.add_shoot(s2);
    b.add_shoot(studio("DCIM/100CANON", 2, 78.0, 15.9, 10, 1));
    b.add_shoot(studio("DCIM/100CANON", 2, 78.0, 16.7, 14, 2));
    let s5 = b.add_shoot(studio("Зйомки/травень", 3, 126.0, 10.0, 9, 2));
    b.add_shoot(studio("Зйомки/травень", 3, 126.0, 10.6, 15, 3));
    b.add_shoot(studio("Зйомки/Mimi чорний", 4, 165.0, 13.0, 8, 4));
    b.add_shoot(studio("Зйомки/Mimi чорний", 4, 165.0, 13.4, 6, 5));
    b.add_shoot(studio("Зйомки/Graham", 5, 212.0, 12.0, 11, 3));
    // one big import: a hundred pictures of the black backpack over three days
    let mut big = studio("Імпорт/рюкзак", 6, 252.0, 11.0, 100, 0);
    big.minutes = 120.0;
    big.day_split = Some(vec![
        (0.0, 35),
        (DAY + 3600.0, 40),
        (2.0 * DAY - 1800.0, 25),
    ]);
    b.add_shoot(big);
    // edits and copies of some pictures (the only "same picture" seeds the same-thing question gets)
    for k in [2, 7, 12] {
        b.add_edit(s1[k], "Експорт", false);
    }
    for k in [1, 4] {
        b.add_edit(s5[k], "Експорт", false);
    }
    b.add_edit(s1[3], "Експорт/копія", true);
    // the phone: four visits to the dacha, park walks, a party
    let phone = |folder: &str,
                 arrival: i64,
                 day: f64,
                 hour: f64,
                 frames: usize,
                 minutes: f64,
                 background: String,
                 gps: Option<(f64, f64)>,
                 series: Option<usize>,
                 palette: Vec<&'static str>| Shoot {
        camera: "Apple iPhone 13",
        ext: "heic",
        size: (4032, 3024),
        folder: folder.to_string(),
        arrival,
        start: T0 + day * DAY + hour * 3600.0,
        frames,
        minutes,
        mix: &OUTDOOR,
        category: "outdoor",
        background,
        model: None,
        thing: None,
        series,
        colours: vec![],
        palette,
        gps,
        people: 0.5,
        day_split: None,
    };
    let nature = vec!["зелений", "синій", "коричневий", "жовтий", "сірий", "білий"];
    for (k, day) in [20.0, 95.0, 150.0, 240.0].iter().enumerate() {
        b.add_shoot(phone(
            "Телефон/Camera",
            7,
            *day,
            10.0 + k as f64,
            8 + 2 * k,
            150.0,
            "dacha".into(),
            Some((50.52, 30.80)),
            Some(100),
            nature.clone(),
        ));
    }
    for k in 0..6 {
        let day = 10.0 + 37.0 * k as f64;
        b.add_shoot(phone(
            "Телефон/Camera",
            7,
            day,
            17.0,
            6 + k,
            50.0,
            format!("park{k}"),
            Some((50.40 + 0.03 * k as f64, 30.50 + 0.02 * k as f64)),
            None,
            nature.clone(),
        ));
    }
    let mut party = phone(
        "Телефон/Camera",
        7,
        180.0,
        19.0,
        20,
        180.0,
        "home".into(),
        None,
        None,
        vec!["жовтий", "червоний", "коричневий", "білий"],
    );
    party.mix = &OUTDOOR;
    party.category = "indoor";
    b.add_shoot(party);
    b.add_screenshots(40);
    (b.facts, b.truth, things)
}

// ------------------------------------------------------------------ measuring

#[derive(Clone, Copy, Default)]
struct Score {
    p: f64,
    r: f64,
    f1: f64,
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "точність {:>3.0}%  повнота {:>3.0}%  F1 {:>3.0}%",
            100.0 * self.p,
            100.0 * self.r,
            100.0 * self.f1
        )
    }
}

/// Pairwise precision and recall of a clustering against a truth, over the files `keep` allows.
fn pairwise(pred: &[usize], truth: &[Option<usize>], keep: &dyn Fn(usize, usize) -> bool) -> Score {
    let (mut tp, mut fp, mut fn_) = (0f64, 0f64, 0f64);
    let n = pred.len();
    for i in 0..n {
        for j in i + 1..n {
            if !keep(i, j) {
                continue;
            }
            let same_t = truth[i].is_some() && truth[i] == truth[j];
            let same_p = pred[i] == pred[j];
            match (same_p, same_t) {
                (true, true) => tp += 1.0,
                (true, false) => fp += 1.0,
                (false, true) => fn_ += 1.0,
                _ => {}
            }
        }
    }
    let p = if tp + fp > 0.0 { tp / (tp + fp) } else { 0.0 };
    let r = if tp + fn_ > 0.0 { tp / (tp + fn_) } else { 0.0 };
    let f1 = if p + r > 0.0 {
        2.0 * p * r / (p + r)
    } else {
        0.0
    };
    Score { p, r, f1 }
}

/// Cluster number per file from groups of positions (files in no group get their own).
fn labels_of(n: usize, groups: &[Vec<usize>]) -> Vec<usize> {
    let mut out: Vec<usize> = (0..n).map(|i| 1_000_000 + i).collect();
    for (k, g) in groups.iter().enumerate() {
        for i in g {
            out[*i] = k;
        }
    }
    out
}

/// How far the fused probability is from the truth: expected calibration error over ten bins, the
/// share of pairs the fusion is "sure" about (below 1% or above 99%), and how often those sure ones
/// were right.
struct Calibration {
    ece: f64,
    sure: f64,
    sure_right: f64,
}

fn calibration(p: &[f64], same: &[bool]) -> Calibration {
    let mut bins = vec![(0f64, 0f64, 0f64); 10];
    let (mut sure, mut right) = (0f64, 0f64);
    for (pi, s) in p.iter().zip(same) {
        let b = ((pi * 10.0) as usize).min(9);
        bins[b].0 += 1.0;
        bins[b].1 += pi;
        bins[b].2 += if *s { 1.0 } else { 0.0 };
        if *pi > 0.99 || *pi < 0.01 {
            sure += 1.0;
            if (*pi > 0.5) == *s {
                right += 1.0;
            }
        }
    }
    let n = p.len().max(1) as f64;
    let ece = bins
        .iter()
        .filter(|b| b.0 > 0.0)
        .map(|b| b.0 / n * (b.1 / b.0 - b.2 / b.0).abs())
        .sum();
    Calibration {
        ece,
        sure: sure / n,
        sure_right: if sure > 0.0 { right / sure } else { 0.0 },
    }
}

/// What the map shows for one graph's vote on one pair.
fn display(w: f64) -> i64 {
    (99.0 * (w / 2.0).tanh()).round() as i64
}

fn print_table(model: &Model, levels: &Levels) {
    let weights = model.weights();
    for (c, g) in model.graphs.iter().enumerate() {
        let mut used = vec![0usize; g.levels().len()];
        for r in 0..levels.rows() {
            let v = levels.get(r, c);
            if v >= 0 {
                used[v as usize] += 1;
            }
        }
        let shown: Vec<String> = g
            .levels()
            .iter()
            .enumerate()
            .filter(|(k, _)| used[*k] > 0)
            .map(|(k, name)| format!("{name}: {:+} ({} пар)", display(weights[c][k]), used[k]))
            .collect();
        println!("    {:<20} {}", g.name(), shown.join(" · "));
    }
}

/// Share of the per-graph votes on the candidate pairs that the map shows as ±95…99.
fn saturation(model: &Model, levels: &Levels) -> f64 {
    let weights = model.weights();
    let (mut all, mut hit) = (0f64, 0f64);
    for r in 0..levels.rows() {
        for (c, w) in weights.iter().enumerate() {
            let v = levels.get(r, c);
            if v >= 0 {
                all += 1.0;
                if display(w[v as usize]).abs() >= 95 {
                    hit += 1.0;
                }
            }
        }
    }
    hit / all.max(1.0)
}

// ------------------------------------------------------------------ the ways to fuse

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fuse {
    /// As the app does now: every graph's vote added (Fellegi–Sunter, graphs taken as independent).
    Sum,
    /// Fix: graphs that see the same cause are one family; a family gives its strongest vote plus a
    /// quarter of the rest; each vote is capped at ±2.5 (the map's ±85).
    Families,
}

fn family(name: &str) -> &'static str {
    match name {
        "час" | "де лежить" | "формат" => "came-together",
        "той самий кадр" | "кольори" | "вигляд" | "що це" => {
            "looks-alike"
        }
        "GPS" => "place",
        "спільні мітки" => "labels",
        _ => "other",
    }
}

const CAP: f64 = 2.5;

fn fused(model: &Model, levels: &Levels, how: Fuse) -> Vec<f64> {
    let weights = model.weights();
    let start = (model.prior / (1.0 - model.prior)).ln();
    (0..levels.rows())
        .map(|r| {
            let mut s = start;
            match how {
                Fuse::Sum => {
                    for (c, w) in weights.iter().enumerate() {
                        let v = levels.get(r, c);
                        if v >= 0 {
                            s += w[v as usize];
                        }
                    }
                }
                Fuse::Families => {
                    let mut by: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
                    for (c, w) in weights.iter().enumerate() {
                        let v = levels.get(r, c);
                        if v >= 0 {
                            by.entry(family(model.graphs[c].name()))
                                .or_default()
                                .push(w[v as usize].clamp(-CAP, CAP));
                        }
                    }
                    for votes in by.values() {
                        let strongest = votes
                            .iter()
                            .copied()
                            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                            .unwrap();
                        let rest: f64 = votes.iter().sum::<f64>() - strongest;
                        s += strongest + 0.25 * rest;
                    }
                }
            }
            1.0 / (1.0 + (-s).exp())
        })
        .collect()
}

// ------------------------------------------------------------------ the event question

struct EventRun {
    outings: Vec<usize>,
    parts: Vec<usize>,
    pair_p: Vec<f64>,
    pairs: Vec<Pair>,
    model: Model,
    levels: Levels,
}

fn run_events(facts: &[Facts], graphs: Vec<Box<dyn Graph>>, how: Fuse) -> EventRun {
    let by_rule = candidates(facts, None);
    let pairs = union(&by_rule);
    let (model, l) = learn(facts, &pairs, graphs, &by_rule, true, None, None);
    let p = fused(&model, &l, how);
    let scorer = |lv: &Levels| fused(&model, lv, how);
    let parts = groups_with(facts, &pairs, &p, &model, 0.5, 2500, &scorer);
    let (outs, _) = sessions(facts, &parts, None);
    let outing_groups: Vec<Vec<usize>> = outs
        .iter()
        .map(|ps| ps.iter().flat_map(|k| parts[*k].clone()).collect())
        .collect();
    EventRun {
        outings: labels_of(facts.len(), &outing_groups),
        parts: labels_of(facts.len(), &parts),
        pair_p: p,
        pairs,
        model,
        levels: l,
    }
}

fn event_report(
    name: &str,
    facts: &[Facts],
    truth: &[Truth],
    run: &EventRun,
    verbose: bool,
) -> (Score, Calibration) {
    let shoot: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot)).collect();
    let all = |_: usize, _: usize| true;
    let outing = pairwise(&run.outings, &shoot, &all);
    let same: Vec<bool> = run
        .pairs
        .iter()
        .map(|(a, b)| truth[*a].shoot == truth[*b].shoot)
        .collect();
    let cal = calibration(&run.pair_p, &same);
    println!(
        "  {name:<44} події: {outing}   калібрування: похибка {:>2.0}%, «впевнених» пар {:>2.0}%, з них правильних {:>3.0}%",
        100.0 * cal.ece,
        100.0 * cal.sure,
        100.0 * cal.sure_right
    );
    if verbose {
        let day: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot_day)).collect();
        println!(
            "    якщо зйомку ділити по днях:                 {}",
            pairwise(&run.outings, &day, &all)
        );
        println!(
            "    підподії (частини):                         {}",
            pairwise(&run.parts, &shoot, &all)
        );
        // the big import: into how many outings was it cut
        let big = truth
            .iter()
            .map(|t| t.shoot)
            .max_by_key(|s| truth.iter().filter(|t| t.shoot == *s).count())
            .unwrap();
        let cuts: BTreeSet<usize> = (0..facts.len())
            .filter(|i| truth[*i].shoot == big)
            .map(|i| run.outings[i])
            .collect();
        println!(
            "    великий імпорт (100 фото за 3 дні) поділено на {} подій",
            cuts.len()
        );
        // shoots of different things in one camera dump: did they merge
        let dump: Vec<usize> = (0..facts.len())
            .filter(|i| facts[*i].folders[0] == "DCIM/100CANON")
            .collect();
        let mixed: BTreeSet<usize> = dump.iter().map(|i| run.outings[*i]).collect();
        println!(
            "    три зйомки різних речей в одній папці камери → {} подій (правильно 3)",
            mixed.len()
        );
    }
    (outing, cal)
}

// ------------------------------------------------------------------ the same-thing question

struct ThingRun {
    groups: Vec<Vec<usize>>,
    pairs: Vec<Pair>,
    p: Vec<f64>,
    cutoff: f64,
    model: Model,
    levels: Levels,
}

/// The same-thing question as the app asks it (`graphs` = the app's list) or with another list.
fn run_thing(facts: &[Facts], graphs: Vec<Box<dyn Graph>>, how: Fuse) -> ThingRun {
    let q = fusion::same_thing();
    let mut graphs = graphs;
    let by_rule = q.candidates(facts, &mut graphs, 8);
    let pairs = union(&by_rule);
    let (model, levels) = learn(facts, &pairs, graphs, &by_rule, true, Some(&q), None);
    let cutoff = match how {
        Fuse::Sum => q.cutoff(facts, &model, graphs::rule(&by_rule, "labels")),
        Fuse::Families => cutoff_families(&q, facts, &model),
    };
    let p = fused(&model, &levels, how);
    let scorer = |lv: &Levels| fused(&model, lv, how);
    let groups = groups_with(facts, &pairs, &p, &model, cutoff, 2500, &scorer);
    ThingRun {
        groups,
        pairs,
        p,
        cutoff,
        model,
        levels,
    }
}

/// The same separation cut as `Question::cutoff`, scored with the family fusion.
fn cutoff_families(q: &Question, facts: &[Facts], model: &Model) -> f64 {
    let look = model
        .graphs
        .iter()
        .find_map(|g| g.as_any().downcast_ref::<graphs::Look>())
        .unwrap();
    let examples: Vec<Pair> = look.examples.iter().copied().collect();
    if examples.len() < 20 {
        return 0.5;
    }
    let seeds: BTreeSet<&str> = q.seed_levels.iter().map(|(r, _)| *r).collect();
    let controls: Vec<Pair> =
        graphs::random_pairs(facts.len(), 50_000usize.min(10 * facts.len()), 1)
            .into_iter()
            .filter(|p| !look.examples.contains(p))
            .collect();
    let without = |prs: &[Pair]| {
        let mut l = fusion::levels(facts, prs, &model.graphs);
        for (c, g) in model.graphs.iter().enumerate() {
            if seeds.contains(g.rule()) {
                l.clear_column(c);
            }
        }
        fused(model, &l, Fuse::Families)
    };
    graphs::separation_cut(&without(&examples), &without(&controls)).unwrap_or(0.5)
}

fn thing_report(
    name: &str,
    facts: &[Facts],
    truth: &[Truth],
    run: &ThingRun,
    outings: &[usize],
) -> Score {
    let thing: Vec<Option<usize>> = truth.iter().map(|t| t.thing).collect();
    let pred = labels_of(facts.len(), &run.groups);
    // only what the card «Та сама річ на різних зйомках» is about: pairs from different shoots
    let across = |i: usize, j: usize| {
        truth[i].product && truth[j].product && truth[i].shoot != truth[j].shoot
    };
    let s = pairwise(&pred, &thing, &across);
    let shown: Vec<&Vec<usize>> = run.groups.iter().filter(|g| g.len() > 1).collect();
    let spans = |g: &Vec<usize>| g.iter().map(|i| outings[*i]).collect::<BTreeSet<_>>().len();
    let cards: Vec<&&Vec<usize>> = shown.iter().filter(|g| spans(g) > 1).collect();
    let right = cards
        .iter()
        .filter(|g| {
            let mut c: BTreeMap<Option<usize>, usize> = BTreeMap::new();
            for i in g.iter() {
                *c.entry(truth[*i].thing).or_default() += 1;
            }
            let (top, n) = c.iter().max_by_key(|x| x.1).unwrap();
            top.is_some() && *n * 10 >= g.len() * 9
        })
        .count();
    let mixed = cards
        .iter()
        .filter(|g| g.iter().any(|i| truth[*i].product) && g.iter().any(|i| !truth[*i].product))
        .count();
    println!(
        "  {name:<44} між зйомками: {s}   карток: {}, з них про одну річ: {}, змішують товар із не-товаром: {}, поріг {:.3}",
        cards.len(),
        right,
        mixed,
        run.cutoff
    );
    s
}

// ------------------------------------------------------------------ series

fn run_series(
    facts: &[Facts],
    truth: &[Truth],
    merge_same_import: bool,
) -> (Score, usize, usize, usize) {
    let outings = fusion::events(facts, true, true);
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let mut members: Vec<Vec<usize>> = outings
        .sessions
        .iter()
        .map(|s| {
            s.iter()
                .flat_map(|p| outings.groups[*p].iter())
                .map(|id| index[id.as_str()])
                .collect()
        })
        .collect();
    if merge_same_import {
        members = merge_import_pieces(facts, members);
    }
    let visits: Vec<series::Visit> = members
        .iter()
        .map(|m| series::summarise(&m.iter().map(|i| &facts[*i]).collect::<Vec<_>>()))
        .collect();
    let found = if merge_same_import {
        linked_groups(&visits, &members, facts)
    } else {
        series::find(&visits).0
    };
    // a visit's truth: the series key most of its files have, and its main shoot
    let main = |m: &Vec<usize>, f: &dyn Fn(&Truth) -> Option<usize>| {
        let mut c: BTreeMap<Option<usize>, usize> = BTreeMap::new();
        for i in m {
            *c.entry(f(&truth[*i])).or_default() += 1;
        }
        c.into_iter().max_by_key(|x| x.1).unwrap().0
    };
    let key: Vec<Option<usize>> = members.iter().map(|m| main(m, &|t| t.series)).collect();
    let shoot: Vec<Option<usize>> = members
        .iter()
        .map(|m| main(m, &|t| Some(t.shoot)))
        .collect();
    let pred = labels_of(members.len(), &found);
    let s = pairwise(&pred, &key, &|i, j| {
        members[i].len() > 1 && members[j].len() > 1 && shoot[i] != shoot[j]
    });
    let split = found
        .iter()
        .filter(|g| g.iter().map(|v| shoot[*v]).collect::<BTreeSet<_>>().len() < g.len())
        .count();
    let wrong = found
        .iter()
        .filter(|g| {
            g.iter().map(|v| key[*v]).collect::<BTreeSet<_>>().len() > 1 || key[g[0]].is_none()
        })
        .count();
    (s, found.len(), split, wrong)
}

// ------------------------------------------------------------------ main

fn named(list: &[&str]) -> Vec<Box<dyn Graph>> {
    event_graphs(false)
        .into_iter()
        .filter(|g| list.contains(&g.name()))
        .collect()
}

fn main() {
    if std::env::var("DEBUG_THING").is_ok() {
        let (f, t, names) = archive(7);
        for g in thing_by_parts(&f) {
            let mut c: BTreeMap<String, usize> = BTreeMap::new();
            for i in &g {
                *c.entry(match t[*i].thing {
                    Some(k) => names[k].to_string(),
                    None => format!("не товар (зйомка {})", t[*i].shoot),
                })
                .or_default() += 1;
            }
            println!("{c:?}");
        }
        return;
    }
    if std::env::var("DEBUG_SERIES").is_ok() {
        let (f, t, _) = archive(7);
        debug_series(&f, &t);
        return;
    }
    if let Ok(dir) = std::env::var("EXPORT") {
        export_for_clustering(&dir);
        return;
    }
    if std::env::var("COMBINE").is_ok() {
        combine_report();
        return;
    }
    if std::env::var("LABEL_CHECKS").is_ok() {
        label_checks_report();
        return;
    }
    let seeds = [7u64, 11, 23];
    let verbose_seed = seeds[0];
    let mut ablation: BTreeMap<usize, Vec<f64>> = BTreeMap::new();
    let mut summary: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut push = |k: &str, v: f64| summary_push(&mut summary, k, v);
    for seed in seeds {
        let (facts, truth, _things) = archive(seed);
        let verbose = seed == verbose_seed;
        if verbose {
            println!(
                "Архів: {} файлів, {} зйомок/прогулянок, з них {} фото товару",
                facts.len(),
                truth.iter().map(|t| t.shoot).collect::<BTreeSet<_>>().len(),
                truth.iter().filter(|t| t.product).count()
            );
            let cos = |a: usize, b: usize| {
                graphs::cosine(
                    facts[a].look.as_ref().unwrap(),
                    facts[b].look.as_ref().unwrap(),
                )
            };
            let mut by: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
            for i in (0..facts.len()).step_by(3) {
                for j in (i + 1..facts.len()).step_by(5) {
                    let (a, b) = (&truth[i], &truth[j]);
                    let k = if a.shoot == b.shoot {
                        "одна зйомка"
                    } else if a.thing.is_some() && a.thing == b.thing {
                        "та сама річ, інший день"
                    } else if a.product
                        && b.product
                        && a.shoot_day / 10 != b.shoot_day / 10
                        && (facts[i].t.unwrap() - facts[j].t.unwrap()).abs() < 3.0 * 3600.0
                    {
                        "різні речі, той самий день"
                    } else if a.product && b.product {
                        "різні речі, різні дні"
                    } else {
                        "випадкова пара"
                    };
                    by.entry(k).or_default().push(cos(i, j));
                }
            }
            println!("Схожість вигляду (косинус) у цьому архіві:");
            for (k, v) in &by {
                println!(
                    "    {k:<28} {:.2} (пар {})",
                    v.iter().sum::<f64>() / v.len() as f64,
                    v.len()
                );
            }
            println!();
        }

        // ---------------- events: as now
        if verbose {
            println!("1. ПОДІЇ (одна зйомка/прогулянка), як зараз:");
        }
        let now = run_events(&facts, event_graphs(false), Fuse::Sum);
        let (s, c) = event_report(
            "зараз (8 графів, голоси додаються)",
            &facts,
            &truth,
            &now,
            verbose,
        );
        push("events.now.f1", s.f1);
        push("events.now.p", s.p);
        push("events.now.r", s.r);
        push("events.now.ece", c.ece);
        push("events.now.sure", c.sure);
        push("events.now.sure_right", c.sure_right);
        push("events.now.sat", saturation(&now.model, &now.levels));
        if verbose {
            println!("  Голоси кожного графа на карті (−99…+99), «Одна подія»:");
            print_table(&now.model, &now.levels);
            println!(
                "  Частка голосів окремих графів, які карта показує як ±95…99: {:.0}%",
                100.0 * saturation(&now.model, &now.levels)
            );
        }
        let fix = run_events(&facts, event_graphs(false), Fuse::Families);
        let (s, c) = event_report(
            "виправлення: сім'ї графів + стеля голосу",
            &facts,
            &truth,
            &fix,
            verbose,
        );
        push("events.fix.f1", s.f1);
        push("events.fix.p", s.p);
        push("events.fix.r", s.r);
        push("events.fix.ece", c.ece);
        push("events.fix.sure", c.sure);
        push("events.fix.sure_right", c.sure_right);

        // ---------------- events: adding graphs one by one
        if verbose {
            println!();
            println!("2. ЧИ ДОПОМАГАЄ БІЛЬШЕ ГРАФІВ (події, голоси додаються як зараз):");
        }
        let order = [
            "час",
            "де лежить",
            "той самий кадр",
            "GPS",
            "кольори",
            "формат",
            "вигляд",
            "що це",
        ];
        for k in 1..=order.len() {
            let run = run_events(&facts, named(&order[..k]), Fuse::Sum);
            let shoot: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot)).collect();
            let s = pairwise(&run.outings, &shoot, &|_, _| true);
            let same: Vec<bool> = run
                .pairs
                .iter()
                .map(|(a, b)| truth[*a].shoot == truth[*b].shoot)
                .collect();
            let c = calibration(&run.pair_p, &same);
            let fixrun = run_events(&facts, named(&order[..k]), Fuse::Families);
            let sf = pairwise(&fixrun.outings, &shoot, &|_, _| true);
            let same_f: Vec<bool> = fixrun
                .pairs
                .iter()
                .map(|(a, b)| truth[*a].shoot == truth[*b].shoot)
                .collect();
            let cf = calibration(&fixrun.pair_p, &same_f);
            ablation
                .entry(k)
                .or_default()
                .extend([s.f1, c.ece, c.sure, sf.f1, cf.ece, cf.sure]);
            if verbose {
                println!("  {:>1} граф(и) (+{:<14}) {s}  «впевнених» {:>3.0}%, похибка {:>2.0}%  | з виправленням F1 {:>3.0}%, похибка {:>2.0}%",
                         k, order[k - 1], 100.0 * c.sure, 100.0 * c.ece, 100.0 * sf.f1, 100.0 * cf.ece);
            }
        }

        // ---------------- same thing
        let outings = now.outings.clone();
        for labelled in [false, true] {
            let mut facts = facts.clone();
            let mut parents = BTreeMap::new();
            if labelled {
                // the owner named two things on a few pictures of their first shoots
                let mut done: BTreeMap<usize, usize> = BTreeMap::new();
                for (i, t) in truth.iter().enumerate() {
                    if let Some(th) = t.thing {
                        if (th == 0 || th == 2) && t.shoot <= 4 {
                            let n = done.entry(th).or_default();
                            if *n < 25 {
                                *n += 1;
                                facts[i].user_labels.insert(format!("label:{th}"));
                            }
                        }
                    }
                }
                // and a broad label on every product picture he sorted
                for (i, t) in truth.iter().enumerate() {
                    if t.product && i % 2 == 0 {
                        facts[i].user_labels.insert("label:товар".into());
                    }
                }
                // his own case: one label on the whole big import (one file missed)
                let mut missed = false;
                for f in facts.iter_mut() {
                    if f.folders[0] == "Імпорт/рюкзак" {
                        if missed {
                            f.user_labels.insert("label:рюкзак".into());
                        }
                        missed = true;
                    }
                }
                let _ = &mut parents;
            }
            let tag = if labelled {
                "з мітками"
            } else {
                "без міток"
            };
            if verbose {
                println!();
                println!("3. ТА САМА РІЧ НА РІЗНИХ ЗЙОМКАХ ({tag}):");
            }
            let now = run_thing(&facts, fusion::question_graphs(&parents), Fuse::Sum);
            let s = if verbose {
                thing_report("зараз", &facts, &truth, &now, &outings)
            } else {
                quiet_thing(&facts, &truth, &now)
            };
            push(&format!("thing.{tag}.now.p"), s.p);
            push(&format!("thing.{tag}.now.r"), s.r);
            push(&format!("thing.{tag}.now.f1"), s.f1);
            if verbose {
                println!("  Голоси кожного графа, «Та сама річ»:");
                print_table(&now.model, &now.levels);
                let same: Vec<bool> = now
                    .pairs
                    .iter()
                    .map(|(a, b)| truth[*a].thing.is_some() && truth[*a].thing == truth[*b].thing)
                    .collect();
                let c = calibration(&now.p, &same);
                println!("  калібрування: похибка {:.0}%, «впевнених» пар {:.0}%, з них правильних {:.0}%", 100.0 * c.ece, 100.0 * c.sure, 100.0 * c.sure_right);
            }
            // fix: no "came together" graphs in the same-thing question (a thing seen on two days was never
            // in one folder at one time), family fusion, capped votes
            let mut lean = fusion::question_graphs(&parents);
            lean.retain(|g| family(g.name()) != "came-together");
            let fix = run_thing(&facts, lean, Fuse::Families);
            let s = if verbose {
                thing_report(
                    "виправлення: без «прийшли разом» + сім'ї",
                    &facts,
                    &truth,
                    &fix,
                    &outings,
                )
            } else {
                quiet_thing(&facts, &truth, &fix)
            };
            push(&format!("thing.{tag}.fix.p"), s.p);
            push(&format!("thing.{tag}.fix.r"), s.r);
            push(&format!("thing.{tag}.fix.f1"), s.f1);
            // fix 2: compare whole parts of shoots across shoots (the series rule), then drop what he named
            let groups = named_filter(&facts, thing_by_parts(&facts));
            let v2 = ThingRun {
                groups,
                pairs: vec![],
                p: vec![],
                cutoff: f64::NAN,
                model: now.model,
                levels: now.levels,
            };
            let s = if verbose {
                thing_report(
                    "виправлення 2: частини зйомок, не кадри",
                    &facts,
                    &truth,
                    &v2,
                    &outings,
                )
            } else {
                quiet_thing(&facts, &truth, &v2)
            };
            push(&format!("thing.{tag}.fix2.p"), s.p);
            push(&format!("thing.{tag}.fix2.r"), s.r);
            push(&format!("thing.{tag}.fix2.f1"), s.f1);
            // his case: the big import he already labelled. What is still offered about it?
            let big: BTreeSet<usize> = (0..facts.len())
                .filter(|i| facts[*i].folders[0] == "Імпорт/рюкзак")
                .collect();
            let touches =
                |g: &Vec<usize>| g.iter().filter(|i| big.contains(i)).count() * 10 >= g.len() * 9;
            let ev = fusion::events(&facts, true, false);
            let index: HashMap<&str, usize> = facts
                .iter()
                .enumerate()
                .map(|(i, f)| (f.id.as_str(), i))
                .collect();
            let events_now: Vec<Vec<usize>> = ev
                .sessions
                .iter()
                .map(|ss| {
                    ss.iter()
                        .flat_map(|p| ev.groups[*p].iter())
                        .map(|id| index[id.as_str()])
                        .collect()
                })
                .collect();
            let ev_now = events_now.iter().filter(|g| touches(g)).count();
            let ev_fix = named_filter(&facts, events_now.clone())
                .iter()
                .filter(|g| touches(g))
                .count();
            let thing_now = now_groups_touching(&facts, &parents, &touches);
            let (_, _, _, _, series_now) = series_big(&facts, &truth, false, &touches);
            let (_, _, _, _, series_fix) = series_big(&facts, &truth, true, &touches);
            if verbose {
                println!("  Великий імпорт ({tag}): карток про нього зараз — подія {ev_now}, та сама річ {thing_now}, серія {series_now} (серія вже з фільтром «назване»); з виправленням — подія {ev_fix}, серія {series_fix}");
            }
            push(
                &format!("big.{tag}.now.cards"),
                (ev_now + thing_now + series_now) as f64,
            );
            push(
                &format!("big.{tag}.fix.cards"),
                (ev_fix + series_fix) as f64,
            );
        }

        // ---------------- series
        if verbose {
            println!();
            println!("4. МОЖЛИВА СЕРІЯ ВІДВІДУВАНЬ:");
        }
        for merge in [false, true] {
            let (s, n, split, wrong) = run_series(&facts, &truth, merge);
            let tag = if merge { "fix" } else { "now" };
            push(&format!("series.{tag}.p"), s.p);
            push(&format!("series.{tag}.r"), s.r);
            push(&format!("series.{tag}.split"), split as f64);
            push(&format!("series.{tag}.wrong"), wrong as f64);
            if verbose {
                println!("  {:<44} {s}   серій: {n}, з них «одна зйомка, порізана на шматки»: {split}, змішаних/хибних: {wrong}",
                         if merge { "виправлення: шматки одного імпорту — одна зйомка" } else { "зараз" });
            }
        }
        println!();
    }
    println!(
        "СЕРЕДНЄ ЗА {} АРХІВАМИ (різні випадкові зерна):",
        seeds.len()
    );
    for (k, v) in &summary {
        println!(
            "  {k:<32} {:>5.1}",
            100.0 * v.iter().sum::<f64>() / v.len() as f64
                * if k.ends_with("split") || k.ends_with("wrong") {
                    0.01
                } else {
                    1.0
                }
        );
    }
    println!("  більше графів (середнє): k, F1 зараз, похибка, «впевнених», F1 виправлення, похибка, «впевнених»");
    for (k, v) in &ablation {
        let m = |o: usize| 100.0 * v.iter().skip(o).step_by(6).sum::<f64>() / (v.len() / 6) as f64;
        println!(
            "    {k}: {:>4.0} {:>4.0} {:>4.0} | {:>4.0} {:>4.0} {:>4.0}",
            m(0),
            m(1),
            m(2),
            m(3),
            m(4),
            m(5)
        );
    }
}

fn quiet_thing(facts: &[Facts], truth: &[Truth], run: &ThingRun) -> Score {
    let thing: Vec<Option<usize>> = truth.iter().map(|t| t.thing).collect();
    let pred = labels_of(facts.len(), &run.groups);
    pairwise(&pred, &thing, &|i, j| {
        truth[i].product && truth[j].product && truth[i].shoot != truth[j].shoot
    })
}

fn summary_push(summary: &mut BTreeMap<String, Vec<f64>>, k: &str, v: f64) {
    summary.entry(k.to_string()).or_default().push(v);
}

#[allow(dead_code)]
fn debug_series(facts: &[Facts], truth: &[Truth]) {
    let outings = fusion::events(facts, true, true);
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let members: Vec<Vec<usize>> = outings
        .sessions
        .iter()
        .map(|s| {
            s.iter()
                .flat_map(|p| outings.groups[*p].iter())
                .map(|id| index[id.as_str()])
                .collect()
        })
        .collect();
    let visits: Vec<series::Visit> = members
        .iter()
        .map(|m| series::summarise(&m.iter().map(|i| &facts[*i]).collect::<Vec<_>>()))
        .collect();
    for (k, m) in members.iter().enumerate() {
        let sh: BTreeSet<usize> = m.iter().map(|i| truth[*i].shoot).collect();
        let se: BTreeSet<Option<usize>> = m.iter().map(|i| truth[*i].series).collect();
        println!(
            "visit {k}: {} files, shoots {:?}, series {:?}, gps {:?}",
            m.len(),
            sh,
            se,
            visits[k].gps
        );
    }
    for a in 0..visits.len() {
        for b in a + 1..visits.len() {
            if let (Some(x), Some(y)) = (&visits[a].look, &visits[b].look) {
                let c = graphs::cosine(x, y);
                if c > 0.7 {
                    println!(
                        "  {a}-{b} cos {c:.2} cal {:?}",
                        series::calendar_levels(&visits[a].calendar, &visits[b].calendar)
                    );
                }
            }
        }
    }
    let (found, edges) = series::find(&visits);
    println!("found {found:?}");
    for (p, e) in edges {
        println!(
            "edge {p:?} {:?} look {:.2} cal {:.2} score {:.2}",
            e.cues, e.look, e.calendar, e.score
        );
    }
}

/// The fix for series, as the app now runs it.
fn linked_groups(
    visits: &[series::Visit],
    members: &[Vec<usize>],
    _facts: &[Facts],
) -> Vec<Vec<usize>> {
    let sizes: Vec<usize> = members.iter().map(Vec::len).collect();
    series::linked(visits, &sizes, None, true).0
}

/// The fix for «та сама річ», as the app now runs it.
fn thing_by_parts(facts: &[Facts]) -> Vec<Vec<usize>> {
    series::same_thing_parts(facts)
}

/// What the app already does for series, for every kind of proposal: one of his labels on nine in ten of
/// the files or more means he has named it, so nothing is offered.
fn named_filter(facts: &[Facts], groups: Vec<Vec<usize>>) -> Vec<Vec<usize>> {
    groups
        .into_iter()
        .filter(|g| {
            let mut c: BTreeMap<&String, usize> = BTreeMap::new();
            for i in g {
                for l in &facts[*i].user_labels {
                    *c.entry(l).or_default() += 1;
                }
            }
            !c.values().any(|n| n * 10 >= g.len() * 9)
        })
        .collect()
}

fn now_groups_touching(
    facts: &[Facts],
    parents: &BTreeMap<String, Vec<String>>,
    touches: &dyn Fn(&Vec<usize>) -> bool,
) -> usize {
    let (groups, _) = fusion::same_thing().analyse(facts, parents);
    groups.iter().filter(|g| g.len() > 1 && touches(g)).count()
}

/// Series proposals about the big import (after the app's own «already named» and «same stretch of
/// time» filters, emulated).
fn series_big(
    facts: &[Facts],
    truth: &[Truth],
    fix: bool,
    touches: &dyn Fn(&Vec<usize>) -> bool,
) -> (Score, usize, usize, usize, usize) {
    let outings = fusion::events(facts, true, true);
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let mut members: Vec<Vec<usize>> = outings
        .sessions
        .iter()
        .map(|s| {
            s.iter()
                .flat_map(|p| outings.groups[*p].iter())
                .map(|id| index[id.as_str()])
                .collect()
        })
        .collect();
    if fix {
        members = merge_import_pieces(facts, members);
    }
    let visits: Vec<series::Visit> = members
        .iter()
        .map(|m| series::summarise(&m.iter().map(|i| &facts[*i]).collect::<Vec<_>>()))
        .collect();
    let found = if fix {
        linked_groups(&visits, &members, facts)
    } else {
        series::find(&visits).0
    };
    let files: Vec<Vec<usize>> = found
        .iter()
        .map(|g| g.iter().flat_map(|v| members[*v].clone()).collect())
        .collect();
    let files = named_filter(facts, files);
    let _ = truth;
    let n = files.iter().filter(|g| touches(g)).count();
    (Score::default(), 0, 0, 0, n)
}

/// Pieces of one import, merged as the app now does it.
fn merge_import_pieces(facts: &[Facts], members: Vec<Vec<usize>>) -> Vec<Vec<usize>> {
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let pieces: Vec<Vec<&Facts>> = members
        .iter()
        .map(|m| m.iter().map(|i| &facts[*i]).collect())
        .collect();
    series::merge_import_pieces(pieces)
        .into_iter()
        .map(|g| g.into_iter().map(|f| index[f.id.as_str()]).collect())
        .collect()
}

// ------------------------------------------------------------------ the four label checks

/// What he would have labelled, with the mistakes people make, and what the checks should find.
struct Labelled {
    input: labelcheck::Input,
    /// (label, file) pairs that should be proposed as missing.
    missing: BTreeSet<(String, usize)>,
    /// (label, file) pairs he put on wrongly.
    wrong: BTreeSet<(String, usize)>,
    /// Labels that are one thing under two names.
    same: BTreeSet<String>,
    /// Labels that lump two things.
    lumps: BTreeSet<String>,
    /// For every label: the files it rightly belongs on.
    right: BTreeMap<String, BTreeSet<usize>>,
}

fn label_archive(facts: &[Facts], truth: &[Truth], things: &[&str], seed: u64) -> Labelled {
    let mut r = Rng(seed ^ 0x5eed);
    let mut input = labelcheck::Input {
        looks: facts.iter().map(|f| f.look.clone()).collect(),
        ..Default::default()
    };
    let mut right: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut missing = BTreeSet::new();
    let put = |input: &mut labelcheck::Input, l: &str, i: usize| {
        input.yes.entry(l.to_string()).or_default().insert(i);
    };
    // Graham's two shoots got two names: «Грем руда» in May, the full name later
    let graham_may: BTreeSet<usize> = (0..facts.len())
        .filter(|&i| {
            truth[i].thing == Some(3) && facts[i].folders.iter().any(|f| f.contains("травень"))
        })
        .collect();
    let thing_label = |t: usize, i: usize| -> String {
        if t == 3 && graham_may.contains(&i) {
            "Грем руда".into()
        } else {
            things[t].to_string()
        }
    };
    let model_of = |t: usize| match t {
        0 | 1 => Some("Shrike"),
        2 | 4 => Some("Mimi"),
        _ => None,
    };
    for i in 0..facts.len() {
        let t = &truth[i];
        if let Some(th) = t.thing {
            let l = thing_label(th, i);
            right.entry(l.clone()).or_default().insert(i);
            if th == 3 {
                right.entry("Грем руда".into()).or_default().insert(i);
                right.entry(things[3].into()).or_default().insert(i);
            }
            let m = model_of(th);
            if let Some(m) = m {
                right.entry(m.into()).or_default().insert(i);
            }
            if r.unit() < 0.7 {
                put(&mut input, &l, i);
                if let Some(m) = m {
                    put(&mut input, m, i);
                }
            } else {
                missing.insert((l, i));
                if let Some(m) = m {
                    missing.insert((m.to_string(), i));
                }
            }
        }
        if t.series == Some(100) {
            right.entry("дача".into()).or_default().insert(i);
            if r.unit() < 0.7 {
                put(&mut input, "дача", i);
            } else {
                missing.insert(("дача".into(), i));
            }
        }
    }
    // a client's order: pictures of different things, nothing the look can tell
    let products: Vec<usize> = (0..facts.len()).filter(|&i| truth[i].product).collect();
    for _ in 0..15 {
        let i = products[r.int(0, products.len() as u64 - 1) as usize];
        put(&mut input, "Замовлення Петренка", i);
        right
            .entry("Замовлення Петренка".into())
            .or_default()
            .insert(i);
    }
    // four Graham pictures got the brown Mimi label by mistake
    let mut wrong = BTreeSet::new();
    let graham_late: Vec<usize> = (0..facts.len())
        .filter(|&i| truth[i].thing == Some(3) && !graham_may.contains(&i))
        .collect();
    for &i in graham_late.iter().take(4) {
        put(&mut input, things[2], i);
        wrong.insert((things[2].to_string(), i));
        // and they are not missing it
    }
    // one label lumped by mistake: the first dacha visit and eight pictures of the black Mimi wallet
    let first_dacha = truth
        .iter()
        .filter(|t| t.series == Some(100))
        .map(|t| t.shoot)
        .min()
        .unwrap();
    let mut lump: BTreeSet<usize> = (0..facts.len())
        .filter(|&i| truth[i].shoot == first_dacha)
        .collect();
    lump.extend(
        (0..facts.len())
            .filter(|&i| truth[i].thing == Some(4))
            .take(8),
    );
    for &i in &lump {
        put(&mut input, "Нове", i);
    }
    right.insert("Нове".into(), lump);
    // one label under two names: «Чорний Шрайк» put on nearly the same files as the full name
    let black: Vec<usize> = input.yes[things[0]].iter().copied().collect();
    for (k, &i) in black.iter().enumerate() {
        if k % 25 != 0 {
            put(&mut input, "Чорний Шрайк", i);
        }
    }
    right.insert("Чорний Шрайк".into(), right[things[0]].clone());
    for l in input.yes.keys().cloned().collect::<Vec<_>>() {
        input.names.insert(l.clone(), l);
    }
    // a pair asked about only when he labelled both
    // (Graham's two names are on different shoots: related, not one label, so not offered)
    let same: BTreeSet<String> = ["Чорний Шрайк".to_string(), things[0].to_string()]
        .into_iter()
        .collect();
    let lumps: BTreeSet<String> = ["Нове".to_string()].into_iter().collect();
    Labelled {
        input,
        missing,
        wrong,
        same,
        lumps,
        right,
    }
}

fn label_checks_report() {
    let seeds = [7u64, 11, 23];
    let mut sum: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for seed in seeds {
        let (facts, truth, things) = archive(seed);
        let lab = label_archive(&facts, &truth, &things, seed);
        let t = std::time::Instant::now();
        let checks = labelcheck::find(&lab.input);
        let took = t.elapsed().as_secs_f64();
        println!(
            "Зерно {seed}: {} файлів, міток {}, перевірки за {took:.2} с",
            facts.len(),
            lab.input.yes.len()
        );
        // missing
        let proposed: BTreeSet<(String, usize)> = checks
            .iter()
            .filter(|c| c.ask == Ask::Missing)
            .flat_map(|c| c.files.iter().map(|&f| (c.label.clone(), f)))
            .collect();
        let good = proposed
            .iter()
            .filter(|(l, f)| lab.right.get(l).is_some_and(|s| s.contains(f)))
            .count();
        let p = good as f64 / proposed.len().max(1) as f64;
        let rec =
            proposed.intersection(&lab.missing).count() as f64 / lab.missing.len().max(1) as f64;
        let bad: Vec<String> = proposed
            .iter()
            .filter(|(l, f)| !lab.right.get(l).is_some_and(|s| s.contains(f)))
            .map(|(l, f)| {
                format!(
                    "{l}→{}",
                    match truth[*f].thing {
                        Some(k) => things[k].to_string(),
                        None => format!("не товар/{}", facts[*f].folders[0]),
                    }
                )
            })
            .take(8)
            .collect();
        println!(
            "  Бракує мітки: запропоновано {}, точність {:.0}%, знайдено {:.0}% з {} пропущених{}",
            proposed.len(),
            100.0 * p,
            100.0 * rec,
            lab.missing.len(),
            if bad.is_empty() {
                String::new()
            } else {
                format!("; хибні: {bad:?}")
            }
        );
        let on_unlabelled = proposed
            .iter()
            .filter(|(_, f)| !truth[*f].product && truth[*f].series != Some(100))
            .count();
        println!("    з них на пейзажах, скріншотах, вечірці: {on_unlabelled}");
        sum.entry("missing.p").or_default().push(p);
        sum.entry("missing.r").or_default().push(rec);
        sum.entry("missing.bg")
            .or_default()
            .push(on_unlabelled as f64);
        // extra
        let ex: BTreeSet<(String, usize)> = checks
            .iter()
            .filter(|c| c.ask == Ask::Extra)
            .flat_map(|c| c.files.iter().map(|&f| (c.label.clone(), f)))
            .collect();
        let eg = ex.intersection(&lab.wrong).count();
        println!(
            "  Зайва мітка: запропоновано {}, правильних {eg} з {} помилок",
            ex.len(),
            lab.wrong.len()
        );
        for c in checks.iter().filter(|c| c.ask == Ask::Extra) {
            println!(
                "    «{}» на {} файлах, схожі на «{}»",
                c.label,
                c.files.len(),
                c.other.clone().unwrap_or_default()
            );
        }
        sum.entry("extra.p")
            .or_default()
            .push(eg as f64 / ex.len().max(1) as f64);
        sum.entry("extra.r")
            .or_default()
            .push(eg as f64 / lab.wrong.len().max(1) as f64);
        // merge
        let merges: Vec<(String, String)> = checks
            .iter()
            .filter(|c| c.ask == Ask::Merge)
            .map(|c| (c.label.clone(), c.other.clone().unwrap_or_default()))
            .collect();
        let mg = merges
            .iter()
            .filter(|(a, b)| lab.same.contains(a) && lab.same.contains(b))
            .count();
        println!("  Злити мітки: {merges:?} (правильних {mg} з 1)");
        sum.entry("merge.right").or_default().push(mg as f64);
        sum.entry("merge.wrong")
            .or_default()
            .push((merges.len() - mg) as f64);
        // split
        let splits: Vec<String> = checks
            .iter()
            .filter(|c| c.ask == Ask::Split)
            .map(|c| c.label.clone())
            .collect();
        let sg = splits.iter().filter(|l| lab.lumps.contains(*l)).count();
        println!("  Розділити мітку: {splits:?} (правильних {sg} з 1)");
        sum.entry("split.right").or_default().push(sg as f64);
        sum.entry("split.wrong")
            .or_default()
            .push((splits.len() - sg) as f64);
        // client label: never asked from the look
        let client = checks
            .iter()
            .filter(|c| {
                c.label == "Замовлення Петренка"
                    || c.other.as_deref() == Some("Замовлення Петренка")
            })
            .count();
        println!("  Про мітку замовлення (вигляд її не знає): карток {client}");
        sum.entry("client.cards").or_default().push(client as f64);
        println!();
    }
    println!("СЕРЕДНЄ ЗА {} АРХІВАМИ:", seeds.len());
    for (k, v) in &sum {
        let m = v.iter().sum::<f64>() / v.len() as f64;
        if k.ends_with(".p") || k.ends_with(".r") {
            println!("  {k:<16} {:>5.1}%", 100.0 * m);
        } else {
            println!("  {k:<16} {m:>5.2}");
        }
    }
}

// ------------------------------------------------------------------ ways to combine all graphs

struct CombineRun {
    outings: Vec<usize>,
    pairs: Vec<Pair>,
    p: Vec<f64>,
    model: Model,
    levels: Levels,
    echoes: usize,
}

fn run_combine(
    facts: &[Facts],
    list: Option<Vec<Box<dyn Graph>>>,
    how: weigh::Combine,
    answers: &[weigh::Answer],
) -> CombineRun {
    let ev = fusion::events_with(facts, true, false, list, how, answers);
    let index: HashMap<&str, usize> = facts
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let groups: Vec<Vec<usize>> = ev
        .sessions
        .iter()
        .map(|ss| {
            ss.iter()
                .flat_map(|p| ev.groups[*p].iter())
                .map(|id| index[id.as_str()])
                .collect()
        })
        .collect();
    let pairs = union(&candidates(facts, None));
    let levels = fusion::levels(facts, &pairs, &ev.model.graphs);
    let p = ev.model.score(&levels);
    CombineRun {
        outings: labels_of(facts.len(), &groups),
        pairs,
        p,
        echoes: ev.echoes.len(),
        model: ev.model,
        levels,
    }
}

/// His answers on the pairs the program is least sure of (as dedupe asks): together = one shoot.
fn simulated_answers(
    facts: &[Facts],
    truth: &[Truth],
    run: &CombineRun,
    n: usize,
) -> Vec<weigh::Answer> {
    // half where the program is least sure, half spread over all candidate pairs (cards he happens to see)
    let mut order: Vec<usize> = (0..run.pairs.len()).collect();
    order.sort_by(|a, b| (run.p[*a] - 0.5).abs().total_cmp(&(run.p[*b] - 0.5).abs()));
    let mut chosen: Vec<usize> = order.into_iter().take(n / 2).collect();
    let step = (run.pairs.len() / (n - n / 2).max(1)).max(1);
    chosen.extend(
        (0..run.pairs.len())
            .step_by(step)
            .filter(|k| !chosen.contains(k))
            .take(n - n / 2)
            .collect::<Vec<_>>(),
    );
    chosen
        .into_iter()
        .map(|k| {
            let (a, b) = run.pairs[k];
            weigh::Answer {
                a: facts[a].id.clone(),
                b: facts[b].id.clone(),
                yes: truth[a].shoot == truth[b].shoot,
            }
        })
        .collect()
}

fn ablate() {
    let (facts, truth, _) = archive(7);
    let shoot: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot)).collect();
    let py = || graphs::python_event_graphs(false);
    let fam = |f: &str| -> Vec<Box<dyn Graph>> {
        let mut all = skrynia_graphs::fields::field_graphs();
        all.extend(skrynia_graphs::fields::calendar_graphs());
        all.into_iter().filter(|g| g.family() == f).collect()
    };
    let with = |extra: Vec<Box<dyn Graph>>| {
        let mut l = py();
        l.extend(extra);
        l
    };
    let mut lists: Vec<(String, Vec<Box<dyn Graph>>)> = vec![
        ("старі 8".into(), py()),
        ("+ пристрій".into(), with(vec![Box::new(graphs::Device)])),
        ("+ тип/роздільність/розмір".into(), with(fam("format"))),
        ("+ налаштування камери".into(), with(fam("shot"))),
        ("+ шкали календаря".into(), with(fam("calendar"))),
        ("нові (усі)".into(), graphs::event_graphs(false)),
    ];
    for g in fam("calendar") {
        let name = format!("+ лише «{}»", g.name());
        lists.push((name, with(vec![g])));
    }
    for (name, list) in lists {
        let run = run_combine(&facts, Some(list), weigh::Combine::SUM, &[]);
        let sc = pairwise(&run.outings, &shoot, &|_, _| true);
        println!("{name:<36} {sc}");
        if name == "нові (усі)" {
            print_table(&run.model, &run.levels);
            println!("prior {}", run.model.prior);
        }
    }
}

fn combine_report() {
    if std::env::var("ABLATE").is_ok() {
        ablate();
        return;
    }
    let seeds = [7u64, 11, 23];
    let names = [
        "A. як було: 8 графів, голоси додаються",
        "B. усі графи, голоси додаються",
        "C. усі графи + частки з архіву",
        "D. C + спільні сусіди",
        "E. D + 40 ваших відповідей",
        "F. D + 150 ваших відповідей",
        "G. усі графи + сусіди, без часток",
        "H. D + його мітки на третині зйомок",
        "I. D + мітки речей (як «Шрайк»)",
    ];
    let mut rows: Vec<Vec<[f64; 9]>> = vec![Vec::new(); names.len()];
    for seed in seeds {
        let (facts, truth, _) = archive(seed);
        let shoot: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot)).collect();
        let mut runs = vec![
            run_combine(
                &facts,
                Some(graphs::python_event_graphs(false)),
                weigh::Combine::SUM,
                &[],
            ),
            run_combine(&facts, None, weigh::Combine::SUM, &[]),
            run_combine(
                &facts,
                None,
                weigh::Combine {
                    shares: true,
                    neighbours: false,
                },
                &[],
            ),
            run_combine(&facts, None, weigh::Combine::ALL, &[]),
        ];
        let asked40 = simulated_answers(&facts, &truth, &runs[3], 40);
        let asked150 = simulated_answers(&facts, &truth, &runs[3], 150);
        runs.push(run_combine(&facts, None, weigh::Combine::ALL, &asked40));
        runs.push(run_combine(&facts, None, weigh::Combine::ALL, &asked150));
        runs.push(run_combine(
            &facts,
            None,
            weigh::Combine {
                shares: false,
                neighbours: true,
            },
            &[],
        ));
        // he labels a third of his shoots by hand (one label per shoot), no button pressed
        let mut by_shoot = facts.clone();
        for (f, t) in by_shoot.iter_mut().zip(&truth) {
            if t.shoot % 3 == 0 {
                f.user_labels.insert(format!("label:shoot{}", t.shoot));
            }
        }
        runs.push(run_combine(&by_shoot, None, weigh::Combine::ALL, &[]));
        // he labels things across shoots (a model of a bag), as in the label checks
        let mut by_thing = facts.clone();
        for (f, t) in by_thing.iter_mut().zip(&truth) {
            if let Some(th) = t.thing {
                f.user_labels.insert(format!("label:thing{th}"));
            }
        }
        runs.push(run_combine(&by_thing, None, weigh::Combine::ALL, &[]));
        for (k, run) in runs.iter().enumerate() {
            let sc = pairwise(&run.outings, &shoot, &|_, _| true);
            let same: Vec<bool> = run
                .pairs
                .iter()
                .map(|(a, b)| truth[*a].shoot == truth[*b].shoot)
                .collect();
            let c = calibration(&run.p, &same);
            let day: Vec<Option<usize>> = truth.iter().map(|t| Some(t.shoot_day)).collect();
            let sd = pairwise(&run.outings, &day, &|_, _| true);
            rows[k].push([
                sc.f1,
                c.ece,
                c.sure,
                c.sure_right,
                saturation(&run.model, &run.levels),
                run.echoes as f64,
                sd.f1,
                sc.p,
                sc.r,
            ]);
            if seed == seeds[0] && std::env::var("VERBOSE").is_ok() {
                println!("{} — частки:", names[k]);
                for (g, b) in run.model.graphs.iter().zip(&run.model.beta) {
                    print!("{}={:.2} ", g.name(), b);
                }
                println!();
            }
        }
    }
    println!("Архів-модель, 3 різні архіви, середнє. «±99» = частка пар, де програма впевнена понад 99%.");
    println!(
        "{:<44} {:>6} {:>6} {:>6} {:>9} {:>10} {:>6} {:>13} {:>14} {:>8}",
        "спосіб",
        "F1",
        "точн.",
        "повн.",
        "F1 по днях",
        "похибка",
        "±99",
        "з них вірних",
        "голоси ±95..99",
        "повтори"
    );
    for (k, name) in names.iter().enumerate() {
        let mean = |i: usize| rows[k].iter().map(|r| r[i]).sum::<f64>() / rows[k].len() as f64;
        println!(
            "{:<44} {:>5.0}% {:>5.0}% {:>5.0}% {:>8.0}% {:>9.0}% {:>5.0}% {:>12.0}% {:>13.0}% {:>8.0}",
            name,
            100.0 * mean(0),
            100.0 * mean(7),
            100.0 * mean(8),
            100.0 * mean(6),
            100.0 * mean(1),
            100.0 * mean(2),
            100.0 * mean(3),
            100.0 * mean(4),
            mean(5)
        );
    }
}

// ------------------------------------------------------------------ export for the clustering comparison

/// Writes, for each test archive, what another program needs to try other ways of grouping on the same
/// input: the right answers, the app's own groups, every file's look and the app's probability for every
/// pair of files (`EXPORT=<dir>`; see notes/clustering-compare.md).
fn export_for_clustering(dir: &str) {
    use std::io::Write;
    std::fs::create_dir_all(dir).unwrap();
    for seed in [7u64, 11, 23] {
        let (facts, truth, _) = archive(seed);
        let n = facts.len();
        let start = std::time::Instant::now();
        let ev = fusion::events(&facts, true, false);
        let app_events_ms = start.elapsed().as_secs_f64() * 1000.0;
        let index: HashMap<&str, usize> = facts
            .iter()
            .enumerate()
            .map(|(i, f)| (f.id.as_str(), i))
            .collect();
        let mut part = vec![-1i64; n];
        let mut outing = vec![-1i64; n];
        for (k, g) in ev.groups.iter().enumerate() {
            for id in g {
                part[index[id.as_str()]] = k as i64;
            }
        }
        for (o, s) in ev.sessions.iter().enumerate() {
            for k in s {
                for id in &ev.groups[*k] {
                    outing[index[id.as_str()]] = o as i64;
                }
            }
        }
        let start = std::time::Instant::now();
        let thing_groups = series::same_thing_parts(&facts);
        let app_thing_ms = start.elapsed().as_secs_f64() * 1000.0;
        let mut thing = vec![-1i64; n];
        for (k, g) in thing_groups.iter().enumerate() {
            for i in g {
                thing[*i] = k as i64;
            }
        }
        let mut f = std::fs::File::create(format!("{dir}/{seed}_files.tsv")).unwrap();
        writeln!(f, "i\tshoot\tshoot_day\tthing\tseries\tproduct\tt\tfolder\tcamera\tlat\tlon\tapp_part\tapp_outing\tapp_thing").unwrap();
        for i in 0..n {
            let t = &truth[i];
            let (lat, lon) = facts[i].gps.unwrap_or((f64::NAN, f64::NAN));
            writeln!(
                f,
                "{i}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{lat}\t{lon}\t{}\t{}\t{}",
                t.shoot,
                t.shoot_day,
                t.thing.map(|x| x as i64).unwrap_or(-1),
                t.series.map(|x| x as i64).unwrap_or(-1),
                t.product as u8,
                facts[i].t.unwrap_or(f64::NAN),
                facts[i].folders.first().cloned().unwrap_or_default(),
                facts[i].camera.clone().unwrap_or_default(),
                part[i],
                outing[i],
                thing[i]
            )
            .unwrap();
        }
        let mut look = Vec::with_capacity(n * DIM * 4);
        for fa in &facts {
            for x in fa.look.as_ref().unwrap() {
                look.extend_from_slice(&x.to_le_bytes());
            }
        }
        std::fs::write(format!("{dir}/{seed}_look.f32"), look).unwrap();
        let all: Vec<Pair> = (0..n)
            .flat_map(|i| (i + 1..n).map(move |j| (i, j)))
            .collect();
        let start = std::time::Instant::now();
        let p = ev.model.score(&fusion::levels(&facts, &all, &ev.model.graphs));
        let score_ms = start.elapsed().as_secs_f64() * 1000.0;
        let mut bytes = Vec::with_capacity(p.len() * 8);
        for x in &p {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        std::fs::write(format!("{dir}/{seed}_p.f64"), bytes).unwrap();
        std::fs::write(
            format!("{dir}/{seed}_meta.json"),
            serde_json::json!({"n": n, "dim": DIM, "app_events_ms": app_events_ms,
                "app_thing_ms": app_thing_ms, "score_all_pairs_ms": score_ms,
                "graphs": ev.model.graphs.iter().map(|g| g.name().to_string()).collect::<Vec<_>>()})
            .to_string(),
        )
        .unwrap();
        println!("seed {seed}: {n} files, {} pairs written to {dir}", p.len());
    }
}
