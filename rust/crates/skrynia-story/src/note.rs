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

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use skrynia_slices::front::{self, Doc};
use skrynia_slices::{link, service_dir};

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
    set_text_while(story, text, || {})
}

/// How many times a note that changes under our hands is read again before the text is left for later.
const TRIES: usize = 20;

/// [`set_text`], with something that happens between reading the note and writing it (for the tests).
fn set_text_while(story: &Story, text: &str, mut meanwhile: impl FnMut()) -> Res<Option<Story>> {
    for _ in 0..TRIES {
        let raw = match std::fs::read_to_string(&story.path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
        };
        let Some(new) = with_text(&raw, text) else {
            return Ok(None);
        };
        meanwhile();
        if front::swap(&story.path, &raw, &new)? {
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
        let link = format!("![[{a}");
        body.split_inclusive('\n').find_map(|l| {
            at += l.len();
            l.split(&link)
                .skip(1)
                .any(|rest| rest.starts_with(['|', '#', ']']))
                .then_some(at)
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

/// Save the note's body as the user edited it (the link line is his to keep or move).
pub fn set_body(story: &Story, body: &str) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    if !body.trim().is_empty() {
        doc.head.insert("text".into(), json!("ready"));
    }
    doc.body = if body.ends_with('\n') {
        body.to_string()
    } else {
        format!("{body}\n")
    };
    front::write(&story.path, &doc)?;
    read(&story.path)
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

/// Stories whose recording waits for its text, oldest first (the background work takes them first).
pub fn waiting(data: &Path) -> Vec<Story> {
    let mut v: Vec<Story> = list(data)
        .into_iter()
        .filter(|s| s.waiting && s.audio_path().is_some_and(|p| p.is_file()))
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
        let s = set_body(&s, "![[x.wav]]\n\nМи були в Карпатах з Андрієм.").unwrap();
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
        let s = set_text_while(&s, "Почуте.", || {
            n += 1;
            if n <= 2 {
                std::fs::write(&s.path, format!("{raw}моє {n}\n")).unwrap();
            }
        })
        .unwrap()
        .unwrap();
        assert_eq!((n, s.text().as_str()), (3, "Почуте.\n\nмоє 2"));

        // it never stops changing: his last version stays, the story goes on waiting
        let tmp = tempfile::tempdir().unwrap();
        let (s, raw) = waits(tmp.path());
        let mut n = 0;
        let e = set_text_while(&s, "Почуте.", || {
            n += 1;
            std::fs::write(&s.path, format!("{raw}моє {n}\n")).unwrap();
        });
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
        let gone = set_text_while(&s, "Почуте.", || {
            std::fs::rename(&s.path, &to).unwrap()
        });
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
