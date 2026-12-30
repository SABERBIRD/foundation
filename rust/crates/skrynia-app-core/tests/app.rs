//! What the window asks of the core, on a new archive: import, the background work reading the files,
//! search and one file, the (empty) people, and a dictation session saved to disk.

mod common;

use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use skrynia_app_core::dictate::{self, Session};
use skrynia_app_core::work::Work;
use skrynia_app_core::{browse, people, Core};
use skrynia_speech::dictation::Options;
use skrynia_speech::stand_in::{tokenizer_json, tone, ts, Said, Scripted};
use skrynia_speech::tokens::Tokenizer;

#[test]
fn import_work_search_and_file() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("нотатка.txt"),
        "Поїздка до Львова, вокзал о 7:15.\n",
    )
    .unwrap();
    std::fs::write(src.join("список.txt"), "Купити хліб і молоко.\n").unwrap();
    let data = dir.path().join("дані");

    assert!(Core::open(&data).err().unwrap().contains("немає архіву"));
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    let mut seen = Vec::new();
    let s = core
        .import(&src, |done, total| seen.push((done, total)))
        .unwrap();
    assert_eq!(s["new"], 2, "{s}");
    assert!(seen.contains(&(0, 2)), "{seen:?}");

    // the work reads both files and then rests
    let (tx, rx) = mpsc::channel::<Value>();
    let work = Work::start(Arc::clone(&core), move |v| {
        let _ = tx.send(v);
    });
    let mut read = 0;
    loop {
        let v = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("work reports");
        if v["step"] == "parse" {
            read = v["done"]["parse"].as_u64().unwrap();
        }
        if v["idle"] == true && read == 2 {
            assert_eq!(v["left"].get("parse"), None, "{v}");
            break;
        }
    }
    work.pause();
    assert!(work.paused());
    work.resume();
    drop(work);

    let o = browse::overview(&core).unwrap();
    assert_eq!(o["files"], 2, "{o}");
    assert_eq!(o["kinds"]["document"], 2, "{o}");
    assert_eq!(o["installed"]["ffmpeg"], false, "{o}");
    assert_eq!(o["installed"]["speech"], Value::Null, "{o}");

    let hits = browse::search(&core, "львова", 10).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["name"], "нотатка.txt");
    // quotes and query words are only words
    assert!(browse::search(&core, "\" OR NEAR(", 10).unwrap().is_empty());
    // no words: the newest files
    assert_eq!(browse::search(&core, " ", 10).unwrap().len(), 2);

    let f = browse::file(&core, hits[0]["id"].as_str().unwrap()).unwrap();
    assert!(f["text"].as_str().unwrap().contains("вокзал о 7:15"), "{f}");
    assert_eq!(f["play"], Value::Null);
    assert!(
        std::path::Path::new(f["path"].as_str().unwrap()).is_file(),
        "{f}"
    );
    assert!(browse::file(&core, "немає").is_err());

    // no faces yet: no groups, and naming a group that is not there is refused
    let g = people::groups(&core, 8).unwrap();
    assert_eq!(g["groups"].as_array().unwrap().len(), 0, "{g}");
    // no groups yet: the tab is told why (no face model here, nothing waiting, no pictures)
    assert_eq!(g["model"], Value::Null, "{g}");
    assert_eq!(g["waiting"], 0, "{g}");
    assert_eq!(g["pictures"], 0, "{g}");
    assert!(people::name_group(&core, 1, "Оля").is_err());
    assert!(people::name_group(&core, 1, "  ").is_err());
}

#[test]
fn a_copy_of_the_real_archive_takes_no_imports() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("дані");
    let core = Core::open_or_create(&data).unwrap();
    // its originals are elsewhere, as in a copy of the real archive
    let elsewhere = dir.path().join("справжні оригінали");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let path = elsewhere.display().to_string();
    core.writer()
        .submit(skrynia_store::Priority::User, move |con| {
            con.execute("UPDATE volumes SET path=?", [path])?;
            Ok(())
        })
        .wait()
        .unwrap();
    let e = core.import(dir.path(), |_, _| {}).unwrap_err();
    assert!(e.contains("копія архіву"), "{e}");
}

