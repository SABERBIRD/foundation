//! A story about an import batch: its recording is read first by the background work, its names and days
//! become proposal cards, and nothing changes in the archive until the user says «так» on a card.

use std::sync::atomic::AtomicBool;

use rusqlite::params;
use serde_json::{json, Value};
use skrynia_app_core::story::{Heard, Outcome};
use skrynia_app_core::{dictate, story, work, Core};
use skrynia_speech::stand_in::{tokenizer_json, tone, ts, Said, Scripted};
use skrynia_speech::tokens::Tokenizer;
use skrynia_store::labels::{self, Assign, Scope};
use skrynia_store::{queue, Priority};
use skrynia_story::note;

fn id(n: usize) -> String {
    format!("{n:064x}")
}

/// A batch of six photos taken on 14 July within half an hour, and an earlier event «Похід на Говерлу» of
/// four photos taken the day before.
fn archive(dir: &std::path::Path) -> (Core, i64, String) {
    let core = Core::open_or_create(&dir.join("дані")).unwrap();
    let (batch, event) = core
        .writer()
        .submit(Priority::User, |con| {
            con.execute(
                "INSERT INTO batches(kind, root, user_id, started_at, finished_at)
                 VALUES('import', '/фото/Карпати', 1, '2026-07-20T10:00:00', '2026-07-20T10:01:00')",
                [],
            )?;
            let batch = con.last_insert_rowid();
            let add = |n: usize, taken: &str, batch: Option<i64>| {
                con.execute(
                    "INSERT INTO files(id, size, ext, kind, taken_at, date_source, parse_state, batch_id, added_at)
                     VALUES(?, 1000, '.jpg', 'image', ?, 'exif', 'ok', ?, '2026-07-20T10:00:00')",
                    params![id(n), taken, batch],
                )
            };
            for n in 0..6 {
                add(n, &format!("2026-07-14T10:{:02}:00", n * 5), Some(batch))?;
            }
            for n in 10..14 {
                add(n, &format!("2026-07-13T16:{:02}:00", (n - 10) * 10), None)?;
            }
            let event = labels::label_id(con, "event", "Похід на Говерлу", None, None, Some(1), Scope::Own)?;
            for n in 10..14 {
                labels::assign(
                    con,
                    &id(n),
                    &event,
                    "user",
                    &Assign {
                        statement_source: Some("set"),
                        attribution: Some("user"),
                        ..Default::default()
                    },
                )?;
            }
            Ok((batch, event))
        })
        .wait()
        .unwrap();
    (core, batch, event)
}

