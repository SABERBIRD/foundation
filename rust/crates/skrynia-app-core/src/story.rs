//! A spoken (or typed) story about an import batch: «розкажи, що це за подія». The story is its own note
//! in `<data>/Розповіді` (the original recording beside it, linked as `![[…wav]]`; the text is the cleaned
//! transcript, punctuation and readability only, see `skrynia_story::clean`). What it names (days,
//! places, people, labels and their aliases) guides the graphs: which photos of the batch belong together
//! and which earlier event they fit. Everything comes back as proposal cards; nothing changes until the
//! user says «так» on a card, and a «ні» is remembered.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use chrono::NaiveDate;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};
use skrynia_graphs::facts::{self, Facts, LoadOptions};
use skrynia_graphs::fusion;
use skrynia_slices::labels::Index;
use skrynia_speech::decode::{self, Options as DecodeOptions};
use skrynia_speech::engine::SpeechEngine;
use skrynia_speech::tokens::Tokenizer;
use skrynia_store::labels::{self, Assign, Scope};
use skrynia_store::{journal, Priority};
use skrynia_story::cues::{self, Role, Vocabulary};
use skrynia_story::propose::{self, Input, Known, Offer, Photo, Proposal};
use skrynia_story::{clean, note};

use crate::browse::{hit, HIT};
use crate::dictate::{self, Finished, RATE};
use crate::{err, Core, Res};

/// Files of the archive near a batch that are read for earlier outings, at most (the rest are left out,
/// newest batch times first): enough for a few days, light enough for a card that must not keep anyone
/// waiting.
const NEARBY_FILES: usize = 3000;
/// How far around the batch (and around the days the story names) earlier outings are looked for.
const NEARBY: f64 = propose::NEAR_TIME;
/// Photos shown on a card (the rest are counted).
const SHOWN: usize = 40;

fn find(data: &Path, name: &str) -> Res<note::Story> {
    note::list(data)
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("розповіді «{name}» немає"))
}

