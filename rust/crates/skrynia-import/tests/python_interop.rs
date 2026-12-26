//! Python and Rust import the same folder and look for duplicates in the same files; what they leave in
//! their archives must be the same. Then each side imports into the other's archive and finds nothing new.
//!
//! Needs Python 3.10+ with the repository's `skrynia` package and its imaging libraries (Pillow) importable.
//! Without Python the test is skipped; set `SKRYNIA_REQUIRE_PYTHON=1` to make it fail instead.
//! `SKRYNIA_PYTHON` selects the interpreter.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use rusqlite::params;
use serde_json::{json, Value};
use skrynia_import::{dups, import_folder};
use skrynia_store::{Archive, Priority, Writer};

fn tool() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/interop_python.py")
}

fn python() -> Option<String> {
    let candidates = match std::env::var("SKRYNIA_PYTHON") {
        Ok(p) => vec![p],
        Err(_) => vec!["python3".into(), "python".into()],
    };
    let check = format!(
        "import sys; sys.path.insert(0, {:?}); sys.exit(sys.version_info < (3, 10)); import skrynia.importer, skrynia.dups",
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").display().to_string()
    );
    for candidate in candidates {
        let ok = Command::new(&candidate)
            .args(["-I", "-X", "utf8", "-c", &check])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return Some(candidate);
        }
    }
    if std::env::var("SKRYNIA_REQUIRE_PYTHON").is_ok_and(|v| v == "1") {
        panic!("Python 3.10+ with the skrynia package and Pillow is required for the interop test");
    }
    None
}

