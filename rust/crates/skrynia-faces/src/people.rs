//! The same-person question between faces, the groups proposed from it, and the user's own statements.
//!
//! - **Levels.** Two faces are compared by the cosine of their embeddings, with the embedding model's levels
//!   ([`Levels`]): "almost surely the same person", "probably", "perhaps", "different". On an archive with
//!   many faces the levels are raised so that at most 1 random pair in 1000 counts as "probably" (an archive
//!   of one family has more alike faces than the test set the levels came from); they are never lowered.
//! - **Groups.** Faces join a group only when they are "probably" alike on average with every face already in
//!   it (average linkage), never by a chain of single look-alikes, and never against a statement of the user.
//!   A group is only a proposal: "these may be one person".
//! - **The user's statements.** He names a group or some faces («Мама»): each file gets the person label as
//!   his own statement, with the faces it is about in its properties. He says a face is not that person, or
//!   that two faces are two people: kept in meta `face_decisions` and never overridden. Faces are referred to
//!   by file and box, so a statement survives a newer model.
//! - **Proposals.** In a group with a named face, the other faces are proposed for that person, each with its
//!   reasons (which named faces it is like, and how much). An unnamed group that is "perhaps" like a named
//!   person gets that person as a hint. Nothing is ever named or merged by the archive.
//!
//! Everything derived is kept in meta `face_groups` and rebuilt by [`refresh`].

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_graphs::rng::NumpyRng;
use skrynia_store::journal;
use skrynia_store::labels::{self, Assign, Scope};
use skrynia_store::{dumps, Priority, Result, Writer};

use crate::detect::overlap;
use crate::engine::Levels;
use crate::job::KIND;

/// Meta key of the groups and proposals.
pub const GROUPS: &str = "face_groups";
/// Meta key of the user's statements that are about faces, not files.
pub const DECISIONS: &str = "face_decisions";
/// Faces smaller than this (box side, picture pixels) are described but not grouped: too few pixels to tell
/// people apart.
pub const MIN_GROUP_SIDE: f32 = 32.0;
/// A statement about a face matches a face of a newer reading of the picture when the boxes overlap this much.
const SAME_BOX: f32 = 0.5;

/// A face: which file, which face in the newest reading of that file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceKey {
    pub file: String,
    pub index: usize,
}

/// A described face.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceRow {
    pub key: FaceKey,
    pub bbox: [f32; 4],
    pub embedding: Vec<f32>,
    pub score: f32,
    pub sharp: f32,
}

impl FaceRow {
    fn side(&self) -> f32 {
        self.bbox[2].min(self.bbox[3])
    }
}

fn floats(v: &Value) -> Vec<f32> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_f64)
                .map(|x| x as f32)
                .collect()
        })
        .unwrap_or_default()
}

fn bbox(v: &Value) -> Option<[f32; 4]> {
    let f = floats(v);
    (f.len() == 4).then(|| [f[0], f[1], f[2], f[3]])
}