/// The latest import batches with how many files each brought, and their stories (newest first).
pub fn batches(core: &Core, limit: usize) -> Res<Value> {
    let con = core.reader()?;
    let mut st = con
        .prepare(
            "SELECT b.id, b.root, b.started_at, b.finished_at,
               (SELECT count(DISTINCT x.id) FROM (
                  SELECT id FROM files WHERE batch_id=b.id AND here
                  UNION SELECT o.file_id FROM origins o JOIN files f ON f.id=o.file_id
                    WHERE o.batch_id=b.id AND f.here) x),
               (SELECT count(*) FROM origins o JOIN files f ON f.id=o.file_id
                  WHERE o.batch_id=b.id AND f.here),
               (SELECT count(*) FROM files WHERE batch_id=b.id AND here)
             FROM batches b WHERE b.kind='import' AND b.undone_at IS NULL ORDER BY b.id DESC LIMIT ?",
        )
        .map_err(err)?;
    let stories = note::list(&core.data);
    let rows = st
        .query_map([limit as i64], |r| {
            let id: i64 = r.get(0)?;
            let root: Option<String> = r.get(1)?;
            let name = root
                .as_deref()
                .and_then(|p| Path::new(p).file_name())
                .map(|n| n.to_string_lossy().into_owned());
            Ok(
                json!({"id": id, "folder": name, "started": r.get::<_, String>(2)?,
                      "finished": r.get::<_, Option<String>>(3)?, "files": r.get::<_, i64>(4)?,
                      "added": r.get::<_, i64>(5)?, "stored": r.get::<_, i64>(6)?}),
            )
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut b| {
            let id = b["id"].as_i64();
            b["samples"] = json!(id.map(|i| crate::browse::batch_sample(&con, i, 4)).unwrap_or_default());
            b["stories"] = stories
                .iter()
                .filter(|s| s.batch == id)
                .map(|s| json!(s.name))
                .collect();
            b
        })
        .collect();
    Ok(json!({"batches": rows}))
}

/// Every file of one import, in the order they were taken, for the opened card on «Розповіді».
pub fn batch_files(core: &Core, batch: i64) -> Res<Value> {
    let con = core.reader()?;
    Ok(json!({"files": crate::browse::batch_sample(&con, batch, 5000)}))
}

/// All stories, newest first.
pub fn list(core: &Core) -> Value {
    json!({"stories": note::list(&core.data).iter().map(note::Story::to_json).collect::<Vec<_>>()})
}

/// One story, as it stands.
pub fn get(core: &Core, name: &str) -> Res<Value> {
    Ok(find(&core.data, name)?.to_json())
}

/// What Скриня wrote into a story is his change, not one made in the folder.
fn his(s: note::Story) -> note::Story {
    skrynia_store::hints::wrote(&s.path);
    if let Some(a) = s.audio_path() {
        skrynia_store::hints::wrote(&a);
    }
    s
}

/// A typed story about `batch` (the text cleaned like a spoken one).
pub fn write(core: &Core, batch: Option<i64>, text: &str) -> Res<Value> {
    Ok(his(note::create(&core.data, batch, None, Some(&clean::tidy(text)))?).to_json())
}

/// A finished dictation becomes the story of `batch`: the recording as it was, the text cleaned. When
/// the dictation read nothing (no accurate text yet) the story waits for the background work, which
/// takes waiting stories before anything else.
pub fn from_dictation(core: &Core, batch: Option<i64>, done: &Finished) -> Res<Value> {
    if done.sound.is_empty() {
        return Err("нічого не записано".into());
    }
    let sound = dictate::wav(&done.sound, RATE);
    let text = done.text();
    let text = (!text.trim().is_empty()).then(|| clean::tidy(&text));
    Ok(his(note::create(&core.data, batch, Some(&sound), text.as_deref())?).to_json())
}

/// The user edited the story (the note's body; the link to the recording stays where he left it). `was`: the body his
/// editing started from; what another program wrote since then stays too.
pub fn edit(core: &Core, name: &str, was: &str, body: &str) -> Res<Value> {
    let s = find(&core.data, name)?;
    Ok(his(note::set_body(&s, was, body)?).to_json())
}

/// Tie a story to another batch.
pub fn attach(core: &Core, name: &str, batch: i64) -> Res<Value> {
    let s = find(&core.data, name)?;
    Ok(his(note::set_batch(&s, batch)?).to_json())
}

/// What was heard in the recordings read since the space opened, by recording: how long the file is and its cleaned
/// text. A text that could not be written goes in later without reading the sound again. (A text that was in its note
/// already is remembered with the user's corrections: [`note::put_back`].)
#[derive(Debug, Default)]
pub struct Heard(HashMap<PathBuf, (u64, String)>);

/// What [`read_waiting`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// No story waits, or the work was stopped.
    Nothing,
    /// This story has its text now.
    Done(String),
    /// A text was heard but its note could not be written now (another program holds the file, for example): the story
    /// goes on waiting. In words for the user.
    Later(String),
}

fn later(s: &note::Story) -> Outcome {
    Outcome::Later(format!(
        "текст для «{}» готовий, але її файл зайнятий іншою програмою: запишу, щойно він звільниться",
        s.name
    ))
}

/// Give a story that lost its text under an older copy of the note that text back, as the user left it in Скриня
/// ([`note::put_back`]). No model and no sound are needed.
pub fn put_back(data: &Path) -> Outcome {
    let mut out = Outcome::Nothing;
    for s in note::waiting(data) {
        match note::put_back(&s) {
            Ok(Some(s)) => return Outcome::Done(his(s).name),
            Ok(None) => {}
            Err(_) => out = later(&s),
        }
    }
    out
}

/// Whether a story waits whose recording has to be read.
pub fn unheard(data: &Path) -> bool {
    note::waiting(data).iter().any(|s| !note::remembered(s))
}

