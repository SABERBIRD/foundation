//! Groups of possible duplicates for the user to review (`dups.py`). A refresh never puts a file in the trash
//! and never moves labels between files: the archive only proposes, the user decides.
//!
//! Byte-identical files are already one record (see [`crate::import`]); here the same picture saved again,
//! made smaller, turned, cropped or shot as a burst is found by what the reader stored: the pixel hash, the
//! difference hash (dHash), the size, the EXIF time and camera, and the CLIP vector when there is one.
//!
//! Finding the groups only reads, so it runs on a read-only connection and never holds the writer. Writing
//! the groups is one background job.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_labels::UNCERTAIN;
use skrynia_store::labels::{self, Assign, Scope};
use skrynia_store::{dumps, journal, Archive, Priority, Result, Writer};

use crate::names;
use crate::pytime;

/// dHash: bits out of 64 for a recompressed or smaller version.
pub const SIMILAR_MAX: u32 = 5;
/// A version has the same aspect ratio (±3 %).
pub const ASPECT_TOL: f64 = 0.03;
/// …and, with CLIP, almost the same look.
pub const CLIP_VERSION: f64 = 0.92;
/// The same frame (EXIF time to the second) cropped.
pub const SAME_SHOT_CLIP: f64 = 0.85;
pub const MIN_BITS: u32 = 8;
/// Seconds between neighbouring frames of a burst.
pub const BURST_GAP: f64 = 2.0;
/// Neighbouring frames of a burst look almost the same…
pub const BURST_CLIP: f64 = 0.93;
/// …and so does every frame with every other, so a slow change of scene does not chain into one group.
pub const BURST_CLIP_ALL: f64 = 0.90;
pub const MODEL: &str = "dups-v2";
pub const TITLE: &str = "Дублікати";
/// The CLIP model whose vectors are compared (`clip.model_name()`).
pub const CLIP_MODEL: &str = "clip:xlm-roberta-base-ViT-B-32";

/// How two files of a group are related.
pub const COPY: &str = "копія";
pub const VERSION: &str = "версія";
pub const BURST: &str = "серія";

fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn number(v: &SqlValue) -> Option<f64> {
    match v {
        SqlValue::Integer(i) => Some(*i as f64),
        SqlValue::Real(r) => Some(*r),
        _ => None,
    }
}

/// One file as the duplicate search sees it: what the reader stored for it.
#[derive(Debug, Clone, Default)]
pub struct FileRow {
    pub id: String,
    /// Hash of the pixels; `:rN` at the end when EXIF turns the picture.
    pub pixel_hash: String,
    /// Difference hash, 16 hex digits.
    pub dhash: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub taken_at: Option<String>,
    /// Where `taken_at` came from: `exif`, `filename` …
    pub date_source: Option<String>,
    /// The file's `extra` JSON (camera, subsec …).
    pub extra: Option<String>,
    /// The first origin's relative path.
    pub rel: Option<String>,
}

type Row = FileRow;

#[derive(Debug, Clone)]
struct Shot {
    camera: Value,
    taken: String,
    subsec: Value,
    series: Option<(String, u64)>,
}