/// An archive of the previous schema with old year/month folders: counted before it opens, then one
/// press brings it up (a copy of the base first) and moves the files.
#[test]
fn a_schema_8_archive_is_brought_up_and_its_old_folders_moved() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Моя Скриня");
    let core = Core::open_or_create(&data).unwrap();
    let loose = dir.path().join("з телефона");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::write(loose.join("старе фото.txt"), "по даті\n").unwrap();
    core.import_paths(&[loose.join("старе фото.txt")], None, |_, _| {})
        .unwrap();
    drop(core);
    common::as_schema(&Core::db(&data), 8);
    assert!(Core::open(&data).err().unwrap().contains("«Оновити архів»"));
    assert_eq!(Core::old_folders(&data, None), 1);
    let up = Core::upgrade(&data, None).unwrap();
    assert!(up["backup"].is_string(), "{up}");
    let core = Core::open(&data).unwrap();
    let done = core.to_root_run(|_, _| {}).unwrap();
    assert_eq!(done["moved"], 1, "{done}");
    assert!(data.join("Оригінали").join("старе фото.txt").is_file());
    assert_eq!(Core::old_folders(&data, None), 0);
}

fn says(tokens: &[u32]) -> Said {
    Said {
        tries: vec![tokens.to_vec()],
        silent: false,
    }
}

#[test]
fn dictation_session_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    // every window reads «Привіт світ.»: drafts while speaking, one final after the pause
    let fast = Scripted::new(
        (0..20)
            .map(|_| says(&[ts(0.0), 0, 1, 2, ts(1.5)]))
            .collect(),
    );
    let (tx, rx) = mpsc::channel::<Value>();
    let session = Session::start(Box::new(fast), None, tk, Options::default(), move |v| {
        let _ = tx.send(v);
    });
    let feeder = session.feeder();
    let mut sound = tone(300.0, 1.5);
    sound.extend(vec![0.0; 16_000]);
    for chunk in sound.chunks(4000) {
        feeder.feed(chunk);
    }
    // sound fed faster than real time may reach the core in one piece: a final, perhaps without drafts
    let first = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(
        first["event"] == "draft" || first["event"] == "final",
        "{first}"
    );
    let folder = dir.path().join(dictate::FOLDER);
    let saved = session.stop(Some(&folder)).unwrap();
    assert_eq!(saved["text"], "Привіт світ.\n", "{saved}");
    assert_eq!(saved["seconds"], 2.5);
    let wav = std::fs::read(saved["wav"].as_str().unwrap()).unwrap();
    assert_eq!(wav.len(), 44 + 2 * 40_000);
    let txt = std::fs::read_to_string(saved["txt"].as_str().unwrap()).unwrap();
    assert_eq!(txt, "Привіт світ.\n");
    let events: Vec<Value> = std::iter::once(first).chain(rx.try_iter()).collect();
    assert!(events.iter().any(|e| e["event"] == "final"), "{events:?}");

    // nothing said: nothing saved
    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    let quiet = Session::start(
        Box::new(Scripted::new(vec![])),
        None,
        tk,
        Options::default(),
        |_| {},
    );
    let out = quiet.stop(Some(&folder)).unwrap();
    assert_eq!(out["wav"], Value::Null);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
}