fn members(core: &Core, label: &str) -> Vec<String> {
    let con = core.reader().unwrap();
    let mut st = con
        .prepare("SELECT DISTINCT file_id FROM applied_file_labels WHERE label_id=? AND value>0 ORDER BY file_id")
        .unwrap();
    let rows = st
        .query_map([label], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<String>>>()
        .unwrap();
    rows
}

#[test]
fn a_story_proposes_and_only_a_yes_changes_the_archive() {
    let dir = tempfile::tempdir().unwrap();
    let (core, batch, event) = archive(dir.path());

    let b = story::batches(&core, 5).unwrap();
    assert_eq!(b["batches"][0]["files"], 6, "{b}");
    assert_eq!(b["batches"][0]["folder"], "Карпати", "{b}");

    // typed with fillers: the note keeps the words, only tidied
    let s = story::write(&core, Some(batch), "ну це е, це був похід на Говерлу").unwrap();
    assert_eq!(s["text"], "Це був похід на Говерлу.", "{s}");
    let name = s["name"].as_str().unwrap().to_string();

    let before = members(&core, &event);
    let p = story::proposals(&core, &name).unwrap();
    let cards = p["proposals"].as_array().unwrap();
    let join = cards
        .iter()
        .find(|c| c["kind"] == "join" && c["event"]["label"] == json!(event))
        .unwrap_or_else(|| panic!("no card for the named event: {p}"));
    assert_eq!(join["files"].as_array().unwrap().len(), 6, "{join}");
    assert_eq!(join["photos"].as_array().unwrap().len(), 6);
    // proposing changed nothing
    assert_eq!(members(&core, &event), before);

    // «так» with one photo left out: only the ticked five join the event
    let ticked: Vec<String> = (0..5).map(id).collect();
    let key = join["key"].as_str().unwrap().to_string();
    let out = story::accept(&core, &name, &key, &ticked, "").unwrap();
    assert_eq!(out["accepted"]["files"], 5, "{out}");
    let now = members(&core, &event);
    assert_eq!(now.len(), 9);
    assert!(!now.contains(&id(5)));
    let s = story::get(&core, &name).unwrap();
    assert_eq!(s["events"], json!(["Похід на Говерлу"]), "{s}");
    // the photo he unticked is not offered to that event again
    let again = story::proposals(&core, &name).unwrap();
    assert!(
        !again["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "join"
                && c["event"]["label"] == json!(event)
                && c["files"].as_array().unwrap().contains(&json!(id(5)))),
        "{again}"
    );

    // a «ні» is remembered: the card is not offered again
    let p = story::proposals(&core, &name).unwrap();
    for c in p["proposals"].as_array().unwrap().clone() {
        let key = c["key"].as_str().unwrap();
        let after = story::decline(&core, &name, key).unwrap();
        assert!(
            !after["proposals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["key"] == key),
            "{after}"
        );
    }
    assert_eq!(members(&core, &event).len(), 9);
}

#[test]
fn a_new_event_needs_a_name_and_only_the_chosen_photos() {
    let dir = tempfile::tempdir().unwrap();
    let (core, batch, _) = archive(dir.path());
    // the batch has nothing but the time to go by: time alone never makes a group (2026-12-23)
    let s = story::write(&core, Some(batch), "Ранок біля озера.").unwrap();
    let name = s["name"].as_str().unwrap().to_string();
    let p = story::proposals(&core, &name).unwrap();
    assert!(
        !p["proposals"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "together"),
        "{p}"
    );
    // the day he names picks its photos
    let s = story::write(&core, Some(batch), "Ранок біля озера 14 липня.").unwrap();
    let name = s["name"].as_str().unwrap().to_string();
    let p = story::proposals(&core, &name).unwrap();
    let together = p["proposals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "together")
        .unwrap_or_else(|| panic!("no «one event» card: {p}"))
        .clone();
    let key = together["key"].as_str().unwrap();
    let files: Vec<String> = together["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap().to_string())
        .collect();
    let e = story::accept(&core, &name, key, &files, " ").unwrap_err();
    assert!(e.contains("назву"), "{e}");
    let e = story::accept(&core, &name, key, &[id(99)], "Озеро").unwrap_err();
    assert!(e.contains("не вибрано"), "{e}");
    let out = story::accept(&core, &name, key, &files[..2], "Озеро").unwrap();
    let label = out["accepted"]["label"].as_str().unwrap();
    assert_eq!(members(&core, label).len(), 2);
}

fn says(tokens: &[u32]) -> Said {
    Said {
        tries: vec![tokens.to_vec()],
        silent: false,
    }
}

#[test]
fn a_waiting_story_is_read_and_voice_notes_go_first() {
    let dir = tempfile::tempdir().unwrap();
    let (core, batch, _) = archive(dir.path());
    let sound = dictate::wav(&tone(300.0, 2.0), dictate::RATE);
    let s = note::create(&core.data, Some(batch), Some(&sound), None).unwrap();
    assert!(s.waiting);
    {
        let con = core.reader().unwrap();
        assert_eq!(work::light_pending(&core.data, &con), (true, false));
    }

    // a voice note queued as the reading queues it goes before a video read earlier
    core.writer()
        .submit(Priority::User, |con| {
            queue::enqueue(
                con,
                "speech",
                &id(0),
                None,
                skrynia_parse::parse::speech_priority("video"),
            )?;
            queue::enqueue(
                con,
                "speech",
                &id(1),
                None,
                skrynia_parse::parse::speech_priority("audio"),
            )?;
            Ok(())
        })
        .wait()
        .unwrap();
    let con = core.reader().unwrap();
    let order: Vec<String> = queue::queued(&con, "speech")
        .unwrap()
        .into_iter()
        .map(|t| t.file_id)
        .collect();
    assert_eq!(order, vec![id(1), id(0)]);
    assert_eq!(work::light_pending(&core.data, &con), (true, true));

    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    let mut engine = Scripted::new((0..5).map(|_| says(&[ts(0.0), 0, 1, 2, ts(1.5)])).collect());
    let mut heard = Heard::default();
    let read = story::read_waiting(
        &core.data,
        &mut engine,
        &tk,
        &AtomicBool::new(false),
        &mut heard,
    )
    .unwrap();
    assert_eq!(read, Outcome::Done(s.name.clone()));
    let s = story::get(&core, &s.name).unwrap();
    assert_eq!(s["waiting"], false, "{s}");
    assert_eq!(s["text"], "Привіт світ.", "{s}");
    let body = std::fs::read_to_string(
        core.data
            .join(note::FOLDER)
            .join(format!("{}.md", s["name"].as_str().unwrap())),
    )
    .unwrap();
    assert!(body.contains("![["), "the recording stays linked: {body}");
    assert_eq!(work::light_pending(&core.data, &con).0, false);
    // nothing waits: nothing read
    let none = story::read_waiting(
        &core.data,
        &mut engine,
        &tk,
        &AtomicBool::new(false),
        &mut heard,
    )
    .unwrap();
    assert_eq!(none, Outcome::Nothing);
    let _: Value = story::list(&core);
}

#[test]
fn the_text_of_a_story_never_takes_the_place_of_his_words() {
    let dir = tempfile::tempdir().unwrap();
    let (core, batch, _) = archive(dir.path());
    let sound = dictate::wav(&tone(300.0, 2.0), dictate::RATE);
    let one = note::create(&core.data, Some(batch), Some(&sound), None).unwrap();
    let two = note::create(&core.data, Some(batch), Some(&sound), None).unwrap();
    let opened = std::fs::read_to_string(&one.path).unwrap();
    std::fs::write(&one.path, format!("{opened}це було в Карпатах\n")).unwrap();

    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    let mut engine = Scripted::new((0..5).map(|_| says(&[ts(0.0), 0, 1, 2, ts(1.5)])).collect());
    let mut heard = Heard::default();
    let mut read = || {
        let got = story::read_waiting(
            &core.data,
            &mut engine,
            &tk,
            &AtomicBool::new(false),
            &mut heard,
        )
        .unwrap();
        (got, engine.encoded)
    };

    // the first note cannot be written (a folder lies where its new version is put together): the second does not wait for it
    let blocked = one.path.with_file_name(format!(".{}.md.tmp", one.name));
    std::fs::create_dir(&blocked).unwrap();
    assert_eq!(read(), (Outcome::Done(two.name.clone()), 2));
    let (later, _) = read();
    assert!(
        matches!(&later, Outcome::Later(why) if why.contains(&one.name)),
        "{later:?}"
    );
    assert!(note::read(&one.path).unwrap().waiting);

    // free again: the text goes in beside his words, and the sound is not read a second time
    std::fs::remove_dir(&blocked).unwrap();
    assert_eq!(read(), (Outcome::Done(one.name.clone()), 2));
    assert_eq!(
        note::read(&one.path).unwrap().text(),
        "Привіт світ.\n\nце було в Карпатах"
    );

    // a program that still had the first version open saves it over the text: the text comes back by itself
    std::fs::write(&one.path, format!("{opened}це було в Карпатах влітку\n")).unwrap();
    assert_eq!(read(), (Outcome::Done(one.name.clone()), 2));
    assert_eq!(
        note::read(&one.path).unwrap().text(),
        "Привіт світ.\n\nце було в Карпатах влітку"
    );
    assert_eq!(read(), (Outcome::Nothing, 2));
}

#[test]
fn his_correction_comes_back_after_a_restart_and_with_no_model() {
    let dir = tempfile::tempdir().unwrap();
    let (core, batch, _) = archive(dir.path());
    let sound = dictate::wav(&tone(300.0, 2.0), dictate::RATE);
    let s = note::create(&core.data, Some(batch), Some(&sound), None).unwrap();
    let opened = std::fs::read_to_string(&s.path).unwrap();
    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    let mut engine = Scripted::new((0..5).map(|_| says(&[ts(0.0), 0, 1, 2, ts(1.5)])).collect());
    let mut read = |heard: &mut Heard| {
        let got = story::read_waiting(&core.data, &mut engine, &tk, &AtomicBool::new(false), heard)
            .unwrap();
        (got, engine.encoded)
    };
    assert_eq!(
        read(&mut Heard::default()),
        (Outcome::Done(s.name.clone()), 1)
    );
    let body = story::get(&core, &s.name).unwrap()["body"]
        .as_str()
        .unwrap()
        .to_string();
    story::edit(
        &core,
        &s.name,
        &body,
        &body.replace("Привіт світ", "Привіт, світе"),
    )
    .unwrap();
    assert_eq!(story::put_back(&core.data), Outcome::Nothing);

    // the older copy is saved over it; nothing is known of what was heard, as after a restart
    let right = "Привіт, світе.\n\nдописане";
    std::fs::write(&s.path, format!("{opened}дописане\n")).unwrap();
    assert_eq!(story::waiting(&core), 1);
    assert!(!story::unheard(&core.data));
    assert_eq!(story::put_back(&core.data), Outcome::Done(s.name.clone()));
    assert_eq!(story::get(&core, &s.name).unwrap()["text"], right);
    assert_eq!(story::waiting(&core), 0);
    // the work that reads recordings does the same, and the sound is not read again
    std::fs::write(&s.path, format!("{opened}дописане\n")).unwrap();
    assert_eq!(
        read(&mut Heard::default()),
        (Outcome::Done(s.name.clone()), 1)
    );
    assert_eq!(story::get(&core, &s.name).unwrap()["text"], right);

    // held by another program: it waits, and another story is read meanwhile
    let two = note::create(&core.data, Some(batch), Some(&sound), None).unwrap();
    std::fs::write(&s.path, &opened).unwrap();
    let blocked = s.path.with_file_name(format!(".{}.md.tmp", s.name));
    std::fs::create_dir(&blocked).unwrap();
    assert!(matches!(story::put_back(&core.data), Outcome::Later(why) if why.contains(&s.name)));
    assert!(story::unheard(&core.data));
    let mut heard = Heard::default();
    assert_eq!(read(&mut heard), (Outcome::Done(two.name.clone()), 2));
    assert!(matches!(read(&mut heard), (Outcome::Later(_), 2)));
    std::fs::remove_dir(&blocked).unwrap();
    assert_eq!(story::put_back(&core.data), Outcome::Done(s.name.clone()));
    assert_eq!(
        story::get(&core, &s.name).unwrap()["text"],
        "Привіт, світе."
    );
}

#[test]
fn an_imported_voice_note_is_read_before_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("а-нотатка.txt"), "Купити хліб.\n").unwrap();
    std::fs::write(
        src.join("я-голосове.wav"),
        dictate::wav(&tone(300.0, 1.0), dictate::RATE),
    )
    .unwrap();
    let core = Core::open_or_create(&dir.path().join("дані")).unwrap();
    core.import(&src, |_, _| {}).unwrap();
    let con = core.reader().unwrap();
    let first: String = con
        .query_row(
            "SELECT f.kind FROM tasks t JOIN files f ON f.id=t.file_id WHERE t.kind='parse'
             AND t.state='queued' ORDER BY t.priority, t.id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(first, "audio");
    assert_eq!(work::voice_waiting(&con), Some("parse"));
    assert_eq!(work::light_pending(&core.data, &con), (false, true));
}