fn extra_of(r: &Row) -> Map<String, Value> {
    match serde_json::from_str::<Value>(r.extra.as_deref().unwrap_or("{}")) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// `_shot`: what is known about the moment of taking: camera, EXIF time to the second, fractions of a
/// second, the number in a series of names.
fn shot(r: &Row) -> Option<Shot> {
    let taken = r.taken_at.as_deref().filter(|t| !t.is_empty())?;
    if r.date_source.as_deref() != Some("exif") {
        return None;
    }
    let ex = extra_of(r);
    let camera = ex.get("camera").filter(|c| py_truthy(c))?.clone();
    let file = r
        .rel
        .as_deref()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    Some(Shot {
        camera,
        taken: taken.chars().take(19).collect(),
        subsec: ex.get("subsec").cloned().unwrap_or(Value::Null),
        series: if stem.is_empty() {
            None
        } else {
            names::series(stem)
        },
    })
}

/// `_other_frame`: two different frames of the same camera: another time, other fractions of a second, or
/// neighbouring numbers in the same series of names (DSC_0277 / DSC_0278).
fn other_frame(a: Option<&Shot>, b: Option<&Shot>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    if a.camera != b.camera {
        return false;
    }
    if a.taken != b.taken {
        return true;
    }
    if py_truthy(&a.subsec) && py_truthy(&b.subsec) && a.subsec != b.subsec {
        return true;
    }
    matches!((&a.series, &b.series), (Some(sa), Some(sb)) if sa.0 == sb.0 && sa.1 != sb.1)
}

fn seconds(taken: &str) -> f64 {
    chrono::NaiveDateTime::parse_from_str(taken, "%Y-%m-%dT%H:%M:%S")
        .map(|d| pytime::naive_timestamp(&d))
        .unwrap_or(0.0)
}

fn parse_hash(h: &str) -> Option<u128> {
    if h.is_empty() || h.len() > 32 {
        return None;
    }
    u128::from_str_radix(h, 16).ok()
}

/// `images.hamming` on two dHash texts.
pub fn hamming(a: &str, b: &str) -> Option<u32> {
    Some((parse_hash(a)? ^ parse_hash(b)?).count_ones())
}

#[derive(Default)]
struct Dsu {
    parent: HashMap<String, String>,
}

impl Dsu {
    fn find(&mut self, x: &str) -> String {
        let mut x = x.to_string();
        self.parent.entry(x.clone()).or_insert_with(|| x.clone());
        loop {
            let p = self.parent[&x].clone();
            if p == x {
                return x;
            }
            let gp = self.parent[&p].clone();
            self.parent.insert(x.clone(), gp.clone());
            x = gp;
        }
    }

    fn union(&mut self, a: &str, b: &str) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            let (hi, lo) = if ra > rb { (ra, rb) } else { (rb, ra) };
            self.parent.insert(hi, lo);
        }
    }
}

struct Linker<'a> {
    dsu: Dsu,
    how: HashMap<String, &'static str>,
    /// Files the user said are not duplicates of each other: never put into one group.
    apart: &'a Apart,
    /// The files of each group by its root (kept only when `apart` has something).
    members: HashMap<String, Vec<String>>,
}

impl Linker<'_> {
    fn link(&mut self, a: &str, b: &str, kind: &'static str) {
        if !self.apart.is_empty() {
            let (ra, rb) = (self.dsu.find(a), self.dsu.find(b));
            if ra != rb {
                let ma = self.members.remove(&ra).unwrap_or_else(|| vec![ra.clone()]);
                let mb = self.members.remove(&rb).unwrap_or_else(|| vec![rb.clone()]);
                let clash = ma.iter().any(|x| {
                    self.apart
                        .get(x)
                        .is_some_and(|s| mb.iter().any(|y| s.contains(y)))
                });
                if clash {
                    self.members.insert(ra, ma);
                    self.members.insert(rb, mb);
                    return;
                }
                self.dsu.union(a, b);
                let mut all = ma;
                all.extend(mb);
                self.members.insert(self.dsu.find(a), all);
            }
        }
        self.dsu.union(a, b);
        for x in [a, b] {
            self.how.entry(x.to_string()).or_insert(kind);
        }
    }
}

/// CLIP vectors by file id.
pub type Vectors = HashMap<String, Vec<f32>>;

/// For each file, the files the user said are not its duplicates («Це не дублікати»).
pub type Apart = HashMap<String, HashSet<String>>;

fn dot(a: &[f32], b: &[f32]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum();
    f64::from(sum as f32)
}

/// One file of a group, with what deciding the main file needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub id: String,
    pub taken_at: Option<String>,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

/// The groups found: each one the files that are the same shot or frames of one burst.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Groups {
    pub groups: Vec<Vec<Member>>,
    /// How each file is related to its group: [`COPY`], [`VERSION`] or [`BURST`].
    pub how: HashMap<String, &'static str>,
    /// How sure the archive is about each group ([`crate::dupmodel::group_score`]), in the order of
    /// `groups`; empty when not worked out (then every group is asked about).
    pub scores: Vec<f64>,
}