/// Read the oldest waiting story's recording with the speech model and put its cleaned text in the
/// note, beside whatever the user wrote there ([`note::set_text`]). Stories are light: the background work
/// takes them before everything else, and first of all those that only need [`put_back`]. An error is the
/// model's or the recording's, never the note's.
pub fn read_waiting(
    data: &Path,
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    stop: &AtomicBool,
    heard: &mut Heard,
) -> Res<Outcome> {
    let mut out = match put_back(data) {
        done @ Outcome::Done(_) => return Ok(done),
        other => other,
    };
    let mut tried = HashSet::new();
    // a note that is renamed or stops waiting meanwhile is no reason to leave the others
    while let Some(s) = note::waiting(data)
        .into_iter()
        .find(|s| !tried.contains(&s.path) && !note::remembered(s))
    {
        tried.insert(s.path.clone());
        let Some(audio) = s.audio_path() else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&audio) else {
            continue;
        };
        let size = bytes.len() as u64;
        let text = match heard.0.get(&audio) {
            Some((n, text)) if *n == size => text.clone(),
            _ => {
                let (sound, rate) =
                    dictate::read_wav(&bytes).ok_or("запис розповіді не прочитався")?;
                let sound = if rate == RATE {
                    sound
                } else {
                    dictate::Resampler::new(rate).push(&sound)
                };
                let text = match decode::transcribe(
                    engine,
                    tk,
                    &sound,
                    &DecodeOptions::default(),
                    stop,
                    |_| {},
                ) {
                    Ok(t) => clean::tidy(&t.text()),
                    // paused: the story stays waiting and is read first again
                    Err(decode::Error::Stopped) => return Ok(Outcome::Nothing),
                    Err(decode::Error::Engine(e)) => return Err(e),
                };
                heard.0.insert(audio, (size, text.clone()));
                text
            }
        };
        match note::set_text(&s, &text) {
            Ok(Some(s)) => return Ok(Outcome::Done(his(s).name)),
            Ok(None) => {}
            Err(_) => out = later(&s),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------------
// proposals

fn files_of_batch(con: &Connection, batch: i64) -> Res<Vec<String>> {
    let mut st = con
        .prepare(
            "SELECT f.id FROM files f WHERE f.here AND f.kind IN ('image','video') AND
             (f.batch_id=?1 OR EXISTS (SELECT 1 FROM origins o WHERE o.file_id=f.id AND o.batch_id=?1))
             ORDER BY f.taken_at, f.id",
        )
        .map_err(err)?;
    let ids = st
        .query_map([batch], |r| r.get(0))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    Ok(ids)
}

/// Labels the user (or the archive, applied) put on these files, by file.
fn labels_of(con: &Connection, ids: &[String]) -> Res<HashMap<String, BTreeSet<String>>> {
    let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut st = con
            .prepare(&format!(
                "SELECT DISTINCT file_id, label_id FROM applied_file_labels WHERE value>0 AND file_id IN ({marks})"
            ))
            .map_err(err)?;
        let rows = st
            .query_map(params_from_iter(chunk), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(err)?;
        for row in rows {
            let (f, l) = row.map_err(err)?;
            out.entry(f).or_default().insert(l);
        }
    }
    Ok(out)
}

fn load_facts(con: &Connection, ids: Vec<String>) -> Res<Vec<Facts>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    facts::load(
        con,
        &LoadOptions {
            ids: Some(ids),
            ..Default::default()
        },
    )
    .map_err(err)
}

fn photos(con: &Connection, facts: &[Facts]) -> Res<Vec<Photo>> {
    let ids: Vec<String> = facts.iter().map(|f| f.id.clone()).collect();
    let mut labels = labels_of(con, &ids)?;
    Ok(facts
        .iter()
        .map(|f| Photo {
            id: f.id.clone(),
            t: f.t,
            gps: f.gps,
            labels: labels.remove(&f.id).unwrap_or_default(),
        })
        .collect())
}

/// The groups the graphs see among these files (groups without chains, where every graph votes), as lists
/// of file ids. When the graphs find none, there are none: time alone never makes a group (the user,
/// 2026-12-23; docs/decisions.md). Photos left alone are still compared with older events one by one.
fn outings(facts: &[Facts]) -> Vec<Vec<String>> {
    if facts.len() < 2 {
        return Vec::new();
    }
    let ev = fusion::events(facts, true, false);
    let mut out = ev.groups;
    out.retain(|g| g.len() > 1);
    out
}

/// Roles the story's names are read with: people the user named on faces, events, places.
fn roles(con: &Connection) -> Res<HashMap<String, Role>> {
    let mut st = con
        .prepare(
            "SELECT id, CASE WHEN type='event' THEN 'event'
                             WHEN json_extract(extra,'$.kind')='людина' THEN 'person'
                             WHEN json_extract(extra,'$.kind') IN ('місце','place') THEN 'place' END
             FROM label_details WHERE type='event' OR json_extract(extra,'$.kind') IN ('людина','місце','place')",
        )
        .map_err(err)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(err)?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, role) = row.map_err(err)?;
        let role = match role.as_str() {
            "event" => Role::Event,
            "person" => Role::Person,
            _ => Role::Place,
        };
        out.insert(id, role);
    }
    Ok(out)
}