/// The faces of the archive's files (not in the trash) read by one model.
pub fn load(con: &Connection, model: &str) -> Result<Vec<FaceRow>> {
    let mut st = con.prepare(
        "SELECT r.file_id, r.data FROM results r JOIN files f ON f.id=r.file_id
         WHERE r.step=? AND r.model=? AND r.status='ok' AND f.trashed_at IS NULL ORDER BY r.file_id",
    )?;
    let rows: Vec<(String, String)> = st
        .query_map(params![KIND, model], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (file, data) in rows {
        let Ok(v) = serde_json::from_str::<Value>(&data) else {
            continue;
        };
        for (index, f) in v["faces"].as_array().into_iter().flatten().enumerate() {
            let (Some(b), embedding) = (bbox(&f["box"]), floats(&f["embedding"])) else {
                continue;
            };
            if embedding.is_empty() {
                continue;
            }
            out.push(FaceRow {
                key: FaceKey {
                    file: file.clone(),
                    index,
                },
                bbox: b,
                embedding,
                score: f["score"].as_f64().unwrap_or(0.0) as f32,
                sharp: f["sharp"].as_f64().unwrap_or(0.0) as f32,
            });
        }
    }
    Ok(out)
}

/// The model whose faces are grouped: the one that read the most files.
pub fn main_model(con: &Connection) -> Result<Option<String>> {
    Ok(con
        .query_row(
            "SELECT model FROM results WHERE step=? AND status='ok' GROUP BY model
             ORDER BY count(*) DESC, model LIMIT 1",
            [KIND],
            |r| r.get(0),
        )
        .optional()?)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn quantile(values: &mut [f32], q: f64) -> f32 {
    values.sort_by(f32::total_cmp);
    let pos = q * (values.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    let t = (pos - lo as f64) as f32;
    values[lo] * (1.0 - t) + values[hi] * t
}

/// The model's levels, raised for this archive when random pairs of faces from different files are often
/// this alike (at most 1 pair in 1000 may be "probably the same", 1 in 100 "perhaps"). Needs 50 faces.
pub fn calibrate(levels: Levels, faces: &[FaceRow]) -> Levels {
    if faces.len() < 50 {
        return levels;
    }
    let idx: Vec<usize> = (0..faces.len()).collect();
    let mut rng = NumpyRng::new(11);
    let a = rng.choice(&idx, 20_000);
    let b = rng.choice(&idx, 20_000);
    let mut sims: Vec<f32> = a
        .iter()
        .zip(&b)
        .filter(|(x, y)| faces[**x].key.file != faces[**y].key.file)
        .map(|(x, y)| cosine(&faces[*x].embedding, &faces[*y].embedding))
        .collect();
    if sims.len() < 1000 {
        return levels;
    }
    let same = levels.same.max(quantile(&mut sims, 0.999));
    let maybe = levels.maybe.max(quantile(&mut sims, 0.99)).min(same);
    Levels {
        sure: levels.sure.max(same),
        same,
        maybe,
    }
}

// ------------------------------------------------------------------ the user's statements

/// A face as a statement refers to it: the file and the box (and the face's place in the reading it saw).
fn face_ref(file: &str, index: usize, b: &[f32; 4]) -> Value {
    json!({"file": file, "index": index, "box": b.iter().map(|v| f64::from(*v)).collect::<Vec<_>>()})
}

/// Which current face a statement means: the same box in the same file (or, without a box, the same index).
fn resolve(
    faces_by_file: &HashMap<&str, Vec<usize>>,
    faces: &[FaceRow],
    r: &Value,
) -> Option<usize> {
    let file = r["file"].as_str()?;
    let candidates = faces_by_file.get(file)?;
    match bbox(&r["box"]) {
        Some(b) => candidates
            .iter()
            .map(|i| (*i, overlap(&faces[*i].bbox, &b)))
            .filter(|(_, o)| *o >= SAME_BOX)
            .max_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _)| i),
        None => {
            let index = r["index"].as_u64()? as usize;
            candidates
                .iter()
                .copied()
                .find(|i| faces[*i].key.index == index)
        }
    }
}

/// What the user said about faces, resolved to the current faces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Statements {
    /// Faces he named: face position → person label.
    pub named: BTreeMap<usize, String>,
    /// "This face is not this person": face position → labels.
    pub not: BTreeMap<usize, BTreeSet<String>>,
    /// "These two are different people".
    pub apart: BTreeSet<(usize, usize)>,
}

fn read_decisions(con: &Connection) -> Result<Map<String, Value>> {
    let raw: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key=?", [DECISIONS], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default())
}

fn write_decisions(con: &Connection, d: &Map<String, Value>) -> Result<()> {
    con.execute(
        "INSERT INTO meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![DECISIONS, dumps(&Value::Object(d.clone()))],
    )?;
    Ok(())
}

