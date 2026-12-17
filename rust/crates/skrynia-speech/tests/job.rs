//! The speech job on a real archive, with the stand-in model (the real one is installed only by the setup
//! step) and the sound taken by ffmpeg from real files: a voice message, a video with sound, a silent
//! video and a broken file.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_import::import::import_folder;
use skrynia_media::tools::Tools;
use skrynia_parse::parse::{self, Options};
use skrynia_speech::job::{self, Counts, Sound};
use skrynia_speech::stand_in::{tokenizer_json, ts, Said, Scripted, Voices};
use skrynia_speech::tokens::Tokenizer;
use skrynia_store::{Archive, Priority, Writer};

fn ffmpeg() -> Option<std::path::PathBuf> {
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| {
                p.join(if cfg!(windows) {
                    "ffmpeg.exe"
                } else {
                    "ffmpeg"
                })
            })
            .find(|p| p.is_file())
    });
    if found.is_none() && std::env::var("SKRYNIA_REQUIRE_FFMPEG").as_deref() == Ok("1") {
        panic!("ffmpeg is required (SKRYNIA_REQUIRE_FFMPEG=1) but not on PATH");
    }
    found
}

fn make(ff: &Path, args: &[&str], out: &Path) {
    let status = Command::new(ff)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .arg(out)
        .status()
        .unwrap();
    assert!(status.success(), "{out:?}");
}

fn fid(con: &Connection, name: &str) -> String {
    con.query_row(
        "SELECT file_id FROM origins WHERE rel LIKE ?",
        [format!("%{name}")],
        |r| r.get(0),
    )
    .unwrap()
}

fn one<T: rusqlite::types::FromSql>(con: &Connection, sql: &str, p: &str) -> T {
    con.query_row(sql, [p], |r| r.get(0)).unwrap()
}

fn result(con: &Connection, id: &str) -> Value {
    job::result(con, id).unwrap().unwrap()
}