fn members(con: &Connection, label: &str) -> Res<Vec<String>> {
    let mut st = con
        .prepare(
            "SELECT DISTINCT a.file_id FROM applied_file_labels a JOIN files f ON f.id=a.file_id
             WHERE a.label_id=? AND a.value>0 AND f.here",
        )
        .map_err(err)?;
    let ids = st
        .query_map([label], |r| r.get(0))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    Ok(ids)
}

/// Files taken within `NEARBY` of these spans (seconds), not in `skip`, at most `NEARBY_FILES`.
fn nearby(con: &Connection, spans: &[(f64, f64)], skip: &BTreeSet<String>) -> Res<Vec<String>> {
    if spans.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = con
        .prepare(
            "SELECT id, taken_at FROM files WHERE here AND kind IN ('image','video')
             AND taken_at IS NOT NULL",
        )
        .map_err(err)?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(err)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, taken) = row.map_err(err)?;
        if skip.contains(&id) {
            continue;
        }
        let Some(t) = facts::timestamp(&taken) else {
            continue;
        };
        if spans
            .iter()
            .any(|&(a, b)| t >= a - NEARBY && t <= b + NEARBY)
        {
            out.push(id);
            if out.len() >= NEARBY_FILES {
                break;
            }
        }
    }
    Ok(out)
}

/// The day the story was told (its «вчора» and «минулого тижня» are counted from it).
fn told_on(story: &note::Story) -> NaiveDate {
    story
        .recorded
        .get(..10)
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())
        .unwrap_or_else(|| chrono::Local::now().date_naive())
}

/// Everything a story's cards are made of.
struct Reading {
    cues: cues::Cues,
    batch: Vec<Photo>,
    proposals: Vec<Proposal>,
    /// Earlier events and outings by key, with their files.
    known: HashMap<String, Known>,
}

