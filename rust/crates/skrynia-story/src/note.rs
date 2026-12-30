//! A story's note: `<data>/Розповіді/Розповідь 2026-12-12 15-30.md`, beside the recording
//! `Розповідь 2026-12-12 15-30.wav`.
//!
//! ```text
//! ---
//! skrynia: story
//! format: 1
//! batch: 42                  (the import the story is about)
//! recorded: 2026-12-12T15:30:00
//! audio: Розповідь 2026-12-12 15-30.wav
//! text: ready                (or `waiting`: the recording still waits for its text)
//! events:                    (events the user made or joined from this story, as links)
//!   - "[[Весілля Олі]]"
//! ---
//! ![[Розповідь 2026-12-12 15-30.wav]]
//!
//! Tidy text of the story…
//! ```
//!
//! The recording is the original and is never changed; the note links to it as Obsidian does (a player
//! when the note is read, a plain link line when it is edited). Only the tidy text is kept (his word of
//! 2026-12-12: the raw text is not kept; it can be heard again from the recording). The user may edit the
//! text: the note is his.
//!
//! The answers to proposals live in the service folder, `.skrynia/stories/<name>.json` (which proposals
//! he said «ні» to), so a «ні» is not asked again.
//!
//! The text of a story as Скриня saved it last is remembered in `.skrynia/stories/text/<recording>.json`
//! ([`Kept`]): another program may still show the note from before the text and save that older copy over it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{json, Map, Value};
use skrynia_slices::front::{self, Doc};
use skrynia_slices::{both, link, service_dir};

use crate::{err, Res};

/// The stories' folder inside the data folder (a folder the user sees, like `Диктування`).
pub const FOLDER: &str = "Розповіді";
/// What `skrynia:` says in a story note.
pub const KIND: &str = "story";
pub const FORMAT: i64 = 1;

pub fn dir(data: &Path) -> PathBuf {
    data.join(FOLDER)
}

fn service(data: &Path) -> PathBuf {
    service_dir(data).join("stories")
}

/// A story.
#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    /// The note's file name without `.md` (the story's name).
    pub name: String,
    pub path: PathBuf,
    pub batch: Option<i64>,
    pub recorded: String,
    /// The recording's file name, beside the note.
    pub audio: Option<String>,
    /// The recording still waits for its text.
    pub waiting: bool,
    pub events: Vec<String>,
    /// The note's text as written (with the recording's link line).
    pub body: String,
}

impl Story {
    /// The story's words: the text without the recording's link lines.
    pub fn text(&self) -> String {
        self.body
            .lines()
            .filter(|l| !(l.trim_start().starts_with("![[") && l.trim_end().ends_with("]]")))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    pub fn audio_path(&self) -> Option<PathBuf> {
        let dir = self.path.parent()?;
        self.audio.as_ref().map(|a| dir.join(a))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name, "path": self.path.display().to_string(), "batch": self.batch,
            "recorded": self.recorded, "audio": self.audio_path().map(|p| p.display().to_string()),
            "audio_name": self.audio, "waiting": self.waiting, "events": self.events,
            "body": self.body, "text": self.text(),
        })
    }

    fn from_doc(path: &Path, doc: &Doc) -> Option<Story> {
        if doc.head.get("skrynia").and_then(Value::as_str) != Some(KIND) {
            return None;
        }
        let s = |k: &str| doc.head.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Story {
            name: path.file_stem()?.to_str()?.to_string(),
            path: path.to_path_buf(),
            batch: doc.head.get("batch").and_then(Value::as_i64),
            recorded: s("recorded").unwrap_or_default(),
            audio: s("audio").map(|a| skrynia_slices::unlink(&a)),
            waiting: s("text").as_deref() == Some("waiting"),
            events: doc
                .head
                .get("events")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(skrynia_slices::unlink)
                        .collect()
                })
                .unwrap_or_default(),
            body: doc.body.clone(),
        })
    }
}

/// Read one story note.
pub fn read(path: &Path) -> Res<Story> {
    let doc = front::read(path)?;
    Story::from_doc(path, &doc).ok_or_else(|| format!("{} — не нотатка розповіді", path.display()))
}

/// Every story, the newest first.
pub fn list(data: &Path) -> Vec<Story> {
    let mut out: Vec<Story> = front::markdown_files(&dir(data))
        .iter()
        .filter_map(|p| read(p).ok())
        .collect();
    out.sort_by(|a, b| b.recorded.cmp(&a.recorded).then(b.name.cmp(&a.name)));
    out
}

fn stamp() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%Y-%m-%d %H-%M").to_string(),
        now.format("%Y-%m-%dT%H:%M:%S").to_string(),
    )
}

fn body_with(audio: Option<&str>, text: &str) -> String {
    let mut b = String::new();
    if let Some(a) = audio {
        b.push_str(&format!("![[{a}]]\n\n"));
    }
    b.push_str(text.trim());
    if !text.trim().is_empty() {
        b.push('\n');
    }
    b
}