/// The user's statements about the given faces.
pub fn statements(con: &Connection, faces: &[FaceRow]) -> Result<Statements> {
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, f) in faces.iter().enumerate() {
        by_file.entry(f.key.file.as_str()).or_default().push(i);
    }
    let mut out = Statements::default();
    let mut st = con.prepare(
        "SELECT label_id, properties FROM file_labels
         WHERE provenance='user' AND value>0 AND properties LIKE '%\"faces\"%'",
    )?;
    let rows: Vec<(String, Option<String>)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (label, props) in rows {
        let Some(v) = props.and_then(|p| serde_json::from_str::<Value>(&p).ok()) else {
            continue;
        };
        for r in v["faces"].as_array().into_iter().flatten() {
            if let Some(i) = resolve(&by_file, faces, r) {
                out.named.insert(i, label.clone());
            }
        }
    }
    let d = read_decisions(con)?;
    for n in d.get("not").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(i), Some(label)) = (resolve(&by_file, faces, &n["face"]), n["label"].as_str())
        {
            out.not.entry(i).or_default().insert(label.to_string());
        }
    }
    for pair in d
        .get("apart")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(a), Some(b)) = (
            resolve(&by_file, faces, &pair[0]),
            resolve(&by_file, faces, &pair[1]),
        ) else {
            continue;
        };
        if a != b {
            out.apart.insert((a.min(b), a.max(b)));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------ groups

/// A proposed group of faces.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Positions in the faces, the user's named ones first, then the most alike.
    pub faces: Vec<usize>,
    /// The person the user named in this group, if any.
    pub person: Option<String>,
}

struct Cluster {
    members: Vec<usize>,
    person: Option<String>,
    not: BTreeSet<String>,
}

fn mean_similarity(faces: &[FaceRow], a: &[usize], b: &[usize]) -> f32 {
    let mut sum = 0f64;
    for i in a {
        for j in b {
            sum += f64::from(cosine(&faces[*i].embedding, &faces[*j].embedding));
        }
    }
    (sum / (a.len() * b.len()).max(1) as f64) as f32
}