fn read(core: &Core, story: &note::Story) -> Res<Reading> {
    let con = core.reader()?;
    let index = Index::load(&con, &core.data)?;
    let roles = roles(&con)?;
    let vocabulary = Vocabulary::new(&index.labels, &roles);
    let today = told_on(story);
    let cues = cues::cues(&story.text(), &vocabulary, today);

    let ids = match story.batch {
        Some(b) => files_of_batch(&con, b)?,
        None => Vec::new(),
    };
    let batch_facts = load_facts(&con, ids)?;
    let batch = photos(&con, &batch_facts)?;
    let groups = outings(&batch_facts);
    let in_batch: BTreeSet<String> = batch.iter().map(|p| p.id.clone()).collect();

    // when the batch was taken, and the days the story names: earlier events are looked for there
    let mut spans: Vec<(f64, f64)> = Vec::new();
    let times: Vec<f64> = batch.iter().filter_map(|p| p.t).collect();
    if let (Some(a), Some(b)) = (
        times.iter().cloned().reduce(f64::min),
        times.iter().cloned().reduce(f64::max),
    ) {
        spans.push((a, b));
    }
    for d in &cues.days {
        spans.push((
            propose::day_start(d.from),
            propose::day_start(d.to) + 86400.0,
        ));
    }

    // events the archive knows: those the story names, and those with files near the batch
    let named: BTreeSet<&str> = cues
        .labels()
        .filter(|(_, _, role, _)| *role == Role::Event)
        .map(|(id, ..)| id)
        .collect();
    let mut known: Vec<Known> = Vec::new();
    let mut labelled: BTreeSet<String> = BTreeSet::new();
    let mut event_ids: BTreeSet<String> = BTreeSet::new();
    let events: Vec<(String, String)> = {
        let mut st = con
            .prepare("SELECT id, name FROM label_details WHERE type='event'")
            .map_err(err)?;
        let rows = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)?;
        rows
    };
    for (id, name) in events {
        event_ids.insert(id.clone());
        let files = members(&con, &id)?;
        if files.is_empty() {
            continue;
        }
        let near = !named.contains(id.as_str()) && {
            // a cheap look at the dates before the full facts
            let mut close = false;
            for chunk in files.chunks(500) {
                let marks = vec!["?"; chunk.len()].join(",");
                let mut st = con
                    .prepare(&format!(
                        "SELECT taken_at FROM files WHERE taken_at IS NOT NULL AND id IN ({marks})"
                    ))
                    .map_err(err)?;
                let ts: Vec<String> = st
                    .query_map(params_from_iter(chunk), |r| r.get(0))
                    .map_err(err)?
                    .collect::<rusqlite::Result<_>>()
                    .map_err(err)?;
                close |= ts.iter().filter_map(|t| facts::timestamp(t)).any(|t| {
                    spans
                        .iter()
                        .any(|&(a, b)| t >= a - propose::FAR_TIME && t <= b + propose::FAR_TIME)
                });
                if close {
                    break;
                }
            }
            close
        };
        if !named.contains(id.as_str()) && !near {
            continue;
        }
        labelled.extend(files.iter().cloned());
        let f = load_facts(&con, files)?;
        known.push(Known {
            key: format!("event:{id}"),
            label: Some(id),
            name: Some(name),
            files: photos(&con, &f)?,
        });
    }

    // unnamed outings near the batch (files in no event yet)
    let mut skip = in_batch.clone();
    skip.extend(labelled);
    let near_ids = nearby(&con, &spans, &skip)?;
    let near_facts = load_facts(&con, near_ids)?;
    let near_photos: HashMap<String, Photo> = photos(&con, &near_facts)?
        .into_iter()
        .map(|p| (p.id.clone(), p))
        .collect();
    for g in outings(&near_facts) {
        if g.len() < 2 {
            continue;
        }
        let files: Vec<Photo> = g
            .iter()
            .filter_map(|id| near_photos.get(id).cloned())
            .collect();
        known.push(Known {
            key: format!("outing:{}", g[0]),
            label: None,
            name: None,
            files,
        });
    }

    // where the places the story names lie
    let mut places: HashMap<String, (f64, f64)> = HashMap::new();
    for (id, _, role, _) in cues.labels() {
        if role != Role::Place {
            continue;
        }
        let f = load_facts(&con, members(&con, id)?)?;
        let gps: Vec<(f64, f64)> = f.iter().filter_map(|x| x.gps).collect();
        if !gps.is_empty() {
            let n = gps.len() as f64;
            places.insert(
                id.to_string(),
                (
                    gps.iter().map(|g| g.0).sum::<f64>() / n,
                    gps.iter().map(|g| g.1).sum::<f64>() / n,
                ),
            );
        }
    }

    let declined = note::declined(&core.data, story);
    let mut proposals = propose::proposals(&Input {
        batch: &batch,
        groups: &groups,
        known: &known,
        cues: &cues,
        places: &places,
        declined: &declined,
    });
    // photos he unticked on a «так» for an event are not offered to that event again
    for p in &mut proposals {
        if let Offer::Join { label: Some(l), .. } = &p.offer {
            let l = l.clone();
            p.files.retain(|f| !declined.contains(&left_out(&l, f)));
        }
    }
    // photos already in an event are not offered as a new one
    let in_event: BTreeSet<&str> = batch
        .iter()
        .filter(|p| p.labels.iter().any(|l| event_ids.contains(l)))
        .map(|p| p.id.as_str())
        .collect();
    for p in &mut proposals {
        if let Offer::Together { .. } = p.offer {
            p.files.retain(|f| !in_event.contains(f.as_str()));
            if p.files.len() < 2 {
                p.files.clear();
            }
        }
    }
    proposals.retain(|p| !p.files.is_empty());
    Ok(Reading {
        cues,
        batch,
        proposals,
        known: known.into_iter().map(|k| (k.key.clone(), k)).collect(),
    })
}

fn cards(con: &Connection, ids: &[String]) -> Res<Vec<Value>> {
    let mut out = Vec::new();
    for id in ids.iter().take(SHOWN) {
        let v = con
            .query_row(&format!("{HIT} WHERE f.id=?"), [id], |r| hit(con, r))
            .map_err(err)?;
        out.push(v);
    }
    Ok(out)
}

/// The story, what it named and its cards: each card offers photos of the batch, either as one event
/// or as part of an earlier one, with why. Cards the user said «ні» to stay gone.
pub fn proposals(core: &Core, name: &str) -> Res<Value> {
    let story = find(&core.data, name)?;
    if story.waiting {
        return Ok(json!({"story": story.to_json(), "waiting": true, "proposals": []}));
    }
    let r = read(core, &story)?;
    let con = core.reader()?;
    let mut list = Vec::new();
    for p in &r.proposals {
        let mut v = p.to_json();
        v["photos"] = json!(cards(&con, &p.files)?);
        if let Offer::Join { key, .. } = &p.offer {
            if let Some(k) = r.known.get(key) {
                let ids: Vec<String> = k.files.iter().map(|f| f.id.clone()).collect();
                v["event"]["photos"] = json!(cards(&con, &ids[..ids.len().min(8)])?);
            }
        }
        list.push(v);
    }
    Ok(
        json!({"story": story.to_json(), "cues": r.cues.to_json(), "batch_files": r.batch.len(),
              "proposals": list}),
    )
}

