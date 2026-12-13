//! The facts of every file in one record (Python: `skrynia/facts.py`). Every graph reads the same record
//! and no graph touches the database.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
use regex::Regex;
use rusqlite::{params_from_iter, Connection};
use serde_json::Value;

use skrynia_store::Result;

/// Date sources that carry a real clock (they know the moment, not just the day).
pub const RELIABLE: [&str; 4] = ["user", "exif", "video", "email"];

/// The CLIP model whose vectors are read as "how a picture looks".
pub fn clip_model_name() -> &'static str {
    if std::env::var("SKRYNIA_FAKE_CLIP").as_deref() == Ok("1") {
        "clip:fake"
    } else {
        "clip:xlm-roberta-base-ViT-B-32"
    }
}

/// The kinds of picture the CLIP prompts tell apart (Python: `clip.KINDS`).
pub const KINDS: [&str; 5] = [
    "фото",
    "скріншот",
    "цифровий малюнок",
    "ескіз на папері",
    "документ",
];

/// One file. `None` means unknown: a graph then says "don't know".
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub id: String,
    pub size: Option<i64>,
    pub ext: String,
    pub kind: Option<String>,
    pub w: Option<i64>,
    pub h: Option<i64>,
    pub t: Option<f64>,
    pub t_src: Option<String>,
    pub dates: BTreeMap<String, Option<f64>>,
    pub camera: Option<String>,
    pub gps: Option<(f64, f64)>,
    pub paths: Vec<String>,
    pub folders: Vec<String>,
    pub names: Vec<String>,
    pub seqs: Vec<(String, i128)>,
    pub pixel: Option<String>,
    pub dhash: Option<String>,
    pub colours: BTreeMap<String, f64>,
    pub sharp: Option<f64>,
    pub contrast: Option<f64>,
    pub brightness: Option<f64>,
    pub look: Option<Vec<f32>>,
    pub kind_pic: Option<String>,
    pub arrivals: BTreeSet<(i64, String)>,
    pub people: Option<bool>,
    /// Labels the user endorsed on this file (filled by the same-thing question only).
    pub user_labels: BTreeSet<String>,
    /// How the picture was taken, as read from EXIF (exposure, aperture, ISO, lens …).
    pub shot: BTreeMap<String, Field>,
}

/// One read value: a number or a name. Its type decides how a graph compares it.
#[derive(Debug, Clone, PartialEq)]
pub enum Field {
    Number(f64),
    Name(String),
}

impl Facts {
    pub fn reliable(&self) -> bool {
        self.t_src.as_deref().is_some_and(|s| RELIABLE.contains(&s))
    }
}

/// Seconds since the epoch of a stored date, read in the local time zone as Python's naive
/// `datetime.fromisoformat(iso[:19]).timestamp()` does.
pub fn timestamp(iso: &str) -> Option<f64> {
    let head: String = iso.chars().take(19).collect();
    let naive = [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(&head, f).ok())
    .or_else(|| {
        NaiveDate::parse_from_str(&head, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
    })?;
    let local = Local.from_local_datetime(&naive);
    let moment = local.earliest().or_else(|| local.latest())?;
    Some(moment.timestamp() as f64 + moment.timestamp_subsec_nanos() as f64 / 1e9)
}

/// `(prefix, number)` of a camera-style name: "DSC0101.JPG" → ("dsc", 101).
pub fn name_sequence(name: &str) -> Option<(String, i128)> {
    static SEQ: OnceLock<Regex> = OnceLock::new();
    let seq = SEQ.get_or_init(|| Regex::new(r"^(.*?)(\d{2,})(\D*)$").unwrap());
    let stem = match name.rfind('.') {
        Some(k) => &name[..k],
        None => name,
    };
    let m = seq.captures(stem)?;
    let mut number: i128 = 0;
    for c in m[2].chars() {
        number = number
            .checked_mul(10)?
            .checked_add(c.to_digit(10)? as i128)?;
    }
    Some((m[1].to_lowercase(), number))
}

fn folder_of(rel: &str) -> String {
    match rel.rfind('/') {
        Some(k) => rel[..k].to_string(),
        None => String::new(),
    }
}

/// How the facts are read.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    /// Only these files (all files not in the bin when `None`).
    pub ids: Option<Vec<String>>,
    pub include_sensitive: bool,
    /// The CLIP model whose vectors count as looks.
    pub clip_model: String,
}

impl Default for LoadOptions {
    fn default() -> Self {
        LoadOptions {
            ids: None,
            include_sensitive: true,
            clip_model: clip_model_name().to_string(),
        }
    }
}