/// The groups: faces large enough to tell apart, joined by average likeness of at least `levels.same`, never
/// against the user's statements (faces he named one person start together; two people, a face that is not
/// that person, two faces that are two people are never joined).
pub fn group(faces: &[FaceRow], levels: &Levels, said: &Statements) -> Vec<Group> {
    let usable: Vec<usize> = (0..faces.len())
        .filter(|i| faces[*i].side() >= MIN_GROUP_SIDE || said.named.contains_key(i))
        .collect();
    let mut owner: HashMap<usize, usize> = HashMap::new();
    let mut clusters: Vec<Option<Cluster>> = Vec::new();
    let mut by_person: HashMap<&str, usize> = HashMap::new();
    for &i in &usable {
        let person = said.named.get(&i);
        if let Some(c) = person.and_then(|p| by_person.get(p.as_str())) {
            let c = *c;
            owner.insert(i, c);
            let cl = clusters[c].as_mut().unwrap();
            cl.members.push(i);
            cl.not.extend(said.not.get(&i).cloned().unwrap_or_default());
            continue;
        }
        let c = clusters.len();
        if let Some(p) = person {
            by_person.insert(p.as_str(), c);
        }
        owner.insert(i, c);
        clusters.push(Some(Cluster {
            members: vec![i],
            person: person.cloned(),
            not: said.not.get(&i).cloned().unwrap_or_default(),
        }));
    }
    // candidate joins, most alike first
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (n, &i) in usable.iter().enumerate() {
        for &j in &usable[n + 1..] {
            if faces[i].key.file == faces[j].key.file {
                continue; // one picture: two people (or a mirror; the user can join them)
            }
            let s = cosine(&faces[i].embedding, &faces[j].embedding);
            if s >= levels.same {
                pairs.push((s, i, j));
            }
        }
    }
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (_, i, j) in pairs {
        let (ca, cb) = (owner[&i], owner[&j]);
        if ca == cb {
            continue;
        }
        let (a, b) = (
            clusters[ca].as_ref().unwrap(),
            clusters[cb].as_ref().unwrap(),
        );
        if let (Some(x), Some(y)) = (&a.person, &b.person) {
            if x != y {
                continue;
            }
        }
        if a.person.as_ref().is_some_and(|p| b.not.contains(p))
            || b.person.as_ref().is_some_and(|p| a.not.contains(p))
        {
            continue;
        }
        let files_a: BTreeSet<&str> = a
            .members
            .iter()
            .map(|m| faces[*m].key.file.as_str())
            .collect();
        if b.members
            .iter()
            .any(|m| files_a.contains(faces[*m].key.file.as_str()))
        {
            continue; // two faces of one picture are two people
        }
        if a.members.iter().any(|x| {
            b.members
                .iter()
                .any(|y| said.apart.contains(&((*x).min(*y), (*x).max(*y))))
        }) {
            continue;
        }
        if mean_similarity(faces, &a.members, &b.members) < levels.same {
            continue;
        }
        let b = clusters[cb].take().unwrap();
        for m in &b.members {
            owner.insert(*m, ca);
        }
        let a = clusters[ca].as_mut().unwrap();
        a.members.extend(b.members);
        a.not.extend(b.not);
        if a.person.is_none() {
            a.person = b.person;
        }
    }
    let mut out: Vec<Group> = clusters
        .into_iter()
        .flatten()
        .filter(|c| c.members.len() > 1 || c.person.is_some())
        .map(|c| {
            let mut members = c.members;
            let centre = members.clone();
            let mut scored: Vec<(bool, f32, usize)> = members
                .drain(..)
                .map(|m| {
                    (
                        said.named.contains_key(&m),
                        mean_similarity(faces, &[m], &centre),
                        m,
                    )
                })
                .collect();
            scored.sort_by(|x, y| y.0.cmp(&x.0).then(y.1.total_cmp(&x.1)).then(x.2.cmp(&y.2)));
            Group {
                faces: scored.into_iter().map(|(_, _, m)| m).collect(),
                person: c.person,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.person
            .is_some()
            .cmp(&a.person.is_some())
            .then(b.faces.len().cmp(&a.faces.len()))
            .then(faces[a.faces[0]].key.cmp(&faces[b.faces[0]].key))
    });
    out
}

fn level_name(levels: &Levels, s: f32) -> &'static str {
    if s >= levels.sure {
        "майже напевно та сама людина"
    } else if s >= levels.same {
        "схоже, та сама людина"
    } else if s >= levels.maybe {
        "можливо, та сама людина"
    } else {
        "різні люди"
    }
}

fn r3(v: f32) -> f64 {
    (f64::from(v) * 1000.0).round() / 1000.0
}