/// What is remembered of a photo the user unticked on a «так» for `label`.
fn left_out(label: &str, file: &str) -> String {
    format!("out:{label}:{file}")
}

/// Mark these files with `label` as the user's own statement (as naming faces does).
fn mark(con: &Connection, files: &[String], label: &str, story: &str) -> skrynia_store::Result<()> {
    let weight = skrynia_graphs::suggest::statement_weight(con, label)?;
    for file in files {
        labels::assign(
            con,
            file,
            label,
            "user",
            &Assign {
                confidence: weight,
                value: Some(json!({"story": story})),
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
        data.insert("story".into(), json!(story));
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
    Ok(())
}

/// The user said «так» to a card: the photos he left ticked (`files`, a part of the card's photos) go
/// into the event. A new event takes `event_name` (the card's suggestion when empty); a card about an
/// earlier outing without a name makes it one event with these photos. Nothing else changes.
pub fn accept(
    core: &Core,
    name: &str,
    key: &str,
    files: &[String],
    event_name: &str,
) -> Res<Value> {
    let story = find(&core.data, name)?;
    let r = read(core, &story)?;
    let p = r
        .proposals
        .iter()
        .find(|p| p.key == key)
        .ok_or("ця пропозиція вже не стоїть (архів змінився): відкрийте розповідь знову")?;
    let offered: BTreeSet<&String> = p.files.iter().collect();
    let chosen: Vec<String> = files
        .iter()
        .filter(|f| offered.contains(f))
        .cloned()
        .collect();
    if chosen.is_empty() {
        return Err("не вибрано жодного фото".into());
    }
    let typed = event_name.trim();
    let (label, mut all, title) = match &p.offer {
        Offer::Join {
            label: Some(label),
            name,
            ..
        } => (
            Some(label.clone()),
            chosen.clone(),
            name.clone().unwrap_or_default(),
        ),
        Offer::Join { key, .. } => {
            let mut all = chosen.clone();
            if let Some(k) = r.known.get(key) {
                all.extend(k.files.iter().map(|f| f.id.clone()));
            }
            (None, all, String::new())
        }
        Offer::Together { .. } => (None, chosen.clone(), String::new()),
    };
    all.sort();
    all.dedup();
    let title = if label.is_some() {
        title
    } else if !typed.is_empty() {
        typed.to_string()
    } else if let Some(n) = &p.name {
        n.clone()
    } else {
        return Err("дай мітці назву".into());
    };
    let story_name = story.name.clone();
    let files_n = all.len();
    let label = {
        let title = title.clone();
        core.writer()
            .submit(Priority::User, move |con| {
                let label = match label {
                    Some(l) => l,
                    None => {
                        let mut extra = Map::new();
                        extra.insert("made_by".into(), json!("user"));
                        extra.insert("story".into(), json!(story_name));
                        labels::label_id(
                            con,
                            "event",
                            &title,
                            None,
                            Some(&extra),
                            Some(1),
                            Scope::Own,
                        )?
                    }
                };
                mark(con, &all, &label, &story_name)?;
                Ok(label)
            })
            .wait()
            .map_err(err)?
    };
    his(note::add_event(&story, &title)?);
    for f in p.files.iter().filter(|f| !chosen.contains(f)) {
        note::decline(&core.data, &story, &left_out(&label, f))?;
    }
    let mut out = proposals(core, name)?;
    out["accepted"] = json!({"label": label, "name": title, "files": files_n});
    Ok(out)
}

/// The user said «ні» to a card: it is not offered again for this story.
pub fn decline(core: &Core, name: &str, key: &str) -> Res<Value> {
    let story = find(&core.data, name)?;
    note::decline(&core.data, &story, key)?;
    proposals(core, name)
}

/// For the window: how many stories wait for their text.
pub fn waiting(core: &Core) -> usize {
    note::waiting(&core.data).len()
}