fn load_rows(con: &Connection) -> Result<Vec<Row>> {
    let mut stmt = con.prepare(
        "SELECT id, pixel_hash, dhash, width, height, size, taken_at, date_source, extra, trashed_at,
                (SELECT rel FROM origins o WHERE o.file_id=files.id ORDER BY o.id LIMIT 1) AS rel
         FROM files WHERE pixel_hash IS NOT NULL AND json_extract(extra, '$.project') IS NULL
         AND (trashed_at IS NULL OR json_extract(extra, '$.dedupe') IS NOT NULL)",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Row {
            id: r.get(0)?,
            pixel_hash: r.get(1)?,
            dhash: r.get(2)?,
            width: number(&r.get::<_, SqlValue>(3)?),
            height: number(&r.get::<_, SqlValue>(4)?),
            taken_at: r.get(6)?,
            date_source: r.get(7)?,
            extra: r.get(8)?,
            rel: r.get(10)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `clip.vectors`: the CLIP vectors of files not in the trash. Like the Python code, vectors of different
/// lengths mean no vectors at all.
fn load_vectors(con: &Connection) -> Result<Vectors> {
    let model = if std::env::var("SKRYNIA_FAKE_CLIP").as_deref() == Ok("1") {
        "clip:fake"
    } else {
        CLIP_MODEL
    };
    let mut stmt = con.prepare(
        "SELECT e.file_id, e.vec FROM embeddings e JOIN files f ON f.id=e.file_id
         WHERE e.model=? AND f.trashed_at IS NULL",
    )?;
    let rows = stmt.query_map([model], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
    })?;
    let mut out = Vectors::new();
    let mut len = None;
    for row in rows {
        let (id, blob) = row?;
        let v: Vec<f32> = blob
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        if blob.len() % 4 != 0 || *len.get_or_insert(v.len()) != v.len() {
            return Ok(Vectors::new());
        }
        out.insert(id, v);
    }
    Ok(out)
}

/// `_groups`: the connected sets of "the same shot, or a frame of the same burst". `rows` in the order the
/// archive lists them; the order decides which file a group is named after and how files are related.
pub fn group_files(rows: &[Row], vecs: &Vectors) -> Groups {
    group_files_apart(rows, vecs, &Apart::new())
}

/// [`group_files`], keeping apart the files the user said are not duplicates of each other: a group never
/// holds such a pair, so a later real copy of one of them makes a new group with that file only.
pub fn group_files_apart(rows: &[Row], vecs: &Vectors, apart: &Apart) -> Groups {
    let shots: HashMap<&str, Option<Shot>> =
        rows.iter().map(|r| (r.id.as_str(), shot(r))).collect();
    let shot_of = |id: &str| shots.get(id).and_then(Option::as_ref);
    let mut l = Linker {
        dsu: Dsu::default(),
        how: HashMap::new(),
        apart,
        members: HashMap::new(),
    };

    // 1. the same pixels
    let mut by_px: IndexMap<&str, Vec<&str>> = IndexMap::new();
    for r in rows {
        by_px.entry(&r.pixel_hash).or_default().push(&r.id);
    }
    for ids in by_px.values() {
        for x in &ids[1..] {
            l.link(ids[0], x, COPY);
        }
    }
    // one row per picture: the last row with those pixels, in the place of the first
    let mut rep_map: IndexMap<&str, &Row> = IndexMap::new();
    for r in rows {
        rep_map.insert(&r.pixel_hash, r);
    }
    let reps: Vec<&Row> = rep_map.into_values().collect();

    // 2. the same pixels turned another way by EXIF
    let mut by_raw: IndexMap<&str, Vec<&str>> = IndexMap::new();
    for r in &reps {
        let raw = r.pixel_hash.split(':').next().unwrap_or("");
        by_raw.entry(raw).or_default().push(&r.id);
    }
    for ids in by_raw.values() {
        for x in &ids[1..] {
            l.link(ids[0], x, VERSION);
        }
    }

    // 3. recompressed or smaller: close dHash, the same proportions, the same look
    let good: Vec<(&Row, u128)> = reps
        .iter()
        .filter_map(|r| {
            let h = parse_hash(r.dhash.as_deref()?)?;
            let bits = h.count_ones();
            (MIN_BITS..=64 - MIN_BITS)
                .contains(&bits)
                .then_some((*r, h))
        })
        .collect();
    let mut bands: IndexMap<(u32, u8), Vec<(&Row, u128)>> = IndexMap::new();
    for &(r, h) in &good {
        for b in 0..8 {
            bands
                .entry((b, ((h >> (b * 8)) & 0xFF) as u8))
                .or_default()
                .push((r, h));
        }
    }
    let ratio = |r: &Row| match (r.width, r.height) {
        (Some(w), Some(h)) if h != 0.0 => w / h,
        _ => 0.0,
    };
    for bucket in bands.values() {
        if bucket.len() < 2 || bucket.len() > 500 {
            continue; // too common a band (flat colours)
        }
        for i in 0..bucket.len() {
            for j in i + 1..bucket.len() {
                let ((a, ha), (b, hb)) = (bucket[i], bucket[j]);
                if (ha ^ hb).count_ones() > SIMILAR_MAX
                    || other_frame(shot_of(&a.id), shot_of(&b.id))
                {
                    continue;
                }
                let (ra, rb) = (ratio(a), ratio(b));
                if ra == 0.0 || rb == 0.0 || (ra - rb).abs() / ra.max(rb) > ASPECT_TOL {
                    continue;
                }
                if let (Some(va), Some(vb)) = (vecs.get(&a.id), vecs.get(&b.id)) {
                    if dot(va, vb) < CLIP_VERSION {
                        continue;
                    }
                }
                l.link(&a.id, &b.id, VERSION);
            }
        }
    }

    // 4. the same frame (camera + EXIF time to the second), even cropped
    let mut by_shot: IndexMap<(String, String), Vec<&str>> = IndexMap::new();
    for r in &reps {
        if let Some(s) = shot_of(&r.id) {
            by_shot
                .entry((s.camera.to_string(), s.taken.clone()))
                .or_default()
                .push(&r.id);
        }
    }
    for ids in by_shot.values() {
        for i in 0..ids.len() {
            for j in i + 1..ids.len() {
                let (a, b) = (ids[i], ids[j]);
                if other_frame(shot_of(a), shot_of(b)) {
                    continue;
                }
                if let (Some(va), Some(vb)) = (vecs.get(a), vecs.get(b)) {
                    if dot(va, vb) < SAME_SHOT_CLIP {
                        continue;
                    }
                }
                l.link(a, b, VERSION);
            }
        }
    }

    // 5. a burst: neighbouring frames of the same camera up to 2 s apart that look almost the same.
    // Without CLIP no burst is made: time alone is not enough, people change pose within 2 s.
    let mut by_cam: IndexMap<String, Vec<(f64, &str)>> = IndexMap::new();
    for r in &reps {
        if let Some(s) = shot_of(&r.id) {
            if vecs.contains_key(&r.id) {
                by_cam
                    .entry(s.camera.to_string())
                    .or_default()
                    .push((seconds(&s.taken), &r.id));
            }
        }
    }
    for frames in by_cam.values_mut() {
        frames.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.1.cmp(b.1))
        });
        let mut run: Vec<(f64, &str)> = Vec::new();
        for &(t, fid) in frames.iter() {
            if let Some(&(last_t, last)) = run.last() {
                if t - last_t <= BURST_GAP
                    && dot(&vecs[fid], &vecs[last]) >= BURST_CLIP
                    && run
                        .iter()
                        .all(|(_, o)| dot(&vecs[fid], &vecs[*o]) >= BURST_CLIP_ALL)
                {
                    run.push((t, fid));
                    continue;
                }
            }
            close_run(&run, &mut l);
            run = vec![(t, fid)];
        }
        close_run(&run, &mut l);
    }

    let by_id: HashMap<&str, &Row> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut comp: IndexMap<String, Vec<&str>> = IndexMap::new();
    for r in rows {
        let root = l.dsu.find(&r.id);
        comp.entry(root).or_default().push(&r.id);
    }
    let groups = comp
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|g| {
            g.into_iter()
                .map(|id| {
                    let r = by_id[id];
                    Member {
                        id: id.to_string(),
                        taken_at: r.taken_at.clone(),
                        width: r.width,
                        height: r.height,
                    }
                })
                .collect()
        })
        .collect();
    Groups {
        groups,
        how: l.how,
        scores: Vec::new(),
    }
}