/// The groups and proposals as kept in meta `face_groups`.
pub fn to_json(
    model: &str,
    faces: &[FaceRow],
    levels: &Levels,
    said: &Statements,
    groups: &[Group],
) -> Value {
    let label_of = |i: usize| said.named.get(&i).cloned();
    let fr = |i: usize| face_ref(&faces[i].key.file, faces[i].key.index, &faces[i].bbox);
    // the named faces of each person, for reasons and hints
    let mut named_of: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, l) in &said.named {
        named_of.entry(l.as_str()).or_default().push(*i);
    }
    let mut out_groups = Vec::new();
    for g in groups {
        let mut proposals = Vec::new();
        if let Some(person) = &g.person {
            let named = &named_of[person.as_str()];
            for &f in &g.faces {
                if label_of(f).is_some() {
                    continue;
                }
                let mut reasons: Vec<(f32, usize)> = named
                    .iter()
                    .map(|n| (cosine(&faces[f].embedding, &faces[*n].embedding), *n))
                    .collect();
                reasons.sort_by(|a, b| b.0.total_cmp(&a.0));
                let score = mean_similarity(faces, &[f], named);
                proposals.push(json!({
                    "face": fr(f),
                    "label": person,
                    "score": r3(score),
                    "level": level_name(levels, score),
                    "reasons": reasons.iter().take(3).map(|(s, n)| json!({
                        "face": fr(*n),
                        "similarity": r3(*s),
                        "level": level_name(levels, *s),
                    })).collect::<Vec<_>>(),
                }));
            }
        }
        // an unnamed group that is perhaps like someone the user named: a hint, never a join
        let mut hints = Vec::new();
        if g.person.is_none() {
            let blocked: BTreeSet<&String> = g
                .faces
                .iter()
                .filter_map(|f| said.not.get(f))
                .flatten()
                .collect();
            let mut best: Vec<(f32, &str)> = named_of
                .iter()
                .filter(|(p, _)| !blocked.iter().any(|b| b.as_str() == **p))
                .map(|(p, n)| (mean_similarity(faces, &g.faces, n), *p))
                .filter(|(s, _)| *s >= levels.maybe)
                .collect();
            best.sort_by(|a, b| b.0.total_cmp(&a.0));
            hints = best
                .iter()
                .take(2)
                .map(|(s, p)| json!({"label": p, "similarity": r3(*s), "level": level_name(levels, *s)}))
                .collect();
        }
        out_groups.push(json!({
            "key": format!("{}#{}", faces[g.faces[0]].key.file, faces[g.faces[0]].key.index),
            "person": g.person,
            "faces": g.faces.iter().map(|f| {
                let mut v = fr(*f);
                v["named"] = json!(label_of(*f).is_some());
                v["similarity"] = json!(r3(mean_similarity(faces, &[*f], &g.faces)));
                v
            }).collect::<Vec<_>>(),
            "proposals": proposals,
            "hints": hints,
        }));
    }
    let small = faces.iter().filter(|f| f.side() < MIN_GROUP_SIDE).count();
    json!({
        "model": model,
        "levels": {"sure": r3(levels.sure), "same": r3(levels.same), "maybe": r3(levels.maybe)},
        "faces": faces.len(),
        "small": small,
        "groups": out_groups,
    })
}

/// What a refresh found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub faces: usize,
    pub groups: usize,
    pub named_groups: usize,
    pub proposals: usize,
}

/// Rebuild the groups and proposals of the archive (read on `reader`, one short write) with the model's
/// levels. Does nothing when no faces were read yet.
pub fn refresh(writer: &Writer, reader: &Connection, levels: Levels) -> Result<Summary> {
    let Some(model) = main_model(reader)? else {
        return Ok(Summary::default());
    };
    let faces = load(reader, &model)?;
    let said = statements(reader, &faces)?;
    let levels = calibrate(levels, &faces);
    let groups = group(&faces, &levels, &said);
    let value = to_json(&model, &faces, &levels, &said, &groups);
    let summary = Summary {
        faces: faces.len(),
        groups: groups.len(),
        named_groups: groups.iter().filter(|g| g.person.is_some()).count(),
        proposals: value["groups"].as_array().map_or(0, |g| {
            g.iter()
                .map(|x| x["proposals"].as_array().map_or(0, Vec::len))
                .sum()
        }),
    };
    let text = dumps(&value);
    writer
        .submit(Priority::Background, move |con| {
            con.execute(
                "INSERT INTO meta(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![GROUPS, text],
            )?;
            Ok(())
        })
        .wait()?;
    Ok(summary)
}

/// The groups as last kept.
pub fn groups(con: &Connection) -> Result<Value> {
    let raw: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key=?", [GROUPS], |r| r.get(0))
        .optional()?;
    Ok(raw
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({"groups": []})))
}

// ------------------------------------------------------------------ the user's actions

/// A face for an action: the file and its box (as in `face_groups`).
#[derive(Debug, Clone, PartialEq)]
pub struct FaceRef {
    pub file: String,
    pub index: usize,
    pub bbox: [f32; 4],
}

impl FaceRef {
    /// From a face entry of `face_groups`.
    pub fn from_json(v: &Value) -> Option<FaceRef> {
        Some(FaceRef {
            file: v["file"].as_str()?.to_string(),
            index: v["index"].as_u64()? as usize,
            bbox: bbox(&v["box"])?,
        })
    }
    fn to_json(&self) -> Value {
        face_ref(&self.file, self.index, &self.bbox)
    }
    fn same(&self, v: &Value) -> bool {
        v["file"].as_str() == Some(self.file.as_str())
            && bbox(&v["box"]).is_some_and(|b| overlap(&b, &self.bbox) >= SAME_BOX)
    }
}