fn run(python: &str, args: &[&str]) -> Value {
    let out = Command::new(python)
        .args(["-I", "-X", "utf8"])
        .arg(tool())
        .args(args)
        .output()
        .expect("python runs");
    assert!(
        out.status.success(),
        "python {args:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("python prints JSON")
}

fn writer_on(dir: &Path) -> Writer {
    // an archive Python made is schema 9; schema 10 only adds the user's own store
    skrynia_store::upgrade::upgrade(&dir.join("skrynia.sqlite")).unwrap();
    Writer::start(Archive::open(dir.join("skrynia.sqlite")).unwrap())
}

/// The folder both sides import: copies, dates from EXIF, names, a video and the file's own time, a
/// project, and what is never imported.
fn source(root: &Path) {
    for (name, when, salt) in [
        ("Фото/a.jpg", "2019:08:10 14:00:00", 1),
        ("Фото/c.jpg", "2019:08:10 14:00:05", 3),
        ("Фото/d.jpg", "2020:01:02 09:30:00", 4),
        ("Фото/e.jpg", "2021:05:06 18:00:00", 5),
        ("Фото/f.jpg", "2021:05:06 18:00:01", 6),
        ("Телефон/b.jpg", "2019:08:10 14:00:00", 2),
    ] {
        write(&root.join(name), &jpeg_with_exif(when, salt));
    }
    // an exact copy under another name
    write(
        &root.join("WhatsApp/a (1).jpg"),
        &jpeg_with_exif("2019:08:10 14:00:00", 1),
    );
    write(
        &root.join("Screenshot_2023-04-15-18-30-00.png"),
        b"\x89PNG\r\n\x1a\nnot a picture",
    );
    write(
        &root.join("IMG_20180704_101500.mp4"),
        &mp4_created(EPOCH_1904 + 1_456_833_600),
    );
    write(
        &root.join("clip.mov"),
        &mp4_created(EPOCH_1904 + 1_456_833_600 + 60),
    );
    let plain = root.join("нотатки/список покупок.txt");
    write(&plain, "хліб, молоко".as_bytes());
    set_mtime(&plain, 1_434_369_600);
    write(&root.join("нотатки/звіт.pdf"), b"%PDF-1.4\n%fake");
    write(
        &root.join("Bagling/package.json"),
        br#"{"name": "bagling"}"#,
    );
    write(&root.join("Bagling/src/app.js"), b"console.log('hi')");
    write(
        &root.join("Bagling/node_modules/x/index.js"),
        b"module.exports = 1",
    );
    write(&root.join(".cache/x.txt"), b"hidden");
    write(&root.join("Thumbs.db"), b"t");
    write(&root.join("._a.jpg"), b"apple double");
}

/// The picture hashes and dates the reading step would have saved; the same on both archives.
fn set_hashes(dir: &Path) {
    let con = rusqlite::Connection::open(dir.join("skrynia.sqlite")).unwrap();
    for (name, px, dh, w, h, taken) in [
        (
            "a.jpg",
            "px1:1",
            "00000000ffffffff",
            4000,
            3000,
            "2019-08-10T14:00:00",
        ),
        (
            "b.jpg",
            "px1:1",
            "00000000ffffffff",
            4000,
            3000,
            "2019-08-10T14:00:00",
        ),
        (
            "c.jpg",
            "px2:1",
            "00000000fffffffe",
            2000,
            1500,
            "2019-08-10T14:00:05",
        ),
        (
            "d.jpg",
            "px3:1",
            "0f0f0f0f0f0f0f0f",
            3000,
            3000,
            "2020-01-02T09:30:00",
        ),
        (
            "e.jpg",
            "px4:1",
            "f0f0f0f00f0f0f0f",
            1000,
            1000,
            "2021-05-06T18:00:00",
        ),
        (
            "f.jpg",
            "px4:6",
            "f0f0f0f00f0f0f0f",
            1000,
            1000,
            "2021-05-06T18:00:01",
        ),
    ] {
        let n = con
            .execute(
                "UPDATE files SET pixel_hash=?, dhash=?, width=?, height=?, taken_at=?, date_source='exif'
                 WHERE id IN (SELECT file_id FROM origins WHERE rel LIKE '%/' || ?)",
                params![px, dh, w, h, taken, name],
            )
            .unwrap();
        assert_eq!(n, 1, "{name}");
    }
}

fn group_named(dump: &Value, starting: &str) -> String {
    dump["statements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s[0].as_str().unwrap().to_string())
        .find(|n| n.starts_with(starting))
        .unwrap_or_else(|| panic!("no group {starting} in {}", dump["statements"]))
}

#[test]
fn python_and_rust_import_and_find_duplicates_alike() {
    let Some(py) = python() else {
        eprintln!("skipped: no Python 3.10+ with skrynia and Pillow found");
        return;
    };
    let src_dir = tempfile::tempdir().unwrap();
    let src = src_dir.path().join("звалка");
    source(&src);
    let python_dir = tempfile::tempdir().unwrap();
    let rust_dir = tempfile::tempdir().unwrap();
    let (p, r, s) = (
        python_dir.path().to_str().unwrap(),
        rust_dir.path().to_str().unwrap(),
        src.to_str().unwrap(),
    );

    // 1. Both import the folder.
    let py_stats = run(&py, &["import", p, s]);
    let mut archive = Archive::create(rust_dir.path().join("skrynia.sqlite")).unwrap();
    archive
        .ensure_defaults(&rust_dir.path().join("Оригінали"))
        .unwrap();
    let writer = Writer::start(archive);
    let imported = import_folder(&writer, rust_dir.path(), &src, |_| {}).unwrap();
    let mut rust_stats = imported.to_json();
    rust_stats.remove("seconds");
    // batches are numbered by the clock now (docs/journal.md), Python counts them from 1
    rust_stats.insert("batch".into(), json!(1));
    writer.close();
    assert_eq!(Value::Object(rust_stats), py_stats, "import stats");
    let (py_dump, rust_dump) = (run(&py, &["dump", p]), run(&py, &["dump", r]));
    let rust_dump: Value =
        serde_json::from_str(&rust_dump.to_string().replace(&imported.batch.to_string(), "1")).unwrap();
    for key in [
        "files",
        "locations",
        "read_only",
        "origins",
        "journal",
        "tasks",
        "batches",
        "statements",
    ] {
        assert_eq!(rust_dump[key], py_dump[key], "after import: {key}");
    }
    assert_eq!(py_dump["files"].as_array().unwrap().len(), 13);
    assert_eq!(py_dump["read_only"].as_array().unwrap().len(), 13);

    // 2. Each side imports the folder into the other's archive and finds nothing new.
    let again = run(&py, &["import", r, s]);
    assert_eq!(again["unchanged"], 14, "{again}");
    assert_eq!(
        (again["new"].clone(), again["copies"].clone()),
        (json!(0), json!(0))
    );
    // Python goes on with its archive as it was: this schema keeps his answers where it does not look
    let db = python_dir.path().join("skrynia.sqlite");
    std::fs::copy(&db, python_dir.path().join("as it was")).unwrap();
    let writer = writer_on(python_dir.path());
    let again = import_folder(&writer, python_dir.path(), &src, |_| {}).unwrap();
    writer.close();
    for end in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(python_dir.path().join(format!("skrynia.sqlite{end}")));
    }
    std::fs::rename(python_dir.path().join("as it was"), &db).unwrap();
    assert_eq!((again.unchanged, again.new, again.copies), (14, 0, 0));

    // 3. Both look for duplicates in the same pictures.
    set_hashes(python_dir.path());
    set_hashes(rust_dir.path());
    let py_refresh = run(&py, &["refresh", p]);
    let writer = writer_on(rust_dir.path());
    let rust_refresh = dups::refresh(&writer).unwrap();
    assert_eq!(
        json!({"groups": rust_refresh.groups, "trashed": rust_refresh.trashed, "ask": rust_refresh.ask}),
        py_refresh
    );
    assert_eq!(py_refresh, json!({"groups": 2, "trashed": 0, "ask": 2}));
    let (py_dump, rust_dump) = (run(&py, &["dump", p]), run(&py, &["dump", r]));
    assert_eq!(
        rust_dump["statements"], py_dump["statements"],
        "duplicate groups"
    );

    // 4. «Лишити всі» on one group: neither side asks about it again.
    let group = group_named(&py_dump, "Дублікати · 2021-05-06");
    run(&py, &["keep-all", p, &group]);
    let lid: String = Archive::reader(rust_dir.path().join("skrynia.sqlite"))
        .unwrap()
        .query_row(
            "SELECT id FROM label_details WHERE name=?",
            [&group],
            |row| row.get(0),
        )
        .unwrap();
    writer
        .submit(Priority::User, move |con| dups::keep_all(con, &lid))
        .wait()
        .unwrap();
    let py_refresh = run(&py, &["refresh", p]);
    let rust_refresh = dups::refresh(&writer).unwrap();
    assert_eq!(py_refresh["ask"], 1);
    assert_eq!(rust_refresh.ask, 1);
    let (py_dump, rust_dump) = (run(&py, &["dump", p]), run(&py, &["dump", r]));
    assert_eq!(
        rust_dump["statements"], py_dump["statements"],
        "after keep all"
    );
    let kept = skrynia_store::answers::value(
        &Archive::reader(rust_dir.path().join("skrynia.sqlite")).unwrap(),
        skrynia_store::answers::KEEP_ALL,
    )
    .unwrap();
    assert_eq!(kept, py_dump["meta_keep_all"]);

    // 5. Files in the trash: one that went there as a duplicate stays in its group but is not the one to
    // keep; one the user threw out himself leaves the groups.
    for dir in [python_dir.path(), rust_dir.path()] {
        let con = rusqlite::Connection::open(dir.join("skrynia.sqlite")).unwrap();
        for (name, extra) in [
            (
                "b.jpg",
                r#"json_set(extra,'$.dedupe',json('{"чому":"менший кадр"}'))"#,
            ),
            ("d.jpg", "extra"),
        ] {
            con.execute(
                &format!(
                    "UPDATE files SET trashed_at='2026-12-12T01:00:00', extra={extra}
                     WHERE id IN (SELECT file_id FROM origins WHERE rel LIKE '%/{name}')"
                ),
                [],
            )
            .unwrap();
        }
        // since schema 11 what he chose among duplicates is kept beside the file, not in its extra
        if dir == rust_dir.path() {
            con.execute(
                r#"INSERT INTO user_facts(file_id,chose,at)
                   SELECT DISTINCT file_id,'{"чому":"менший кадр"}','2026-12-12T01:00:00' FROM origins
                   WHERE rel LIKE '%/b.jpg'"#,
                [],
            )
            .unwrap();
        }
    }
    let py_refresh = run(&py, &["refresh", p]);
    let rust_refresh = dups::refresh(&writer).unwrap();
    assert_eq!(py_refresh["groups"], rust_refresh.groups);
    assert_eq!(py_refresh["ask"], rust_refresh.ask);
    let (py_dump, rust_dump) = (run(&py, &["dump", p]), run(&py, &["dump", r]));
    assert_eq!(
        rust_dump["statements"], py_dump["statements"],
        "with files in the trash"
    );

    // 6. A refresh of the archive the Python side made, brought to this schema, changes nothing.
    let writer_py = writer_on(python_dir.path());
    dups::refresh(&writer_py).unwrap();
    writer_py.close();
    assert_eq!(run(&py, &["dump", p])["statements"], py_dump["statements"]);
    assert_eq!(run(&py, &["dump", r])["statements"], py_dump["statements"]);
    writer.close();
}