/// A new story for a batch: the recording (16-bit WAV, written once and never changed) and the note.
/// With a recording and no text yet, the note says it waits for its text (the background work does it
/// first of all).
pub fn create(
    data: &Path,
    batch: Option<i64>,
    wav: Option<&[u8]>,
    text: Option<&str>,
) -> Res<Story> {
    let folder = dir(data);
    std::fs::create_dir_all(&folder).map_err(err)?;
    let (name_stamp, recorded) = stamp();
    let path = front::free_path(&folder, &format!("Розповідь {name_stamp}"));
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Розповідь")
        .to_string();
    let audio = match wav {
        Some(bytes) => {
            let a = format!("{name}.wav");
            let p = folder.join(&a);
            if p.exists() {
                return Err(format!("{} вже є", p.display()));
            }
            std::fs::write(&p, bytes).map_err(err)?;
            Some(a)
        }
        None => None,
    };
    let mut head = Map::new();
    head.insert("skrynia".into(), json!(KIND));
    head.insert("format".into(), json!(FORMAT));
    if let Some(b) = batch {
        head.insert("batch".into(), json!(b));
    }
    head.insert("recorded".into(), json!(recorded));
    if let Some(a) = &audio {
        head.insert("audio".into(), json!(a));
    }
    let waiting = audio.is_some() && text.is_none_or(|t| t.trim().is_empty());
    head.insert(
        "text".into(),
        json!(if waiting { "waiting" } else { "ready" }),
    );
    let doc = Doc {
        head,
        body: body_with(audio.as_deref(), text.unwrap_or("")),
    };
    front::write(&path, &doc)?;
    read(&path)
}

/// Put the text heard in the recording into the note that waits for it. The note is an ordinary file, and the user may
/// have written in it with another program while the recording was read: everything in the file stays as it is, letter for
/// letter, and the text goes under the recording's link. `None`, with nothing written, when the note does not wait any
/// more or is gone (renamed, deleted).
pub fn set_text(story: &Story, text: &str) -> Res<Option<Story>> {
    let _one = one_at_a_time();
    set_text_while(story, |_| text.to_string(), || {})
}

/// Another program saved a copy of the note from before its text over it, so the note waits again though its text was
/// there: put back what that copy took away, with his corrections, beside all that the copy holds (as [`set_text`]
/// does). `None` when nothing is remembered for this note, or it does not wait any more.
pub fn put_back(story: &Story) -> Res<Option<Story>> {
    let _one = one_at_a_time();
    let Some(kept) = Kept::of(story) else {
        return Ok(None);
    };
    set_text_while(story, |now| kept.lost_in(now), || {})
}

/// Whether [`put_back`] has the text of this story, so that its recording need not be read.
pub fn remembered(story: &Story) -> bool {
    Kept::of(story).is_some()
}

/// The note and what is remembered of it change together: an edit in the window and the background work take turns.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How many times a note that changes under our hands is read again before the text is left for later.
const TRIES: usize = 20;

/// Put `text` (made from the note's body as it is now) into the note that waits for it, with something that happens
/// between reading the note and writing it (for the tests).
fn set_text_while(
    story: &Story,
    text: impl Fn(&str) -> String,
    mut meanwhile: impl FnMut(),
) -> Res<Option<Story>> {
    for _ in 0..TRIES {
        let raw = match std::fs::read_to_string(&story.path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
        };
        let before = front::parse(&raw).map(|d| d.body).unwrap_or_default();
        let Some(new) = with_text(&raw, &text(&before)) else {
            return Ok(None);
        };
        meanwhile();
        if front::swap(&story.path, &raw, &new)? {
            let body = front::parse(&new).map(|d| d.body).unwrap_or_default();
            Kept::remember(story, Some(before), body);
            return read(&story.path).map(Some);
        }
    }
    Err("файл весь час міняється".into())
}

/// The note `raw` with the text heard in its recording; `None` when it does not wait for one.
fn with_text(raw: &str, text: &str) -> Option<String> {
    let mut doc = front::parse(raw).ok()?;
    if doc.head.get("text").and_then(Value::as_str) != Some("waiting") {
        return None;
    }
    let (head, body) = raw.split_at(raw.len() - doc.body.len());
    let eol = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let audio = doc
        .head
        .get("audio")
        .and_then(Value::as_str)
        .map(skrynia_slices::unlink);
    let body = beside(body, audio.as_deref(), text, eol);
    // only the word changes in the head: his own fields, their order and his remarks stay as he wrote them
    let mut done = false;
    let ready: String = head
        .split_inclusive('\n')
        .map(|l| {
            let key = l.split(':').next().unwrap_or("").trim_end();
            if !done && ["text", "\"text\"", "'text'"].contains(&key) {
                done = true;
                return l.replacen("waiting", "ready", 1);
            }
            l.to_string()
        })
        .collect();
    doc.head.insert("text".into(), json!("ready"));
    let new = format!("{ready}{body}");
    if front::parse(&new).is_ok_and(|d| d.head == doc.head) {
        return Some(new);
    }
    // a head written in an unusual way: its values are kept, its look is not
    doc.body = body;
    Some(front::render(&doc))
}

/// Whether the line has the link to the recording `audio`.
fn links_to(line: &str, audio: &str) -> bool {
    line.split(&format!("![[{audio}"))
        .skip(1)
        .any(|rest| rest.starts_with(['|', '#', ']']))
}

/// `body` with `text` under the recording's link (at the end when he took the link out); not a letter of `body` goes.
fn beside(body: &str, audio: Option<&str>, text: &str, eol: &str) -> String {
    fn lines(s: &str) -> Vec<&str> {
        s.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
    }
    let heard = lines(text);
    // nothing was heard, or the same lines are there already
    if heard.is_empty() || lines(body).windows(heard.len()).any(|w| w == heard) {
        return body.to_string();
    }
    let text = text.trim().replace("\r\n", "\n").replace('\n', eol);
    let mut at = 0;
    let link = audio.and_then(|a| {
        body.split_inclusive('\n').find_map(|l| {
            at += l.len();
            links_to(l, a).then_some(at)
        })
    });
    let (before, after) = body.split_at(link.unwrap_or(body.len()));
    // the empty lines he has after the link stay between it and the text
    let gap: usize = after
        .split_inclusive('\n')
        .take_while(|l| l.trim().is_empty())
        .map(str::len)
        .sum();
    let (gap, rest) = after.split_at(gap);
    let mut out = before.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(gap);
    if !gap.is_empty() && !gap.ends_with('\n') {
        out.push_str(eol);
    }
    if gap.is_empty() && !out.trim().is_empty() {
        out.push_str(eol);
    }
    out.push_str(&text);
    out.push_str(eol);
    if !rest.is_empty() {
        out.push_str(eol);
        out.push_str(rest);
    }
    out
}