/// The person label with this name, or a new one (a label of kind «людина», the user's own).
pub fn person_label(con: &Connection, name: &str) -> Result<String> {
    let found: Option<String> = con
        .query_row(
            "SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1)
             AND type IN ('tag','entity','collection')
             ORDER BY CASE WHEN json_extract(extra,'$.kind')='людина' THEN 0 ELSE 1 END, parent_id LIMIT 1",
            [name],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    let mut extra = Map::new();
    extra.insert("kind".into(), json!("людина"));
    extra.insert("made_by".into(), json!("user"));
    labels::label_id(con, "tag", name, None, Some(&extra), Some(1), Scope::Own)
}

/// The user says these faces are this person (by name; the label is made if needed). Each file gets the
/// label as his own statement, with the faces it is about; earlier "not this person" statements about these
/// faces and this label are dropped. Returns the label.
pub fn name_faces(con: &Connection, faces: &[FaceRef], name: &str) -> Result<String> {
    let label = person_label(con, name)?;
    let weight = skrynia_graphs::suggest::statement_weight(con, &label)?;
    let mut by_file: BTreeMap<&str, Vec<&FaceRef>> = BTreeMap::new();
    for f in faces {
        by_file.entry(f.file.as_str()).or_default().push(f);
    }
    for (file, refs) in by_file {
        let old: Option<Option<String>> = con
            .query_row(
                "SELECT properties FROM file_labels WHERE file_id=? AND label_id=? AND provenance='user'
                 AND model='' AND user_id=1",
                params![file, label],
                |r| r.get(0),
            )
            .optional()?;
        let mut props: Map<String, Value> = old
            .flatten()
            .and_then(|p| serde_json::from_str::<Value>(&p).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let mut list: Vec<Value> = props
            .get("faces")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for f in &refs {
            list.retain(|v| !f.same(v));
            list.push(f.to_json());
        }
        props.insert("faces".into(), Value::Array(list));
        labels::assign(
            con,
            file,
            &label,
            "user",
            &Assign {
                confidence: weight,
                value: Some(Value::Object(props)),
                statement_source: Some("set"),
                attribution: Some("user"),
                ..Default::default()
            },
        )?;
        con.execute(
            "UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'",
            params![file, label],
        )?;
        let mut data = Map::new();
        data.insert("label".into(), json!(label));
        data.insert("sign".into(), json!(1));
        data.insert(
            "faces".into(),
            Value::Array(refs.iter().map(|f| f.to_json()).collect()),
        );
        journal::log(
            con,
            "mark",
            "file",
            &json!(file),
            Some(&data),
            None,
            Some(1),
        )?;
    }
    let mut d = read_decisions(con)?;
    if let Some(Value::Array(not)) = d.get_mut("not") {
        not.retain(|n| {
            !(n["label"].as_str() == Some(label.as_str())
                && faces.iter().any(|f| f.same(&n["face"])))
        });
    }
    write_decisions(con, &d)?;
    Ok(label)
}

/// The user says this face is not this person. If he had named the face so, that is taken back (the file
/// keeps the label only for its other faces of that person; with none left, his statement is removed).
pub fn not_person(con: &Connection, face: &FaceRef, label: &str) -> Result<()> {
    let mut d = read_decisions(con)?;
    let not = d
        .entry("not")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("not is a list");
    if !not
        .iter()
        .any(|n| n["label"].as_str() == Some(label) && face.same(&n["face"]))
    {
        not.push(json!({"face": face.to_json(), "label": label}));
    }
    write_decisions(con, &d)?;
    let row: Option<(i64, Option<String>)> = con
        .query_row(
            "SELECT rowid, properties FROM file_labels WHERE file_id=? AND label_id=? AND provenance='user'
             AND model='' AND user_id=1 AND value>0",
            params![face.file, label],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((rowid, Some(p))) = row {
        if let Ok(Value::Object(mut props)) = serde_json::from_str::<Value>(&p) {
            if let Some(Value::Array(list)) = props.get_mut("faces") {
                let before = list.len();
                list.retain(|v| !face.same(v));
                if list.len() != before {
                    if list.is_empty() {
                        con.execute("DELETE FROM file_labels WHERE rowid=?", [rowid])?;
                    } else {
                        con.execute(
                            "UPDATE file_labels SET properties=? WHERE rowid=?",
                            params![dumps(&Value::Object(props)), rowid],
                        )?;
                    }
                }
            }
        }
    }
    let mut data = Map::new();
    data.insert("label".into(), json!(label));
    data.insert("face".into(), face.to_json());
    journal::log(
        con,
        "face-not",
        "file",
        &json!(face.file),
        Some(&data),
        None,
        Some(1),
    )
}

/// The user says these two faces are two different people.
pub fn apart(con: &Connection, a: &FaceRef, b: &FaceRef) -> Result<()> {
    let mut d = read_decisions(con)?;
    let list = d
        .entry("apart")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("apart is a list");
    let known = list
        .iter()
        .any(|p| (a.same(&p[0]) && b.same(&p[1])) || (b.same(&p[0]) && a.same(&p[1])));
    if !known {
        list.push(json!([a.to_json(), b.to_json()]));
    }
    write_decisions(con, &d)?;
    let mut data = Map::new();
    data.insert("faces".into(), json!([a.to_json(), b.to_json()]));
    journal::log(
        con,
        "face-apart",
        "file",
        &json!(a.file),
        Some(&data),
        None,
        Some(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(file: &str, index: usize, v: &[f32]) -> FaceRow {
        let mut e = v.to_vec();
        crate::engine::normalise(&mut e);
        FaceRow {
            key: FaceKey {
                file: file.into(),
                index,
            },
            bbox: [10.0 * index as f32, 0.0, 50.0, 50.0],
            embedding: e,
            score: 0.9,
            sharp: 100.0,
        }
    }

    #[test]
    fn groups_need_average_likeness_not_a_chain() {
        // a ~ b, b ~ c, but a and c are not alike: no chain from a to c
        let s = 0.42f32;
        let faces = vec![
            face("a", 0, &[1.0, 0.0, 0.0]),
            face("b", 0, &[1.0, 1.1, 0.0]),
            face("c", 0, &[0.0, 1.0, 0.0]),
        ];
        let levels = Levels {
            sure: 0.9,
            same: s,
            maybe: 0.2,
        };
        let groups = group(&faces, &levels, &Statements::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].faces.len(), 2);
    }

    #[test]
    fn two_faces_of_one_picture_are_two_people() {
        let faces = vec![
            face("a", 0, &[1.0, 0.0]),
            face("a", 1, &[1.0, 0.01]),
            face("b", 0, &[1.0, 0.0]),
        ];
        let groups = group(&faces, &Levels::default(), &Statements::default());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].faces.len(), 2);
    }

    #[test]
    fn statements_hold() {
        let faces = vec![
            face("a", 0, &[1.0, 0.0]),
            face("b", 0, &[1.0, 0.0]),
            face("c", 0, &[1.0, 0.0]),
            face("d", 0, &[0.0, 1.0]),
        ];
        let mut said = Statements::default();
        said.named.insert(0, "mama".into());
        said.named.insert(3, "mama".into()); // he says so: they start together
        said.not.insert(1, ["mama".to_string()].into());
        said.apart.insert((2, 3));
        let groups = group(&faces, &Levels::default(), &said);
        let mama = groups
            .iter()
            .find(|g| g.person.as_deref() == Some("mama"))
            .unwrap();
        assert_eq!(mama.faces[..2], [0, 3]);
        // b is not her; c is apart from d, which is hers
        assert!(!mama.faces.contains(&1) && !mama.faces.contains(&2));
        let rest = groups.iter().find(|g| g.person.is_none()).unwrap();
        assert_eq!(rest.faces.len(), 2);
    }
}