#[test]
fn voice_and_video_sound_become_searchable_text_with_times() {
    let Some(ff) = ffmpeg() else {
        eprintln!("ffmpeg not found: skipped");
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("телефон");
    std::fs::create_dir_all(&folder).unwrap();
    make(
        &ff,
        &["-f", "lavfi", "-i", "sine=f=440:d=3", "-c:a", "libopus"],
        &folder.join("голосове.ogg"),
    );
    make(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=160x120:r=10:d=4",
            "-f",
            "lavfi",
            "-i",
            "sine=f=300:d=4",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ],
        &folder.join("зі звуком.mp4"),
    );
    make(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=160x120:r=10:d=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ],
        &folder.join("німе.mp4"),
    );
    std::fs::write(folder.join("зламане.mp3"), b"this is not a sound at all").unwrap();
    std::fs::write(folder.join("нотатка.txt"), "звичайний текст").unwrap();

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("дані");
    std::fs::create_dir_all(&data).unwrap();
    let db = data.join("skrynia.sqlite");
    let mut archive = Archive::create(&db).unwrap();
    archive.ensure_defaults(&data.join("Оригінали")).unwrap();
    let writer = Writer::start(archive);
    import_folder(&writer, &data, &folder, |_| {}).unwrap();
    let reader = Archive::reader(&db).unwrap();
    let stop = AtomicBool::new(false);

    // reading the files queues every sound and video, and nothing else
    let mut opt = Options::for_archive(&db);
    opt.enqueue_speech = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let queued: i64 = one(
        &reader,
        "SELECT COUNT(*) FROM tasks WHERE kind=? AND state='queued'",
        "speech",
    );
    assert_eq!(queued, 4);

    let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
    let said = Said {
        tries: vec![vec![ts(0.0), 0, 1, 2, ts(1.5)]],
        silent: false,
    };
    let mut engine = Scripted::new(vec![said]);

    // without ffmpeg everything waits
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &tk,
        None,
        &Sound::default(),
        None,
        &stop,
        |_, _| {},
        |_, _| {},
    )
    .unwrap();
    assert_eq!(
        c,
        Counts {
            waiting: 4,
            ..Counts::default()
        }
    );
    assert_eq!(engine.encoded, 0);

    let sound = Sound {
        tools: Tools::with_ffmpeg(Some(ff)),
        ..Sound::default()
    };
    let mut heard = Vec::new();
    let mut voices = Voices::default();
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &tk,
        Some(&mut voices),
        &sound,
        None,
        &stop,
        |_, _| {},
        |_, s| heard.push(s),
    )
    .unwrap();
    assert_eq!((c.spoken, c.silent, c.failed, c.waiting), (2, 1, 1, 0));
    assert!(c.engine_error.is_none());
    assert_eq!(engine.encoded, 2, "one window for each sound");
    assert!(heard.iter().any(|s| (*s - 3.0).abs() < 0.1), "{heard:?}");

    let voice = fid(&reader, "голосове.ogg");
    let r = result(&reader, &voice);
    assert_eq!(r["language"], "uk");
    assert_eq!(r["sound"], true);
    assert_eq!(r["segments"][0]["start"], 0.0);
    assert_eq!(r["segments"][0]["end"], 1.5);
    assert_eq!(r["text"], "Привіт світ.");
    assert!((r["duration"].as_f64().unwrap() - 3.0).abs() < 0.1);
    // one voice: told apart, but not shown on every line
    assert_eq!(r["segments"][0]["speaker"], 0);
    assert_eq!(r["speakers"][0]["label"], "Мовець 1");
    assert_eq!(r["voices_model"], "voices-stand-in");
    assert_eq!(voices.calls, 2, "one phrase in each of the two sounds");
    assert_eq!(job::timed_text(&r), "[0:00] Привіт світ.");
    let model: String = one(
        &reader,
        "SELECT model FROM results WHERE file_id=? AND step='speech'",
        &voice,
    );
    assert_eq!(model, "stand-in");
    // found by what is said in it
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &voice);
    assert!(body.ends_with("Привіт світ."), "{body:?}");

    let silent = fid(&reader, "німе.mp4");
    let r = result(&reader, &silent);
    assert_eq!(
        (r["sound"].clone(), r["text"].clone()),
        (json!(false), json!(""))
    );

    let broken = fid(&reader, "зламане.mp3");
    let (state, error): (String, String) = reader
        .query_row(
            "SELECT state, error FROM tasks WHERE kind='speech' AND file_id=?",
            [&broken],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, "error");
    assert!(error.starts_with("не вдалося взяти звук"), "{error}");

    // text on the video's frames and what is said in it are searched together, each replaced by its
    // newer reading
    let video = fid(&reader, "зі звуком.mp4");
    let v = video.clone();
    writer
        .submit(Priority::Background, move |con| {
            skrynia_ocr::job::save(con, &v, "ocr-stand-in", &json!({"text": "ВИХІД 3"}))
        })
        .wait()
        .unwrap();
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &video);
    assert!(body.ends_with("ВИХІД 3\n\nПривіт світ."), "{body:?}");
    let v = video.clone();
    writer
        .submit(Priority::Background, move |con| {
            job::save(con, &v, "stand-in", &json!({"text": "Як справи?"}))
        })
        .wait()
        .unwrap();
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &video);
    assert!(body.ends_with("ВИХІД 3\n\nЯк справи?"), "{body:?}");
    assert!(!body.contains("Привіт"), "{body:?}");

    // reading the file again keeps the recognised text in search
    let v = video.clone();
    writer
        .submit(Priority::User, move |con| {
            skrynia_store::queue::enqueue(con, "parse", &v, None, 0)
        })
        .wait()
        .unwrap();
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let after: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &video);
    assert_eq!(after, body);

    // everything has a reading now; only the broken one is offered again
    assert_eq!(job::queue_all(&writer).unwrap(), 1);
}