/// Facts of all files not in the bin, in a stable order (by id).
pub fn load(con: &Connection, options: &LoadOptions) -> Result<Vec<Facts>> {
    let mut sql = String::from(
        "SELECT f.id, f.size, f.ext, f.kind, f.width, f.height, f.taken_at, f.date_source, f.pixel_hash, \
         f.dhash, f.extra FROM files f WHERE f.trashed_at IS NULL",
    );
    if !options.include_sensitive {
        sql.push_str(" AND f.sensitive=0");
    }
    let ids = options.ids.clone().unwrap_or_default();
    if options.ids.is_some() {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        sql.push_str(&format!(
            " AND f.id IN ({})",
            vec!["?"; ids.len()].join(",")
        ));
    }
    sql.push_str(" ORDER BY f.id");

    let mut origins: HashMap<String, Vec<(String, Option<String>, Option<i64>)>> = HashMap::new();
    {
        let mut st =
            con.prepare("SELECT file_id, rel, mtime, batch_id FROM origins ORDER BY id")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            origins
                .entry(r.get(0)?)
                .or_default()
                .push((r.get(1)?, r.get(2)?, r.get(3)?));
        }
    }
    let mut colours: HashMap<String, BTreeMap<String, f64>> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT fl.file_id, l.name, fl.confidence FROM label_statements fl \
             JOIN label_details l ON l.id=fl.label_id JOIN label_details p ON p.id=l.parent_id \
             WHERE p.type='facet' AND p.name='Колір' AND fl.sign=1",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            colours
                .entry(r.get(0)?)
                .or_default()
                .insert(r.get(1)?, r.get(2)?);
        }
    }
    let mut looks: HashMap<String, Option<Vec<f32>>> = HashMap::new();
    {
        let mut st = con.prepare("SELECT file_id, vec FROM embeddings WHERE model=?")?;
        let mut rows = st.query([&options.clip_model])?;
        while let Some(r) = rows.next()? {
            let blob: Vec<u8> = r.get(1)?;
            let v: Vec<f32> = blob
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            let norm = v
                .iter()
                .map(|x| (*x as f64) * (*x as f64))
                .sum::<f64>()
                .sqrt() as f32;
            let look = if norm != 0.0 {
                Some(v.iter().map(|x| x / norm).collect())
            } else {
                None
            };
            looks.insert(r.get(0)?, look);
        }
    }
    let kinds = kind_prompts(con, &options.clip_model)?;
    let mut people: HashMap<String, bool> = HashMap::new();
    {
        let mut st = con.prepare(
            "SELECT file_id, json_extract(data,'$.present') FROM results \
             WHERE step='people-present' AND model='opencv-hog-person' AND status='ok' \
             AND json_type(data,'$.present') IN ('true','false')",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            people.insert(r.get(0)?, r.get::<_, i64>(1)? != 0);
        }
    }

    let mut st = con.prepare(&sql)?;
    let mut rows = st.query(params_from_iter(ids.iter()))?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let id: String = r.get(0)?;
        let extra: Option<String> = r.get(10)?;
        let ex: Value =
            serde_json::from_str(extra.as_deref().unwrap_or("{}")).unwrap_or(Value::Null);
        let truthy_str = |key: &str| {
            ex.get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let ors = origins.remove(&id).unwrap_or_default();
        let rels: Vec<String> = ors.iter().map(|o| o.0.clone()).collect();
        let mut dates = BTreeMap::new();
        for src in ["exif", "filename", "user"] {
            if let Some(d) = truthy_str(&format!("date_{src}")) {
                dates.insert(src.to_string(), timestamp(d));
            }
        }
        let mtimes: Vec<Option<f64>> = ors
            .iter()
            .filter_map(|o| o.1.as_deref().filter(|s| !s.is_empty()))
            .map(timestamp)
            .collect();
        if mtimes.iter().any(|x| x.is_some_and(|v| v != 0.0)) {
            let least = mtimes
                .iter()
                .flatten()
                .filter(|v| **v != 0.0)
                .cloned()
                .fold(f64::INFINITY, f64::min);
            dates.insert("mtime".to_string(), Some(least));
        }
        let taken: Option<String> = r.get(6)?;
        let source: Option<String> = r.get(7)?;
        let taken = taken.filter(|s| !s.is_empty());
        let source = source.filter(|s| !s.is_empty());
        if let (Some(src), Some(tk)) = (&source, &taken) {
            if !dates.contains_key(src) {
                dates.insert(src.clone(), timestamp(tk));
            }
        }
        let names: Vec<String> = rels
            .iter()
            .map(|x| x.rsplit('/').next().unwrap_or("").to_string())
            .collect();
        let quality = ex.get("quality");
        let q = |key: &str| quality.and_then(|v| v.get(key)).and_then(Value::as_f64);
        let gps = ex
            .get("gps")
            .and_then(Value::as_array)
            .filter(|a| a.len() >= 2)
            .and_then(|a| Some((a[0].as_f64()?, a[1].as_f64()?)));
        let folders: BTreeSet<String> = rels.iter().map(|x| folder_of(x)).collect();
        let ext: Option<String> = r.get(2)?;
        let look = looks.get(&id).cloned().flatten();
        let kind_pic = match (&kinds, &look) {
            (Some(kinds), Some(v)) => nearest_kind(kinds, v),
            _ => None,
        };
        out.push(Facts {
            size: r.get(1)?,
            ext: ext
                .unwrap_or_default()
                .to_lowercase()
                .trim_start_matches('.')
                .to_string(),
            kind: r.get(3)?,
            w: r.get(4)?,
            h: r.get(5)?,
            t: match (&taken, source.as_deref()) {
                (Some(tk), s) if s != Some("import") => timestamp(tk),
                _ => None,
            },
            t_src: source,
            dates,
            camera: truthy_str("camera").map(str::to_string),
            gps,
            folders: folders.into_iter().collect(),
            seqs: names.iter().filter_map(|n| name_sequence(n)).collect(),
            names,
            paths: rels,
            pixel: r.get::<_, Option<String>>(8)?.filter(|s| !s.is_empty()),
            dhash: r.get::<_, Option<String>>(9)?.filter(|s| !s.is_empty()),
            colours: colours.remove(&id).unwrap_or_default(),
            sharp: q("sharp"),
            contrast: q("contrast"),
            brightness: q("brightness"),
            arrivals: ors
                .iter()
                .filter_map(|o| o.2.map(|b| (b, folder_of(&o.0))))
                .collect(),
            people: people.get(&id).copied(),
            look,
            kind_pic,
            user_labels: BTreeSet::new(),
            shot: ex
                .get("shot")
                .and_then(Value::as_object)
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, v)| {
                            let f = match v {
                                Value::Number(n) => Field::Number(n.as_f64()?),
                                Value::String(s) if !s.is_empty() => Field::Name(s.clone()),
                                _ => return None,
                            };
                            Some((k.clone(), f))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            id,
        });
    }
    Ok(out)
}