fn close_run(run: &[(f64, &str)], l: &mut Linker) {
    let Some(&(_, first)) = run.first() else {
        return;
    };
    for &(_, fid) in &run[1..] {
        if l.dsu.find(fid) != l.dsu.find(first) {
            l.link(first, fid, BURST);
        }
    }
}

/// Find the duplicate groups. Only reads; give it a read-only connection.
pub fn find_groups(con: &Connection) -> Result<Groups> {
    let rows = load_rows(con)?;
    let vecs = load_vectors(con)?;
    let apart = apart_map(&different_sets(con)?);
    Ok(group_files_apart(&rows, &vecs, &apart))
}

/// [`find_groups`] with how sure the model is about each group.
pub fn find_scored(con: &Connection, model: &crate::dupmodel::Model) -> Result<Groups> {
    let mut found = find_groups(con)?;
    let mut scores = Vec::with_capacity(found.groups.len());
    for g in &found.groups {
        let ids: Vec<String> = g.iter().map(|m| m.id.clone()).collect();
        if ids.iter().all(|i| found.how.get(i).copied() == Some(COPY)) {
            scores.push(1.0);
            continue;
        }
        let infos = crate::dupmodel::infos(con, &ids)?;
        scores.push(crate::dupmodel::group_score(model, &infos, &ids));
    }
    found.scores = scores;
    Ok(found)
}