/// Save the note's body as the user edited it (the link line is his to keep or move). `was`: the body the editing
/// started from. What another program wrote into the file since then stays beside his edit ([`both::keep_both`]), and
/// so does the head of the file.
pub fn set_body(story: &Story, was: &str, body: &str) -> Res<Story> {
    let _one = one_at_a_time();
    let kept = Kept::of(story);
    let mut saved = (None, String::new(), false);
    both::change(&story.path, |raw| {
        let now = front::parse(raw)?;
        let mut before = kept.as_ref().and_then(|k| k.before.clone());
        let mut file = raw.to_string();
        if now.head.get("text").and_then(Value::as_str) == Some("waiting") {
            // an older copy was saved over the story while it was being edited: the text that the window showed comes
            // back first, or it would look as if he had taken it out in the other program
            let lost = Kept::new(story, before.take(), was.to_string()).lost_in(&now.body);
            if !lost.is_empty() || !body.trim().is_empty() {
                file = with_text(raw, &lost).unwrap_or(file);
            }
            before = Some(now.body);
        }
        let old = front::parse(&file)?;
        let mut new = both::keep_both(was, body, &old.body);
        if !new.ends_with('\n') {
            new.push_str(if raw.contains("\r\n") { "\r\n" } else { "\n" });
        }
        let waits = old.head.get("text").and_then(Value::as_str) == Some("waiting");
        let file = format!("{}{new}", &file[..file.len() - old.body.len()]);
        saved = (before, new, waits);
        Ok(file)
    })?;
    let (before, body, waits) = saved;
    if !waits {
        Kept::remember(story, before, body);
    }
    read(&story.path)
}

/// The text of a story as Скриня saved it last: when it was heard, or when he edited it in the window. It is only for
/// [`put_back`]; the story is its note.
struct Kept {
    /// The note's name, the story's `recorded` and the size of the recording: a recording made later under the same
    /// name is another story.
    note: String,
    recorded: String,
    size: Option<u64>,
    /// The note's body as it was while it waited: what an older copy of it still has. `None` when nobody saw it (the
    /// text came before this was kept).
    before: Option<String>,
    /// The body as Скриня saved it last.
    body: String,
    /// The recording's name.
    audio: String,
}

impl Kept {
    fn new(story: &Story, before: Option<String>, body: String) -> Kept {
        Kept {
            note: story.name.clone(),
            recorded: story.recorded.clone(),
            size: None,
            before,
            body,
            audio: story.audio.clone().unwrap_or_default(),
        }
    }

    fn folder(story: &Story) -> Option<PathBuf> {
        Some(service(story.path.parent()?.parent()?).join("text"))
    }

    /// By the recording and not by the note, which he may rename.
    fn file(story: &Story) -> Option<PathBuf> {
        let audio = story.audio.as_deref()?;
        // the head is his to write: a name and nothing that leads elsewhere
        let plain = !audio.contains(['/', '\\', ':']) && !audio.starts_with('.');
        plain.then_some(Self::folder(story)?.join(format!("{audio}.json")))
    }

    fn read(path: &Path, audio: &str) -> Option<Kept> {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        let s = |k: &str| v[k].as_str().map(str::to_string);
        Some(Kept {
            note: s("note")?,
            recorded: s("recorded")?,
            size: v["size"].as_u64(),
            before: s("before"),
            body: s("body")?,
            audio: audio.to_string(),
        })
    }

    /// Whether these are the words of another note about the same recording (he made a copy of the note).
    fn of_another(&self, story: &Story) -> bool {
        self.note != story.name
            && story
                .path
                .with_file_name(format!("{}.md", self.note))
                .exists()
    }

    /// What is remembered of this very story.
    fn of(story: &Story) -> Option<Kept> {
        let kept = Self::read(&Self::file(story)?, story.audio.as_deref()?)?;
        let size = size_of(story);
        let same = kept.recorded == story.recorded
            && (size.is_none() || kept.size.is_none() || size == kept.size)
            && !kept.of_another(story);
        same.then_some(kept)
    }