/// `{kind: text vector}` kept in meta by the worker for the current model, in stored order.
fn kind_prompts(con: &Connection, model: &str) -> Result<Option<Vec<(String, Vec<f32>)>>> {
    let row: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key='clip_kinds'", [], |r| {
            r.get(0)
        })
        .ok();
    let Some(row) = row else { return Ok(None) };
    let d: Value = serde_json::from_str(&row)?;
    if d.get("model").and_then(Value::as_str) != Some(model) {
        return Ok(None);
    }
    let Some(kinds) = d.get("kinds").and_then(Value::as_object) else {
        return Ok(None);
    };
    let names: BTreeSet<&str> = kinds.keys().map(String::as_str).collect();
    if names != KINDS.iter().copied().collect() {
        return Ok(None);
    }
    Ok(Some(
        kinds
            .iter()
            .map(|(k, v)| {
                let vec = v
                    .as_array()
                    .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
                    .unwrap_or_default();
                (k.clone(), vec)
            })
            .collect(),
    ))
}

fn nearest_kind(kinds: &[(String, Vec<f32>)], look: &[f32]) -> Option<String> {
    let mut best: Option<(f32, &str)> = None;
    for (name, prompt) in kinds {
        let score: f32 = prompt.iter().zip(look).map(|(a, b)| a * b).sum();
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, name));
        }
    }
    best.map(|(_, n)| n.to_string())
}

/// Facts for the same-thing question: files the user may see, with the labels the user endorsed
/// (Python: `fusion.Question.load`).
pub fn load_with_user_labels(con: &Connection, user_id: i64) -> Result<Vec<Facts>> {
    let options = LoadOptions {
        include_sensitive: false,
        ..LoadOptions::default()
    };
    let mut facts = load(con, &options)?;
    fill_user_labels(con, &mut facts, user_id)?;
    Ok(facts)
}

/// Puts on each file the labels the user endorsed (their graphs vote in the event question too).
pub fn fill_user_labels(con: &Connection, facts: &mut [Facts], user_id: i64) -> Result<()> {
    let mut endorsed: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut st = con.prepare(
        "SELECT s.file_id,s.label_id FROM trusted_label_statements s JOIN labels l ON l.id=s.label_id \
         WHERE s.value>0 AND s.user_id=?1 AND (l.level='shared' OR l.author IS NULL OR l.author=?1)",
    )?;
    let mut rows = st.query([user_id])?;
    while let Some(r) = rows.next()? {
        endorsed.entry(r.get(0)?).or_default().insert(r.get(1)?);
    }
    for f in facts.iter_mut() {
        f.user_labels = endorsed.remove(&f.id).unwrap_or_default();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_names_give_their_sequence() {
        assert_eq!(name_sequence("DSC0101.JPG"), Some(("dsc".into(), 101)));
        assert_eq!(name_sequence("IMG_20210506_1.jpg"), None);
        assert_eq!(
            name_sequence("IMG_20210506_12.jpg"),
            Some(("img_20210506_".into(), 12))
        );
        assert_eq!(name_sequence("photo.jpg"), None);
        assert_eq!(name_sequence("a7.jpg"), None);
    }
}