const DIFFERENT: &str = "dups_different";

/// The sets of files the user said are not duplicates («Це не дублікати»), each as it was then.
pub fn different_sets(con: &Connection) -> Result<Vec<Vec<String>>> {
    let saved: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key=?", [DIFFERENT], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(match saved {
        Some(s) => serde_json::from_str(&s)?,
        None => Vec::new(),
    })
}

fn save_different(con: &Connection, sets: &[Vec<String>]) -> Result<()> {
    if sets.is_empty() {
        con.execute("DELETE FROM meta WHERE key=?", [DIFFERENT])?;
    } else {
        con.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
            [DIFFERENT, &dumps(&json!(sets))],
        )?;
    }
    Ok(())
}

/// Every pair inside one of `sets` is kept apart.
pub fn apart_map(sets: &[Vec<String>]) -> Apart {
    let mut out = Apart::new();
    for set in sets {
        for a in set {
            for b in set {
                if a != b {
                    out.entry(a.clone()).or_default().insert(b.clone());
                }
            }
        }
    }
    out
}

/// Whether the user said this file is not a duplicate of some other.
pub fn is_apart(con: &Connection, file_id: &str) -> Result<bool> {
    Ok(different_sets(con)?
        .iter()
        .any(|s| s.iter().any(|f| f == file_id)))
}

/// What a refresh did, in the Python form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshStats {
    pub groups: usize,
    /// Always 0: a refresh never puts a file in the trash.
    pub trashed: usize,
    /// Groups the user is asked to look at.
    pub ask: usize,
}

/// The groups the user said to keep as they are («Це навмисно» / «Лишити всі»): each set of files.
pub fn dismissed_sets(con: &Connection) -> Result<Vec<HashSet<String>>> {
    let saved: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='dups_keep_all'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let Some(saved) = saved else {
        return Ok(Vec::new());
    };
    let sets: Vec<Vec<String>> = serde_json::from_str(&saved)?;
    Ok(sets.into_iter().map(|s| s.into_iter().collect()).collect())
}

fn uncertain(con: &Connection) -> Result<String> {
    labels::label_id(con, "service", UNCERTAIN, None, None, None, Scope::Own)
}

/// `_propose`: ask the user about a group, unless he already said to keep all of these files.
fn propose(
    con: &Connection,
    lid: &str,
    active: &HashSet<String>,
    dismissed: &[HashSet<String>],
) -> Result<()> {
    if active.len() < 2 || dismissed.iter().any(|g| active.is_subset(g)) {
        return Ok(());
    }
    let unsure = uncertain(con)?;
    let mut ids: Vec<&String> = active.iter().collect();
    ids.sort();
    for fid in ids {
        labels::assign(
            con,
            fid,
            &unsure,
            "model",
            &Assign {
                model: "dups",
                confidence: 0.5,
                value: Some(json!({"дублі": lid, "чому": "можливий збіг — порівняй кадри"})),
                ..Assign::default()
            },
        )?;
    }
    Ok(())
}