/// Opening an archive the window has not worked on: the work starts paused and writes nothing, and once
/// let go its progress notes stay few however fast the batches go, while the window's reads answer at once.
#[test]
fn a_paused_start_writes_nothing_and_progress_never_floods_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    for i in 0..400 {
        std::fs::write(
            src.join(format!("нотатка {i}.txt")),
            format!("Рядок {i}.\n"),
        )
        .unwrap();
    }
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    core.import(&src, |_, _| {}).unwrap();
    let queued = || {
        browse::overview(&core).unwrap()["waiting"]["parse"]
            .as_u64()
            .unwrap_or(0)
    };
    assert_eq!(queued(), 400);

    let (tx, rx) = mpsc::channel::<(std::time::Instant, Value)>();
    let work = Work::start_with(Arc::clone(&core), true, move |v| {
        let _ = tx.send((std::time::Instant::now(), v));
    });
    let (_, first) = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(first["paused"], true, "{first}");
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(queued(), 400, "a paused start reads nothing");

    let started = std::time::Instant::now();
    work.resume();
    let mut progress = 0;
    let mut slowest = Duration::ZERO;
    loop {
        // the window's own reads while the work runs
        let t = std::time::Instant::now();
        browse::overview(&core).unwrap();
        browse::search(&core, "", 300).unwrap();
        slowest = slowest.max(t.elapsed());
        let (_, v) = rx
            .recv_timeout(Duration::from_secs(120))
            .expect("work reports");
        if v["idle"] == false {
            progress += 1;
        } else if v["paused"] == false && v["left"].get("parse").is_none() {
            break;
        }
    }
    let spent = started.elapsed();
    let allowed = (spent.as_millis() / skrynia_app_core::work::TELL_EVERY.as_millis()) as usize + 2;
    assert!(progress <= allowed, "{progress} notes in {spent:?}");
    assert!(slowest < Duration::from_secs(2), "a read took {slowest:?}");
    assert_eq!(queued(), 0);
}

/// Search covers the whole archive: with no words every file comes, page after page, with the true total;
/// by words it also finds files the background work has not read yet (by their names and folders).
#[test]
fn search_pages_through_the_whole_archive_read_or_not() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("Поїздки");
    std::fs::create_dir_all(src.join("Львів")).unwrap();
    for i in 0..130 {
        std::fs::write(
            src.join(format!("нотатка {i}.txt")),
            format!("Рядок {i}.\n"),
        )
        .unwrap();
    }
    std::fs::write(src.join("Львів").join("вокзал.txt"), "Потяг о 7:15.\n").unwrap();
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    core.import(&src, |_, _| {}).unwrap();

    // nothing is read yet: the text index is empty, and still every file is found
    let mut seen = std::collections::BTreeSet::new();
    let mut offset = 0;
    loop {
        let page = browse::search_page(&core, " ", offset, 60).unwrap();
        assert_eq!(page["total"], 131, "{page}");
        let hits = page["hits"].as_array().unwrap();
        if hits.is_empty() {
            break;
        }
        for h in hits {
            assert!(
                seen.insert(h["id"].as_str().unwrap().to_string()),
                "no file twice"
            );
        }
        offset += hits.len();
    }
    assert_eq!(seen.len(), 131);

    // by a folder's name, before reading (and in another letter case)
    let page = browse::search_page(&core, "львів", 0, 60).unwrap();
    assert_eq!(page["total"], 1, "{page}");
    assert_eq!(page["hits"][0]["name"], "вокзал.txt");
    let page = browse::search_page(&core, "нотатка", 60, 60).unwrap();
    assert_eq!(page["total"], 130, "{page}");
    assert_eq!(page["hits"].as_array().unwrap().len(), 60);
}

/// The user's edits of a dictation's text are written over its saved text, and nothing else is written.
#[test]
fn dictation_text_rewrite_only_in_its_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(dictate::FOLDER);
    let (wav, txt) = dictate::save(&folder, &[0.0; 1600], "привіт світ").unwrap();
    dictate::rewrite(&[&folder], &txt, "привіт світ", "Привіт, світе!").unwrap();
    assert_eq!(std::fs::read_to_string(&txt).unwrap(), "Привіт, світе!");
    assert!(wav.is_file(), "the recording stays");
    // not a dictation's text: refused
    let other = dir.path().join("інше.txt");
    std::fs::write(&other, "x").unwrap();
    assert!(dictate::rewrite(&[&folder], &other, "x", "y").is_err());
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "x");
    assert!(dictate::rewrite(&[&folder], &wav, "x", "y").is_err());
}