    /// Remember the story as it was just saved. When that fails nothing is remembered: the note itself is whole, and an
    /// older text must not come back in place of this one.
    fn remember(story: &Story, before: Option<String>, body: String) {
        let (Some(path), Some(audio)) = (Self::file(story), story.audio.as_deref()) else {
            return;
        };
        let old = Self::read(&path, audio).filter(|k| k.recorded == story.recorded);
        if old.as_ref().is_some_and(|k| k.of_another(story)) {
            return;
        }
        let text = json!({
            "format": 1, "note": story.name, "recorded": story.recorded,
            "size": size_of(story).or(old.and_then(|k| k.size)), "before": before, "body": body,
        });
        let tmp = path.with_extension("json.tmp");
        let written = std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|()| std::fs::write(&tmp, serde_json::to_string_pretty(&text).unwrap()))
            .and_then(|()| std::fs::rename(&tmp, &path));
        if written.is_err() {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(&path);
        }
        Self::forget_deleted(story);
    }

    /// The words of a story he deleted do not stay behind: neither its recording nor a note about it is there.
    fn forget_deleted(story: &Story) {
        let (Some(folder), Some(stories)) = (Self::folder(story), story.path.parent()) else {
            return;
        };
        let mut named: Option<BTreeSet<String>> = None;
        for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            let Some(audio) = file.strip_suffix(".json") else {
                continue;
            };
            if stories.join(audio).exists() {
                continue;
            }
            let named = named.get_or_insert_with(|| {
                let notes = front::markdown_files(stories);
                notes
                    .iter()
                    // a note that cannot be read now may be the one
                    .map(|p| read(p).map(|s| s.audio))
                    .flat_map(|a| a.unwrap_or(Some(String::new())))
                    .collect()
            });
            if !named.contains(audio) && !named.contains("") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// What an older copy of the note took away: every line saved since the story waited, his corrections among them.
    /// The lines it had while it waited are his own, and what he did with them in that copy stands; the recording's link
    /// is one of them wherever he moved it.
    fn lost_in(&self, now: &str) -> String {
        fn words(s: &str) -> Vec<&str> {
            s.lines().map(str::trim_end).collect()
        }
        let player = |l: &str| {
            let l = l.trim();
            l.starts_with("![[")
                && l.ends_with("]]")
                && l.matches("]]").count() == 1
                && links_to(l, &self.audio)
        };
        let mut old = words(self.before.as_deref().unwrap_or(now));
        old.retain(|l| !player(l));
        let body = words(&self.body);
        let own = both::known(&old, &body);
        let mut out: Vec<&str> = Vec::new();
        let mut skipped = false;
        for (line, own) in body.iter().zip(own) {
            if own || player(line) {
                skipped = true;
            } else if !(line.trim().is_empty() && skipped) {
                // the empty lines after a line that is left out go with it
                skipped = false;
                out.push(line);
            }
        }
        out.join("\n").trim().to_string()
    }
}

fn size_of(story: &Story) -> Option<u64> {
    std::fs::metadata(story.audio_path()?).ok().map(|m| m.len())
}

/// Tie the story to a batch (a story told before or after the import).
pub fn set_batch(story: &Story, batch: i64) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    doc.head.insert("batch".into(), json!(batch));
    front::write(&story.path, &doc)?;
    read(&story.path)
}

/// Note an event the user made or joined from this story (as a link to its label's note).
pub fn add_event(story: &Story, name: &str) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    let mut events: Vec<Value> = doc
        .head
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let l = link(name);
    if !events.iter().any(|e| e.as_str() == Some(l.as_str())) {
        events.push(json!(l));
    }
    doc.head.insert("events".into(), Value::Array(events));
    front::write(&story.path, &doc)?;
    read(&story.path)
}

fn answers_path(data: &Path, story: &Story) -> PathBuf {
    service(data).join(format!("{}.json", story.name))
}

/// The proposals the user said «ні» to.
pub fn declined(data: &Path, story: &Story) -> BTreeSet<String> {
    std::fs::read_to_string(answers_path(data, story))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["declined"].as_array().cloned())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Remember a «ні».
pub fn decline(data: &Path, story: &Story, key: &str) -> Res<()> {
    let mut d = declined(data, story);
    d.insert(key.to_string());
    let p = answers_path(data, story);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&json!({"declined": d})).unwrap(),
    )
    .map_err(err)?;
    std::fs::rename(&tmp, &p).map_err(err)
}