/// Write the groups (the second half of `refresh`): runs inside one writer job. Whether a file is in the
/// trash is read again here, so a file the user has just trashed is not shown as the one to keep.
pub fn apply(con: &Connection, found: &Groups) -> Result<RefreshStats> {
    for t in ["copies", "similar"] {
        con.execute(
            "DELETE FROM label_statements WHERE source='model' AND label_id IN
             (SELECT id FROM label_details WHERE type=?)",
            [t],
        )?;
    }
    con.execute(
        "DELETE FROM label_statements WHERE source='model' AND model='dups'",
        [],
    )?;
    let mut used: HashSet<String> = HashSet::new();
    let dismissed = dismissed_sets(con)?;
    for (gi, group) in found.groups.iter().enumerate() {
        let mut members: Vec<&Member> = group.iter().collect();
        members.sort_by(|a, b| a.id.cmp(&b.id));
        // the name is the time of taking, not a file name (the user has no use for file names)
        let taken = members
            .iter()
            .map(|m| m.taken_at.as_deref().unwrap_or(""))
            .min()
            .unwrap_or("");
        let title = if taken.is_empty() {
            format!(
                "{TITLE} · {}",
                members[0].id.chars().take(8).collect::<String>()
            )
        } else {
            let short: String = taken.chars().take(16).collect();
            format!("{TITLE} · {}", short.replace('T', " "))
        };
        let mut lid = labels::label_id(con, "similar", &title, None, None, None, Scope::Own)?;
        if used.contains(&lid) {
            let alt = format!(
                "{title} ({})",
                members[0].id.chars().take(6).collect::<String>()
            );
            lid = labels::label_id(con, "similar", &alt, None, None, None, Scope::Own)?;
        }
        used.insert(lid.clone());
        let mut kept: HashSet<String> = HashSet::new();
        for m in &members {
            let trashed: Option<Option<String>> = con
                .query_row("SELECT trashed_at FROM files WHERE id=?", [&m.id], |r| {
                    r.get(0)
                })
                .optional()?;
            if matches!(trashed, Some(None)) {
                kept.insert(m.id.clone());
            }
        }
        // only a group the model is sure enough about is asked about
        if found
            .scores
            .get(gi)
            .is_none_or(|s| *s >= crate::dupmodel::THRESHOLD)
        {
            propose(con, &lid, &kept, &dismissed)?;
        }
        let area = |m: &Member| m.width.unwrap_or(0.0) * m.height.unwrap_or(0.0);
        let main = members
            .iter()
            .filter(|m| kept.is_empty() || kept.contains(&m.id))
            .max_by(|a, b| {
                area(a)
                    .partial_cmp(&area(b))
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| a.id.cmp(&b.id))
            })
            .map(|m| m.id.clone());
        for m in &members {
            let mut value = Map::new();
            value.insert(
                "як".into(),
                Value::from(found.how.get(&m.id).copied().unwrap_or(COPY)),
            );
            if main.as_deref() == Some(m.id.as_str()) {
                value.insert("головна".into(), Value::Bool(true));
            }
            labels::assign(
                con,
                &m.id,
                &lid,
                "model",
                &Assign {
                    model: MODEL,
                    confidence: 1.0,
                    value: Some(Value::Object(value)),
                    ..Assign::default()
                },
            )?;
        }
    }
    let old: Vec<String> = con
        .prepare("SELECT id FROM label_details WHERE type IN ('copies','similar')")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for lid in old {
        let has = con
            .query_row(
                "SELECT 1 FROM label_statements WHERE label_id=?",
                [&lid],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !used.contains(&lid) && !has {
            con.execute("DELETE FROM label_details WHERE id=?", [&lid])?;
        }
    }
    let ask: i64 = con.query_row(
        "SELECT COUNT(DISTINCT json_extract(value,'$.дублі')) FROM label_statements WHERE model='dups'",
        [],
        |r| r.get(0),
    )?;
    Ok(RefreshStats {
        groups: found.groups.len(),
        trashed: 0,
        ask: ask as usize,
    })
}

/// `refresh`: rebuild the duplicate groups. Files the user put in the trash himself are left out; those
/// that went to the trash as duplicates stay in (for the service page).
pub fn refresh(writer: &Writer) -> Result<RefreshStats> {
    let reader = Archive::reader(writer.path())?;
    let data = writer.path().parent().unwrap_or(std::path::Path::new("."));
    let model = crate::dupmodel::Model::load(data);
    let found = find_scored(&reader, &model)?;
    drop(reader);
    writer
        .submit(Priority::Background, move |con| apply(con, &found))
        .wait()
}