/// Files and folders picked together become one import batch: each folder whole, each file by itself.
#[test]
fn picked_files_and_folders_become_one_batch() {
    let dir = tempfile::tempdir().unwrap();
    let trip = dir.path().join("Похід");
    std::fs::create_dir_all(trip.join("день 2")).unwrap();
    std::fs::write(trip.join("план.txt"), "Говерла\n").unwrap();
    std::fs::write(trip.join("день 2").join("нотатка.txt"), "Спуск\n").unwrap();
    let loose = dir.path().join("Інше");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::write(loose.join("квиток.txt"), "Потяг 7:15\n").unwrap();
    std::fs::write(loose.join("не це.txt"), "x\n").unwrap();
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());

    let s = core
        .import_paths(&[trip.clone(), loose.join("квиток.txt")], None, |_, _| {})
        .unwrap();
    assert_eq!(s["files"], 3, "{s}");
    assert_eq!(s["new"], 3, "{s}");
    let names: Vec<String> = browse::search(&core, "", 10)
        .unwrap()
        .iter()
        .map(|h| h["rel"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"Інше/квиток.txt".to_string()), "{names:?}");
    assert!(names.iter().any(|n| n.starts_with("Похід/")), "{names:?}");
    assert!(!names.iter().any(|n| n.ends_with("не це.txt")), "{names:?}");
    // nothing picked, or a path that is not there: refused, nothing written
    assert!(core.import_paths(&[], None, |_, _| {}).is_err());
    assert!(core
        .import_paths(&[dir.path().join("нема")], None, |_, _| {})
        .is_err());
}