/// Stories that wait for their text and can have it, from the recording or from what is remembered, oldest first (the
/// background work takes them first).
pub fn waiting(data: &Path) -> Vec<Story> {
    let mut v: Vec<Story> = list(data)
        .into_iter()
        .filter(|s| s.waiting && (s.audio_path().is_some_and(|p| p.is_file()) || remembered(s)))
        .collect();
    v.reverse();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_with_its_recording() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let s = create(data, Some(7), Some(b"RIFF....WAVE"), None).unwrap();
        assert!(s.waiting);
        assert_eq!(s.batch, Some(7));
        let audio = s.audio_path().unwrap();
        assert!(audio.is_file());
        assert!(s
            .body
            .starts_with(&format!("![[{}]]", s.audio.as_ref().unwrap())));
        assert_eq!(s.text(), "");
        assert_eq!(waiting(data).len(), 1);
        // the text comes: the link stays on top, the note is ready
        let s = set_text(&s, "Ми були в Карпатах.").unwrap().unwrap();
        assert!(!s.waiting);
        let raw = std::fs::read_to_string(&s.path).unwrap();
        assert!(raw.ends_with(".wav]]\n\nМи були в Карпатах.\n"), "{raw}");
        assert_eq!(s.text(), "Ми були в Карпатах.");
        assert!(waiting(data).is_empty());
        // the recording is untouched
        assert_eq!(std::fs::read(&audio).unwrap(), b"RIFF....WAVE");
        // the user edits the note; an event is added; a «ні» is remembered
        let s = set_body(&s, &s.body, "![[x.wav]]\n\nМи були в Карпатах з Андрієм.").unwrap();
        assert_eq!(s.text(), "Ми були в Карпатах з Андрієм.");
        let s = add_event(&s, "Карпати 2026").unwrap();
        let s = add_event(&s, "Карпати 2026").unwrap();
        assert_eq!(s.events, vec!["Карпати 2026"]);
        decline(data, &s, "together:abc").unwrap();
        assert!(declined(data, &s).contains("together:abc"));
        assert_eq!(list(data).len(), 1);
        let raw = std::fs::read_to_string(&s.path).unwrap();
        assert!(raw.contains("skrynia: story"));
        assert!(raw.contains("[[Карпати 2026]]"));
    }

    /// A story that waits for its text, and its note as it lies on the disk.
    fn waits(data: &Path) -> (Story, String) {
        let s = create(data, None, Some(b"RIFF....WAVE"), None).unwrap();
        let raw = std::fs::read_to_string(&s.path).unwrap();
        (s, raw)
    }

    #[test]
    fn what_he_wrote_while_the_story_waited_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, raw) = waits(tmp.path());
        // the note open in another program: a line under the recording, and a remark in the head
        let his = raw.replace("format: 1\n", "format: 1 # моє\nмоє: так\n")
            + "це було в Карпатах\n\n- намет\n- казан\n";
        std::fs::write(&s.path, &his).unwrap();
        let s = set_text(&s, "Ми йшли три дні.\n\nБув дощ.")
            .unwrap()
            .unwrap();
        assert!(!s.waiting);
        assert_eq!(
            s.text(),
            "Ми йшли три дні.\n\nБув дощ.\n\nце було в Карпатах\n\n- намет\n- казан"
        );
        // not a letter of his is gone or moved: without the heard text the file is the one he saved
        let now = std::fs::read_to_string(&s.path).unwrap();
        assert_eq!(
            now.replace("Ми йшли три дні.\n\nБув дощ.\n\n", "")
                .replace("text: ready", "text: waiting"),
            his
        );
    }

    #[test]
    fn the_text_goes_under_the_recording_wherever_he_left_it() {
        let b = |body: &str, eol: &str| beside(body, Some("запис.wav"), "Почуте.\n\nДалі.", eol);
        let n = "\n";
        assert_eq!(
            b("![[запис.wav]]\n\n", n),
            "![[запис.wav]]\n\nПочуте.\n\nДалі.\n"
        );
        assert_eq!(
            b("![[запис.wav]]", n),
            "![[запис.wav]]\n\nПочуте.\n\nДалі.\n"
        );
        assert_eq!(
            b("![[запис.wav]]\nмоє\n", n),
            "![[запис.wav]]\n\nПочуте.\n\nДалі.\n\nмоє\n"
        );
        assert_eq!(
            b("моє\n\n![[запис.wav|звук]] ось\n\n\nще моє", n),
            "моє\n\n![[запис.wav|звук]] ось\n\n\nПочуте.\n\nДалі.\n\nще моє"
        );
        // he took the link out, or it is another recording's: the text goes to the end
        assert_eq!(b("моє", n), "моє\n\nПочуте.\n\nДалі.\n");
        assert_eq!(
            b("![[запис.wav2]]\nмоє\n", n),
            "![[запис.wav2]]\nмоє\n\nПочуте.\n\nДалі.\n"
        );
        assert_eq!(b("", n), "Почуте.\n\nДалі.\n");
        // line ends as the file has them
        assert_eq!(
            b("![[запис.wav]]\r\n\r\nмоє\r\n", "\r\n"),
            "![[запис.wav]]\r\n\r\nПочуте.\r\n\r\nДалі.\r\n\r\nмоє\r\n"
        );
        // the same lines are there already: not twice. A word of his that only looks alike is no reason to drop the text
        let twice = "![[запис.wav]]\n\nПочуте.\n\nДалі.\n\nмоє\n";
        assert_eq!(b(twice, n), twice);
        assert_eq!(
            beside("Такі справи\n", None, "Так", n),
            "Такі справи\n\nТак\n"
        );
        // nothing was heard
        assert_eq!(beside("моє", Some("запис.wav"), " ", n), "моє");
    }

    #[test]
    fn a_note_saved_by_another_program_in_its_own_way() {
        // a mark at the start of the file and Windows line ends stay
        let raw = "\u{feff}---\r\nskrynia: story\r\naudio: з.wav\r\n\"text\": waiting\r\n---\r\n![[з.wav]]\r\n\r\nмоє\r\n";
        assert_eq!(
            with_text(raw, "Почуте.").unwrap(),
            "\u{feff}---\r\nskrynia: story\r\naudio: з.wav\r\n\"text\": ready\r\n---\r\n![[з.wav]]\r\n\r\nПочуте.\r\n\r\nмоє\r\n"
        );
        // a head whose line cannot be changed in place keeps its values
        let odd = "---\n{skrynia: story, audio: з.wav, text: waiting, моє: 1}\n---\nмоє\n";
        let doc = front::parse(&with_text(odd, "Почуте.").unwrap()).unwrap();
        assert_eq!(
            (&doc.head["text"], &doc.head["моє"]),
            (&json!("ready"), &json!(1))
        );
        assert_eq!(doc.body, "моє\n\nПочуте.\n");
        // it does not wait, or its head is being typed right now: left alone
        assert_eq!(with_text(&raw.replace("waiting", "ready"), "Почуте."), None);
        assert_eq!(with_text("---\ntext: waiting\nмоє", "Почуте."), None);
        assert_eq!(with_text("просто текст\n", "Почуте."), None);
    }

    #[test]
    fn a_note_that_changes_at_that_very_moment_is_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, raw) = waits(tmp.path());
        let mut n = 0;
        let s = set_text_while(
            &s,
            |_| "Почуте.".into(),
            || {
                n += 1;
                if n <= 2 {
                    std::fs::write(&s.path, format!("{raw}моє {n}\n")).unwrap();
                }
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!((n, s.text().as_str()), (3, "Почуте.\n\nмоє 2"));

        // it never stops changing: his last version stays, the story goes on waiting
        let tmp = tempfile::tempdir().unwrap();
        let (s, raw) = waits(tmp.path());
        let mut n = 0;
        let e = set_text_while(
            &s,
            |_| "Почуте.".into(),
            || {
                n += 1;
                std::fs::write(&s.path, format!("{raw}моє {n}\n")).unwrap();
            },
        );
        assert!(e.is_err());
        assert_eq!(
            std::fs::read_to_string(&s.path).unwrap(),
            format!("{raw}моє {n}\n")
        );
        assert!(read(&s.path).unwrap().waiting);
        assert_eq!(
            std::fs::read_dir(dir(tmp.path())).unwrap().count(),
            2,
            "no temporary file is left"
        );

        // renamed or deleted at that moment: nothing is written under the old name
        let to = s.path.with_file_name("Карпати.md");
        let gone = set_text_while(
            &s,
            |_| "Почуте.".into(),
            || std::fs::rename(&s.path, &to).unwrap(),
        );
        assert_eq!(gone, Ok(None));
        assert!(!s.path.exists());
        let s = waiting(tmp.path()).remove(0);
        assert_eq!(s.name, "Карпати");
        assert_eq!(
            set_text(&s, "Почуте.").unwrap().unwrap().text(),
            format!("Почуте.\n\nмоє {n}")
        );
    }

    #[test]
    fn an_older_copy_saved_over_the_text_waits_for_it_again() {
        let tmp = tempfile::tempdir().unwrap();
        // an editor opened the note while it waited and still shows that version
        let (s, open) = waits(tmp.path());
        let s = set_text(&s, "Почуте.").unwrap().unwrap();
        assert!(waiting(tmp.path()).is_empty());
        std::fs::write(&s.path, format!("{open}дописане\n")).unwrap();
        // the head it saved says that the story waits, so the text comes once more, beside his words
        let s = waiting(tmp.path()).remove(0);
        assert_eq!(
            set_text(&s, "Почуте.").unwrap().unwrap().text(),
            "Почуте.\n\nдописане"
        );
    }

    /// A story with its text in, his own line written while it waited, and the copy that another program still shows.
    fn heard(data: &Path) -> (Story, String) {
        let (s, raw) = waits(data);
        let open = raw + "моє\n";
        std::fs::write(&s.path, &open).unwrap();
        let s = set_text(&s, "Ми йшли три дні.\n\nБув дощь.")
            .unwrap()
            .unwrap();
        (s, open)
    }

    /// He edits the story in the window: `from` becomes `to`.
    fn edits(s: &Story, from: &str, to: &str) -> Story {
        let now = read(&s.path).unwrap();
        assert!(now.body.contains(from), "{}", now.body);
        set_body(&now, &now.body, &now.body.replace(from, to)).unwrap()
    }

    /// Another program saves `copy` over the note, and the next look of the background work comes.
    fn saved_over(s: &Story, copy: &str) -> String {
        std::fs::write(&s.path, copy).unwrap();
        let back = put_back(&read(&s.path).unwrap()).unwrap().unwrap();
        assert!(!back.waiting);
        back.text()
    }

    #[test]
    fn his_correction_comes_back_and_not_the_text_first_heard() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        edits(&s, "дощь", "дощ");
        let more = format!("{open}дописане\n");
        let right = "Ми йшли три дні.\n\nБув дощ.\n\nмоє\nдописане";
        assert_eq!(saved_over(&s, &more), right);
        // the program saves again and again, also after another correction
        assert_eq!(saved_over(&s, &more), right);
        edits(&s, "три дні", "чотири дні");
        assert_eq!(
            saved_over(&s, &format!("{more}ще\n")),
            "Ми йшли чотири дні.\n\nБув дощ.\n\nмоє\nдописане\nще"
        );
        // not a letter of what that program saved is gone
        let now = std::fs::read_to_string(&s.path).unwrap();
        assert_eq!(
            now.replace("Ми йшли чотири дні.\n\nБув дощ.\n\n", "")
                .replace("text: ready", "text: waiting"),
            format!("{more}ще\n")
        );
        // with no correction it is the text that was heard, and the recording is not needed
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        std::fs::remove_file(s.audio_path().unwrap()).unwrap();
        std::fs::write(&s.path, &open).unwrap();
        assert_eq!(waiting(tmp.path()).len(), 1);
        assert_eq!(
            saved_over(&s, &open),
            "Ми йшли три дні.\n\nБув дощь.\n\nмоє"
        );
    }

    #[test]
    fn only_a_copy_without_the_text_brings_it_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, _) = heard(tmp.path());
        let s = edits(&s, "дощь", "дощ");
        // he changes the newest version in another program, takes the text out there too: his file as he saved it
        let raw = std::fs::read_to_string(&s.path).unwrap();
        for his in [
            raw.replace("дощ", "сніг"),
            raw.replace("Ми йшли три дні.\n\nБув дощ.\n\n", ""),
        ] {
            assert_ne!(his, raw);
            std::fs::write(&s.path, &his).unwrap();
            assert!(waiting(tmp.path()).is_empty());
            assert_eq!(put_back(&read(&s.path).unwrap()), Ok(None));
            assert_eq!(std::fs::read_to_string(&s.path).unwrap(), his);
        }
        // and the next edit in the window starts from what he did there
        std::fs::write(&s.path, raw.replace("дощ", "сніг")).unwrap();
        let s = edits(&s, "три", "чотири");
        assert_eq!(s.text(), "Ми йшли чотири дні.\n\nБув сніг.\n\nмоє");
    }

    #[test]
    fn a_text_he_took_out_stays_out() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        edits(&s, "Ми йшли три дні.\n\nБув дощь.\n\n", "");
        assert_eq!(
            saved_over(&s, &format!("{open}дописане\n")),
            "моє\nдописане"
        );
        assert!(waiting(tmp.path()).is_empty());
        // a part of it, or everything there was
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let s = edits(&s, "Ми йшли три дні.\n\n", "");
        assert_eq!(saved_over(&s, &open), "Був дощь.\n\nмоє");
        set_body(&s, &read(&s.path).unwrap().body, "").unwrap();
        assert_eq!(saved_over(&s, &open), "моє");
    }

    #[test]
    fn nothing_he_wrote_in_the_window_is_lost_when_his_words_and_the_text_are_mixed() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let link = open.lines().find(|l| l.starts_with("![[")).unwrap();
        // his line joined to the text, a new one between, the text turned round
        let mixed =
            format!("вступ\n{link}\n\nБув дощ, моє.\nнове\n\n- раз\n- два\n\nМи йшли три дні.\n");
        set_body(&s, &s.body, &mixed).unwrap();
        let now = saved_over(&s, &format!("{open}дописане\n"));
        assert_eq!(
            now,
            "вступ\nБув дощ, моє.\nнове\n\n- раз\n- два\n\nМи йшли три дні.\n\nмоє\nдописане"
        );
        // one player, not two
        let raw = std::fs::read_to_string(&s.path).unwrap();
        assert_eq!(raw.matches("![[").count(), 1, "{raw}");
        // his own line that he did not touch is not doubled, wherever it stands
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let around = format!("моє\n\n{link}\n\nБув дощ.\n\nкінець\n");
        set_body(&s, &s.body, &around).unwrap();
        assert_eq!(saved_over(&s, &open), "Був дощ.\n\nкінець\n\nмоє");
    }

    #[test]
    fn whatever_he_did_no_line_disappears() {
        let mut seed = 7u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        let mut some = |of: &[&str], n: usize| -> Vec<String> {
            (0..n).map(|_| of[pick(of.len())].to_string()).collect()
        };
        for round in 0..3000 {
            let n = round % 7;
            let before = some(&["а", "б", "", "![[з.wav]]"], n);
            let body = some(
                &["а", "б", "в", "г", "", "![[з.wav]]", "![[фото.jpg]]"],
                1 + round % 11,
            );
            let copy = [before.clone(), some(&["а", "д", ""], round % 3)]
                .concat()
                .join("\n");
            let kept = Kept {
                note: String::new(),
                recorded: String::new(),
                size: None,
                before: (round % 5 != 0).then(|| before.join("\n")),
                body: body.join("\n"),
                audio: "з.wav".into(),
            };
            let now = beside(&copy, Some("з.wav"), &kept.lost_in(&copy), "\n");
            let has = |l: &str| now.lines().any(|x| x == l);
            for l in body.iter().filter(|l| *l != "![[з.wav]]") {
                assert!(
                    l.is_empty() || has(l),
                    "{l:?} of {body:?} is not in {now:?}"
                );
            }
            // the copy stands as it was saved, with one piece put in at one place
            let old: Vec<&str> = copy.lines().filter(|l| !l.is_empty()).collect();
            let new: Vec<&str> = now.lines().filter(|l| !l.is_empty()).collect();
            let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let end = old
                .iter()
                .rev()
                .zip(new.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            assert!(start + end >= old.len(), "{copy:?} became {now:?}");
        }
    }

    #[test]
    fn what_another_program_wrote_while_he_edited_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let raw = |s: &Story| std::fs::read_to_string(&s.path).unwrap();
        // «Редагувати» is pressed; another program writes into the newest version; «Зберегти»
        let ready = raw(&s);
        let his = ready.replace("format: 1\n", "format: 1 # моє\n") + "дописане\n";
        std::fs::write(&s.path, &his).unwrap();
        let right = s.body.replace("дощь", "дощ");
        set_body(&s, &s.body, &right).unwrap();
        assert_eq!(raw(&s), his.replace("дощь", "дощ"));
        // the same line changed on both sides is there twice
        let s = read(&s.path).unwrap();
        std::fs::write(&s.path, raw(&s).replace("три дні", "3 дні")).unwrap();
        let now = set_body(&s, &s.body, &s.body.replace("три дні", "чотири дні")).unwrap();
        assert!(
            now.text()
                .starts_with("Ми йшли чотири дні.\n\nМи йшли 3 дні.\n\nБув дощ."),
            "{}",
            now.body
        );
        // «Зберегти» with nothing changed leaves the file as it is
        std::fs::write(&s.path, &ready).unwrap();
        set_body(&s, &s.body, &s.body).unwrap();
        assert_eq!(raw(&s), ready);

        // an older copy without the text, before the text had time to come back: his edit, the rest of the text and
        // what was written there
        let s = read(&s.path).unwrap();
        std::fs::write(&s.path, format!("{open}ще\n")).unwrap();
        let now = set_body(&s, &s.body, &s.body.replace("дощь", "сніг")).unwrap();
        assert!(!now.waiting);
        assert_eq!(now.text(), "Ми йшли три дні.\n\nБув сніг.\n\nмоє\nще");
        assert_eq!(saved_over(&s, &format!("{open}ще\n")), now.text());
        // the text taken out in the window stays out, and what was written there stays
        let s = read(&s.path).unwrap();
        std::fs::write(&s.path, format!("{open}ще\nі ще\n")).unwrap();
        let link = s.body.lines().next().unwrap();
        let now = set_body(&s, &s.body, &format!("{link}\n")).unwrap();
        assert!(!now.waiting);
        assert_eq!(now.text(), "і ще");
        // renamed meanwhile: said so, nothing is made under the old name
        std::fs::rename(&s.path, s.path.with_file_name("Карпати.md")).unwrap();
        assert!(set_body(&s, &s.body, "x").is_err());
        assert!(!s.path.exists());
    }

    #[test]
    fn a_text_from_before_this_was_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let forget = || std::fs::remove_dir_all(service(tmp.path()).join("text")).unwrap();
        // nothing is remembered: the recording is read again, as before
        forget();
        std::fs::write(&s.path, &open).unwrap();
        assert!(!remembered(&s));
        assert_eq!(put_back(&s), Ok(None));
        // the first edit is enough, though nobody saw how the note was while it waited
        let s = set_text(&s, "Був дощь.").unwrap().unwrap();
        forget();
        edits(&s, "дощь", "дощ");
        assert_eq!(
            saved_over(&s, &format!("{open}дописане\n")),
            "Був дощ.\n\nмоє\nдописане"
        );
        // what does not read is as good as nothing
        std::fs::write(Kept::file(&s).unwrap(), "{").unwrap();
        assert!(!remembered(&s));
    }

    #[test]
    fn no_story_gets_the_text_of_another() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        let s = edits(&s, "дощь", "дощ");
        // renamed: it is the same story, also when it is edited under the new name
        let renamed = s.path.with_file_name("Карпати.md");
        std::fs::rename(&s.path, &renamed).unwrap();
        let k = read(&renamed).unwrap();
        assert_eq!(saved_over(&k, &open), "Ми йшли три дні.\n\nБув дощ.\n\nмоє");
        edits(&k, "три", "чотири");
        assert_eq!(
            saved_over(&k, &open),
            "Ми йшли чотири дні.\n\nБув дощ.\n\nмоє"
        );
        // the older copy comes back under the old name, beside the renamed note: a second note about the recording
        std::fs::write(&s.path, &open).unwrap();
        assert!(!remembered(&s));
        let copy = set_text(&s, "Почуте.").unwrap().unwrap();
        edits(&copy, "Почуте", "Копія");
        assert!(saved_over(&k, &open).starts_with("Ми йшли чотири дні."));

        // another story has nothing of this one, and a recording made later under the same name neither
        let (other, _) = waits(tmp.path());
        assert!(!remembered(&other));
        let later = Story {
            recorded: "2030-01-01T00:00:00".into(),
            ..k.clone()
        };
        assert!(remembered(&k) && !remembered(&later));
        std::fs::write(k.audio_path().unwrap(), b"another recording").unwrap();
        assert!(!remembered(&k));
        // a head that names a file elsewhere leads nowhere
        for audio in ["../../x.wav", "..\\x.wav", "C:x.wav", ".x.wav"] {
            assert_eq!(
                Kept::file(&Story {
                    audio: Some(audio.into()),
                    ..k.clone()
                }),
                None
            );
        }
    }

    #[test]
    fn the_words_of_a_deleted_story_do_not_stay_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (gone, _) = heard(tmp.path());
        let (stays, open) = heard(tmp.path());
        std::fs::remove_file(gone.audio_path().unwrap()).unwrap();
        // its note is still there
        edits(&stays, "дощь", "дощ");
        assert!(Kept::file(&gone).unwrap().exists());
        std::fs::remove_file(&gone.path).unwrap();
        edits(&stays, "дощ", "сніг");
        assert!(!Kept::file(&gone).unwrap().exists());
        assert!(saved_over(&stays, &open).contains("Був сніг."));
    }

    #[test]
    fn a_story_whose_words_cannot_be_remembered_is_saved_all_the_same() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, open) = heard(tmp.path());
        // a folder lies where the new version is put together: an older text must not come back later
        let file = Kept::file(&s).unwrap();
        std::fs::create_dir(file.with_extension("json.tmp")).unwrap();
        assert!(edits(&s, "дощь", "дощ").text().contains("Був дощ."));
        std::fs::write(&s.path, &open).unwrap();
        assert!(!remembered(&s));
    }

    /// Some programs let nobody replace a file while they have it open.
    #[cfg(windows)]
    #[test]
    fn a_note_held_by_another_program_waits() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let (s, raw) = waits(tmp.path());
        let (read_only, all_but_delete) = (1, 1 | 2);
        for share in [0, read_only, all_but_delete] {
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(&s.path)
                .unwrap();
            assert!(set_text(&s, "Почуте.").is_err(), "{share}");
            drop(held);
            assert_eq!(std::fs::read_to_string(&s.path).unwrap(), raw);
        }
        assert_eq!(
            std::fs::read_dir(dir(tmp.path())).unwrap().count(),
            2,
            "no temporary file is left"
        );
        assert!(set_text(&s, "Почуте.").unwrap().is_some());
    }

    #[test]
    fn a_typed_story_and_two_in_one_minute() {
        let tmp = tempfile::tempdir().unwrap();
        let a = create(tmp.path(), None, None, Some("Весілля Олі")).unwrap();
        let b = create(tmp.path(), Some(3), None, Some("Друга")).unwrap();
        assert_ne!(a.path, b.path);
        assert!(!a.waiting && a.audio.is_none());
        assert_eq!(a.text(), "Весілля Олі");
        let b = set_batch(&b, 4).unwrap();
        assert_eq!(b.batch, Some(4));
    }
}