/// `keep_flag`: the user keeps this file; it is no longer offered as a duplicate to remove.
pub fn keep_flag(con: &Connection, file_id: &str) -> Result<()> {
    let raw: Option<String> =
        con.query_row("SELECT extra FROM files WHERE id=?", [file_id], |r| {
            r.get(0)
        })?;
    let mut ex = match serde_json::from_str::<Value>(raw.as_deref().unwrap_or("{}"))? {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    ex.insert("keep".into(), Value::Bool(true));
    ex.shift_remove("dedupe");
    con.execute(
        "UPDATE files SET extra=? WHERE id=?",
        params![dumps(&Value::Object(ex)), file_id],
    )?;
    Ok(())
}

/// `keep_all`: «Лишити всі». The group is remembered and not offered again.
pub fn keep_all(con: &Connection, label: &str) -> Result<()> {
    let mut members: Vec<String> = con
        .prepare(
            "SELECT fl.file_id FROM label_statements fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND f.trashed_at IS NULL",
        )?
        .query_map([label], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    members.sort();
    let saved: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='dups_keep_all'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    let mut sets: Vec<Value> = match saved {
        Some(s) => serde_json::from_str(&s)?,
        None => Vec::new(),
    };
    sets.push(json!(members));
    let keep_from = sets.len().saturating_sub(2000);
    let sets = Value::Array(sets.split_off(keep_from));
    con.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('dups_keep_all', ?)",
        [dumps(&sets)],
    )?;
    let unsure = uncertain(con)?;
    con.execute(
        "DELETE FROM label_statements WHERE label_id=? AND source='model' AND model='dups'
         AND json_extract(value,'$.дублі')=?",
        params![unsure, label],
    )?;
    let mut data = Map::new();
    data.insert("files".into(), json!(members));
    journal::log(
        con,
        "keep-all",
        "label",
        &Value::from(label),
        Some(&data),
        None,
        Some(1),
    )
}

/// The files of a group still in the archive.
pub fn active_members(con: &Connection, label: &str) -> Result<Vec<String>> {
    let mut members: Vec<String> = con
        .prepare(
            "SELECT DISTINCT fl.file_id FROM label_statements fl JOIN files f ON f.id=fl.file_id
             WHERE fl.label_id=? AND f.trashed_at IS NULL",
        )?
        .query_map([label], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    members.sort();
    Ok(members)
}

/// «Це не дублікати»: the detector was wrong. The files stay as they are; the set is remembered as
/// different, so these files are never proposed together again (a later real copy of one of them makes
/// a new group with that file only). The group leaves «Пропозиції» at once and goes to no other tab; its
/// files in the bin, if any, still show under «Видалені». Returns the files of the set.
pub fn not_dups(con: &Connection, label: &str) -> Result<Vec<String>> {
    let members = active_members(con, label)?;
    if members.len() < 2 {
        return Ok(members);
    }
    let mut sets = different_sets(con)?;
    if !sets.contains(&members) {
        sets.push(members.clone());
    }
    let keep_from = sets.len().saturating_sub(2000);
    save_different(con, &sets[keep_from..])?;
    let unsure = uncertain(con)?;
    con.execute(
        "DELETE FROM label_statements WHERE label_id=? AND source='model' AND model='dups'
         AND json_extract(value,'$.дублі')=?",
        params![unsure, label],
    )?;
    for f in &members {
        con.execute(
            "DELETE FROM label_statements WHERE label_id=? AND file_id=? AND source='model'",
            params![label, f],
        )?;
    }
    let left = con
        .query_row(
            "SELECT 1 FROM label_statements WHERE label_id=? LIMIT 1",
            [label],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !left {
        con.execute("DELETE FROM label_details WHERE id=?", [label])?;
    }
    let mut data = Map::new();
    data.insert("files".into(), json!(members));
    journal::log(
        con,
        "not-dups",
        "label",
        &Value::from(label),
        Some(&data),
        None,
        Some(1),
    )?;
    Ok(members)
}

/// «Знову шукати дублі»: take back «Це не дублікати» for this file. Returns whether anything changed;
/// the groups come back with the next refresh.
pub fn search_again(con: &Connection, file_id: &str) -> Result<bool> {
    let sets = different_sets(con)?;
    let left: Vec<Vec<String>> = sets
        .iter()
        .map(|s| s.iter().filter(|f| *f != file_id).cloned().collect::<Vec<_>>())
        .filter(|s| s.len() >= 2)
        .collect();
    if left == sets {
        return Ok(false);
    }
    save_different(con, &left)?;
    journal::log(
        con,
        "search-dups-again",
        "file",
        &Value::from(file_id),
        None,
        None,
        Some(1),
    )?;
    Ok(true)
}