/// New files go where the user chose, by their own names, a dropped folder with its own name and
/// everything under it; the tree at the left shows the archive's folders as they lie on disk.
#[test]
fn new_files_go_where_chosen_by_their_names() {
    let dir = tempfile::tempdir().unwrap();
    let trip = dir.path().join("Похід");
    std::fs::create_dir_all(trip.join("день 2")).unwrap();
    std::fs::write(trip.join("план.txt"), "Говерла\n").unwrap();
    std::fs::write(trip.join("день 2").join("нотатка.txt"), "Спуск\n").unwrap();
    let loose = dir.path().join("Інше");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::write(loose.join("план.txt"), "Інший план\n").unwrap();
    std::fs::write(loose.join("копія.txt"), "Говерла\n").unwrap();
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    let originals = data.join("Оригінали");

    // to the top: the folder by its name, the loose file by its own name
    let s = core
        .import_paths(&[trip.clone(), loose.join("план.txt")], Some(""), |_, _| {})
        .unwrap();
    assert_eq!(s["new"], 3, "{s}");
    assert!(originals.join("Похід/план.txt").is_file());
    assert!(originals.join("Похід/день 2/нотатка.txt").is_file());
    assert!(originals.join("план.txt").is_file());
    // the same bytes under another name are not copied again
    let s = core
        .import_paths(&[loose.join("копія.txt")], Some(""), |_, _| {})
        .unwrap();
    assert_eq!(s["new"], 0, "{s}");
    assert!(!originals.join("копія.txt").exists());
    // a name already taken by other bytes gets (2); nothing already there is moved or written over
    std::fs::write(loose.join("план.txt"), "Ще один план\n").unwrap();
    core.import_paths(&[loose.join("план.txt")], Some(""), |_, _| {})
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(originals.join("план.txt")).unwrap(),
        "Інший план\n"
    );
    assert_eq!(
        std::fs::read_to_string(originals.join("план (2).txt")).unwrap(),
        "Ще один план\n"
    );
    // into a chosen folder
    std::fs::write(loose.join("чек.txt"), "120 грн\n").unwrap();
    core.import_paths(&[loose.join("чек.txt")], Some("Покупки/2026"), |_, _| {})
        .unwrap();
    assert!(originals.join("Покупки/2026/чек.txt").is_file());
    // a folder that would lead out of the archive is refused
    assert!(core
        .import_paths(&[loose.join("чек.txt")], Some("../поза"), |_, _| {})
        .is_err());

    // the tree: the top's folders with their counts and its own files by their names on disk
    let top = browse::folder(&core, "").unwrap();
    let folders: Vec<(String, u64)> = top["folders"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap().to_string(), f["files"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        folders,
        vec![("Покупки".to_string(), 1), ("Похід".to_string(), 2)]
    );
    let names: Vec<&str> = top["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["disk_name"].as_str().unwrap())
        .collect();
    // «копія.txt» has the bytes of «Похід/план.txt»: kept once, still shown where it was put
    assert_eq!(names, vec!["копія.txt", "план (2).txt", "план.txt"]);
    assert_eq!(top["files"][0]["copy_of"], "Похід");
    assert_eq!(top["files"][0]["copy_name"], "план.txt");
    assert!(top["files"][1].get("copy_of").is_none());
    let inner = browse::folder(&core, "Похід").unwrap();
    assert_eq!(inner["folders"][0]["path"], "Похід/день 2");
    assert_eq!(inner["files"][0]["disk_name"], "план.txt");
    // the old layout (no place given) still files by year and month
    std::fs::write(loose.join("старе.txt"), "по даті\n").unwrap();
    core.import_paths(&[loose.join("старе.txt")], None, |_, _| {})
        .unwrap();
    let top = browse::folder(&core, "").unwrap();
    assert!(top["folders"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["name"].as_str().unwrap().len() == 4));

    // «Перекласти»: the count, then one press moves them
    let state = core.to_root_state().unwrap();
    assert_eq!(state["files"], 1, "{state}");
    assert_eq!(state["resume"], false, "{state}");
    assert!(!originals.join("старе.txt").exists());
    let mut seen = Vec::new();
    let done = core.to_root_run(|d, n| seen.push((d, n))).unwrap();
    assert_eq!(done["moved"], 1);
    assert_eq!(done["left"], 0);
    assert_eq!(seen.last(), Some(&(1, 1)));
    assert_eq!(core.to_root_state().unwrap()["files"], 0);
    assert!(originals.join("старе.txt").is_file());
    let top = browse::folder(&core, "").unwrap();
    assert!(!top["folders"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["name"].as_str().unwrap().len() == 4));
    // the user's own folders stay as they are
    assert!(originals.join("Похід/день 2/нотатка.txt").is_file());
}

/// A typed note is saved in its own folder and can be rewritten there; an empty one is not saved.
#[test]
fn typed_note_saved_and_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join(dictate::NOTES);
    let voice = dir.path().join(dictate::FOLDER);
    assert!(dictate::save_note(&notes, "  ").is_err());
    let txt = dictate::save_note(&notes, "Купити шкіру").unwrap();
    assert!(txt
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("Нотатка "));
    dictate::rewrite(
        &[&voice, &notes],
        &txt,
        "Купити шкіру",
        "Купити шкіру й нитки",
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(&txt).unwrap(),
        "Купити шкіру й нитки"
    );
    // a note's folder that is not named is refused
    assert!(dictate::rewrite(&[&voice], &txt, "", "x").is_err());

    // left empty, the note is removed at once; typed into again, it comes back under its name
    assert!(dictate::put_note(&notes, &txt, "Купити шкіру й нитки", "Купити нитки").unwrap());
    assert_eq!(std::fs::read_to_string(&txt).unwrap(), "Купити нитки");
    assert!(!dictate::put_note(&notes, &txt, "Купити нитки", " \n ").unwrap());
    assert!(!txt.exists());
    assert!(std::fs::read_dir(&notes).unwrap().next().is_none());
    assert!(dictate::put_note(&notes, &txt, "", "Знову").unwrap());
    assert!(txt.exists());
    // nothing outside the notes folder, and no other file there, is written or removed
    std::fs::create_dir_all(&voice).unwrap();
    let other = voice.join("Нотатка x.txt");
    std::fs::write(&other, "a").unwrap();
    assert!(dictate::put_note(&notes, &other, "a", "").is_err());
    assert!(other.exists());
    let plain = notes.join("список.txt");
    std::fs::write(&plain, "a").unwrap();
    assert!(dictate::put_note(&notes, &plain, "a", "").is_err());
    assert!(plain.exists());
}

/// A note open in the window and in another program at once: both write, and both texts stay, however many
/// times the window saves while he types.
#[test]
fn a_note_written_in_two_programs_keeps_both() {
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join(dictate::NOTES);
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
    let txt = dictate::save_note(&notes, "молоко\nхліб").unwrap();
    std::fs::write(&txt, "молоко\r\nхліб\r\nсіль\r\n").unwrap();
    let mut was = "молоко\nхліб".to_string();
    for text in ["молоко\nхліб ж", "молоко\nхліб житній", "молоко 2 л\nхліб житній"] {
        assert!(dictate::put_note(&notes, &txt, &was, text).unwrap());
        was = text.to_string();
    }
    assert_eq!(read(&txt), "молоко 2 л\r\nхліб житній\r\nсіль\r\n");
    // he empties it in the window: what the other program wrote is not his to lose
    assert!(dictate::put_note(&notes, &txt, &was, "").unwrap());
    assert_eq!(read(&txt).trim(), "сіль");
    assert!(dictate::put_note(&notes, &txt, "", "сіль і цукор").unwrap());
    assert_eq!(read(&txt).lines().collect::<Vec<_>>(), ["сіль і цукор", "сіль"]);

    // deleted in the other program: it does not come back by itself, but what he types is saved
    std::fs::remove_file(&txt).unwrap();
    assert!(!dictate::put_note(&notes, &txt, "сіль і цукор", "сіль і цукор").unwrap());
    assert!(!txt.exists());
    assert!(dictate::put_note(&notes, &txt, "сіль і цукор", "сіль, цукор").unwrap());
    assert_eq!(read(&txt), "сіль, цукор");
    // a file whose letters do not read is not written over
    std::fs::write(&txt, [0xd1, 0x20, 0xff]).unwrap();
    assert!(dictate::put_note(&notes, &txt, "сіль, цукор", "сіль").is_err());
    assert_eq!(std::fs::read(&txt).unwrap(), [0xd1, 0x20, 0xff]);

    // the text of a dictation goes the same way
    let voice = dir.path().join(dictate::FOLDER);
    let (_, txt) = dictate::save(&voice, &[0.0; 1600], "привіт світ\n").unwrap();
    std::fs::write(&txt, "привіт світ\nчуже\n").unwrap();
    dictate::rewrite(&[&voice], &txt, "привіт світ\n", "Привіт, світе").unwrap();
    dictate::rewrite(&[&voice], &txt, "Привіт, світе", "Привіт, світе!").unwrap();
    assert_eq!(read(&txt), "Привіт, світе!\nчуже\n");
}

/// A file put in the bin moves into the hidden `.trash` folder of the space, which the tree never shows;
/// restoring it moves it back to where it lay.
#[test]
fn bin_is_a_hidden_folder_in_the_space() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("джерело");
    std::fs::create_dir_all(src.join("а")).unwrap();
    std::fs::create_dir_all(src.join("б")).unwrap();
    std::fs::write(src.join("а").join("лист.txt"), "перший\n").unwrap();
    std::fs::write(src.join("б").join("лист.txt"), "другий\n").unwrap();
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    let originals = data.join("Оригінали");
    core.import_paths(&[src.join("а"), src.join("б")], Some(""), |_, _| {})
        .unwrap();
    let id_of = |dir: &str| -> String {
        browse::folder(&core, dir).unwrap()["files"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (a, b) = (id_of("а"), id_of("б"));
    let act = |name: &str, id: &str| {
        skrynia_app_core::pages::act(&core, name, &serde_json::json!({"files": [id]})).unwrap();
    };
    act("trash", &a);
    act("trash", &b);
    assert!(!originals.join("а/лист.txt").exists());
    assert_eq!(
        std::fs::read_to_string(originals.join(".trash/лист.txt")).unwrap(),
        "перший\n"
    );
    assert_eq!(
        std::fs::read_to_string(originals.join(".trash/лист (2).txt")).unwrap(),
        "другий\n"
    );
    // the tree never shows the bin
    let top = browse::folder(&core, "").unwrap();
    assert!(!top.to_string().contains(".trash"), "{top}");
    // the bin's page says where each file lies and where it lay
    let t = skrynia_app_core::pages::page(&core, "trash", &serde_json::json!({})).unwrap();
    assert_eq!(t["total"], 2);
    let lies: Vec<&str> = t["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["was"].as_str().unwrap())
        .collect();
    assert!(lies.contains(&"а/лист.txt") && lies.contains(&"б/лист.txt"), "{t}");
    // and who put each file there: here the user, with no way written down
    for f in t["files"].as_array().unwrap() {
        assert_eq!(f["origin"]["kind"], "user", "{t}");
        assert_eq!(f["origin"]["restored"], 0, "{t}");
    }
    // back to where it lay; a second trash of a file already there changes nothing
    act("trash", &b);
    act("restore", &b);
    assert_eq!(
        std::fs::read_to_string(originals.join("б/лист.txt")).unwrap(),
        "другий\n"
    );
    assert!(!originals.join(".trash/лист (2).txt").exists());
    assert!(originals.join(".trash/лист.txt").is_file());
    // a name taken meanwhile gets (2) on the way back
    std::fs::write(originals.join("а/лист.txt"), "новий\n").unwrap();
    act("restore", &a);
    assert_eq!(
        std::fs::read_to_string(originals.join("а/лист (2).txt")).unwrap(),
        "перший\n"
    );
    assert_eq!(
        browse::folder(&core, "а").unwrap()["files"][0]["disk_name"],
        "лист (2).txt"
    );
    // put back in with the Delete key: the bin says so, and that it was taken out before
    skrynia_app_core::pages::act(&core, "trash", &serde_json::json!({"files": [b], "how": "key"})).unwrap();
    let t = skrynia_app_core::pages::page(&core, "trash", &serde_json::json!({})).unwrap();
    let o = &t["files"][0]["origin"];
    assert_eq!((o["kind"].as_str(), o["how"].as_str(), o["restored"].as_i64()), (Some("user"), Some("key"), Some(1)), "{t}");
}

#[test]
fn selected_files_say_which_labels_they_carry() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    for (n, t) in [("а.txt", "перший\n"), ("б.txt", "другий\n"), ("в.txt", "третій\n")] {
        std::fs::write(src.join(n), t).unwrap();
    }
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    core.import_paths(&[src.clone()], Some(""), |_, _| {}).unwrap();
    let files = browse::folder(&core, "файли").unwrap()["files"].clone();
    let ids: Vec<String> = files
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 3, "{files}");
    let act = |name: &str, args: Value| skrynia_app_core::pages::act(&core, name, &args).unwrap();
    let neon = act("mark", serde_json::json!({"files": [&ids[0], &ids[1]], "name": "Neon", "sign": 1}))["label"]
        .as_str()
        .unwrap()
        .to_string();
    act("mark", serde_json::json!({"files": [&ids[2]], "name": "Шрайк", "sign": 1}));
    let sel = |files: &[String]| {
        skrynia_app_core::pages::page(&core, "selection_labels", &serde_json::json!({ "files": files })).unwrap()
    };
    // all three: Neon on two of them first, then the one only the third has
    let all = sel(&ids);
    assert_eq!(all["files"], 3, "{all}");
    assert_eq!(all["labels"][0]["name"], "Neon", "{all}");
    assert_eq!(all["labels"][0]["count"], 2, "{all}");
    assert_eq!(all["labels"][1]["name"], "Шрайк", "{all}");
    assert_eq!(all["labels"][1]["count"], 1, "{all}");
    assert_eq!(all["labels"][1]["files"][0], ids[2].as_str(), "{all}");
    // taking Neon off the selected files: it is no longer theirs
    act("mark", serde_json::json!({"files": [&ids[0], &ids[1]], "label": neon, "sign": -1}));
    let two = sel(&ids[..2]);
    assert!(two["labels"].as_array().unwrap().is_empty(), "{two}");
    assert!(sel(&[]).to_string().contains("\"labels\":[]"));
}
