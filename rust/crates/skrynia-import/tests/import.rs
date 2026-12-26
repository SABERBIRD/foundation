//! Import on its own, without Python: the cases of tests/test_core.py that import alone decides, and the
//! promises of the Rust side (the user's writes are not held up by an import).

mod common;

use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::*;
use rusqlite::Connection;
use serde_json::Value;
use skrynia_import::import::{self, check, import_folder, store, Origin, Source};
use skrynia_store::{Archive, Priority};

fn reader(dir: &tempfile::TempDir) -> Connection {
    Archive::reader(dir.path().join("skrynia.sqlite")).unwrap()
}

fn rows(con: &Connection, sql: &str) -> Vec<Vec<String>> {
    let mut stmt = con.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |r| {
        (0..n)
            .map(|i| {
                Ok(match r.get::<_, rusqlite::types::Value>(i)? {
                    rusqlite::types::Value::Null => "NULL".into(),
                    rusqlite::types::Value::Integer(v) => v.to_string(),
                    rusqlite::types::Value::Real(v) => v.to_string(),
                    rusqlite::types::Value::Text(v) => v,
                    rusqlite::types::Value::Blob(_) => "<blob>".into(),
                })
            })
            .collect()
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

fn one(con: &Connection, sql: &str) -> String {
    rows(con, sql).remove(0).remove(0)
}

#[test]
fn exact_copy_is_stored_once_with_both_origins() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    let photo = jpeg_with_exif("2019:08:10 14:00:00", 1);
    write(&src.join("Camera/IMG_2036.jpg"), &photo);
    write(&src.join("WhatsApp Images/IMG_2036 (1).jpg"), &photo);
    write(&src.join("notes.txt"), "Привіт".as_bytes());
    let stats = import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    assert_eq!(
        (stats.files, stats.new, stats.copies, stats.errors),
        (3, 2, 1, 0)
    );
    let con = reader(&dir);
    let fid = one(
        &con,
        "SELECT file_id FROM origins WHERE rel LIKE '%IMG_2036 (1)%'",
    );
    assert_eq!(
        import::origins_of(&con, &fid).unwrap(),
        vec![
            "звалка/Camera/IMG_2036.jpg",
            "звалка/WhatsApp Images/IMG_2036 (1).jpg"
        ]
    );
    assert_eq!(one(&con, "SELECT COUNT(*) FROM files"), "2");
    // the copy is recorded in the journal and queues reading again (new name and path signals)
    let actions = rows(&con, "SELECT action FROM journal ORDER BY id");
    let actions: Vec<&str> = actions.iter().map(|r| r[0].as_str()).collect();
    // files go in path order, as the system orders names (`path_key`): Camera/, WhatsApp Images/, then notes.txt
    // (upper case sorts first); on Windows case does not count, so notes.txt comes before WhatsApp Images/
    let order = if cfg!(windows) {
        ["import-start", "add", "add", "copy-seen", "import-end"]
    } else {
        ["import-start", "add", "copy-seen", "add", "import-end"]
    };
    assert_eq!(actions, order);
    assert_eq!(
        rows(
            &con,
            &format!("SELECT kind, priority FROM tasks WHERE file_id='{fid}'")
        ),
        vec![vec!["parse".to_string(), "10".to_string()]]
    );
    // real type, kind, owner's personal space
    assert_eq!(
        rows(
            &con,
            &format!("SELECT ext, sniffed, kind FROM files WHERE id='{fid}'")
        ),
        vec![vec![".jpg".to_string(), "jpeg".into(), "image".into()]]
    );
    let space: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
             WHERE l.name='особисте:1' AND fl.source='user'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(space, 2);
    // the batch keeps its stats in the Python form
    let stored: Value = serde_json::from_str(&one(&con, "SELECT stats FROM batches")).unwrap();
    assert_eq!(stored["copies"], 1);
    assert_eq!(stored["new"], 2);
    assert!(stored.get("error_list").is_none());
}

#[test]
fn originals_are_filed_by_date() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    // EXIF wins; tests/test_core.py test_originals_by_date
    write(
        &src.join("IMG_2034.jpg"),
        &jpeg_with_exif("2019:08:10 14:00:00", 2),
    );
    // a date in the name
    write(
        &src.join("Screenshot_2023-04-15-18-30-00.png"),
        b"not really a png",
    );
    // the creation time of a video (2016-03-01 12:00 UTC)
    write(
        &src.join("clip.mov"),
        &mp4_created(EPOCH_1904 + 1_456_833_600),
    );
    // the file's own time (2015-06-15 12:00 UTC)
    let plain = src.join("plain.bin");
    write(&plain, b"\x01\x02");
    set_mtime(&plain, 1_434_369_600);
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    let con = reader(&dir);
    let rel = |name: &str| {
        one(
            &con,
            &format!(
                "SELECT l.rel_path FROM locations l JOIN origins o ON o.file_id=l.file_id
                 WHERE o.rel LIKE '%{name}'"
            ),
        )
    };
    assert!(rel("IMG_2034.jpg").starts_with("2019/08/2019-08-10_140000_"));
    assert!(rel("Screenshot_2023-04-15-18-30-00.png").starts_with("2023/04/2023-04-15_183000_"));
    assert!(rel("clip.mov").starts_with("2016/03/2016-03-01_"));
    assert!(rel("clip.mov").ends_with(".mov"));
    assert!(rel("plain.bin").starts_with("2015/06/2015-06-15_"));
    // the name is the date and the start of the file's hash
    let r = rel("IMG_2034.jpg");
    let fid = one(
        &con,
        "SELECT file_id FROM origins WHERE rel LIKE '%IMG_2034.jpg'",
    );
    assert_eq!(r, format!("2019/08/2019-08-10_140000_{}.jpg", &fid[..4]));
    // originals are read-only
    let stored = volume(&dir).join(&r);
    assert!(fs::metadata(&stored).unwrap().permissions().readonly());
    assert_eq!(import::sha256_file(&stored).unwrap(), fid);
    // nothing is left half-copied
    let incoming: Vec<_> = fs::read_dir(volume(&dir).join(".incoming"))
        .map(|d| d.collect())
        .unwrap_or_default();
    assert!(incoming.is_empty());
}

#[test]
fn a_project_folder_is_kept_whole_without_generated_folders() {
    // tests/test_core.py test_project, the import part
    let (dir, writer) = new_writer();
    let proj = dir.path().join("звалка/Bagling");
    write(&proj.join("package.json"), br#"{"name": "bagling"}"#);
    write(&proj.join("src/app.js"), b"console.log('hi')");
    write(
        &proj.join("node_modules/left-pad/index.js"),
        b"module.exports = 1",
    );
    write(&proj.join("bin/Debug/app.exe"), b"MZ0000");
    write(&proj.join("assets/icon.png"), b"\x89PNG\r\n\x1a\nicon");
    // generated folders outside a project are kept, except the ones skipped anywhere
    write(&dir.path().join("звалка/Other/bin/tool.txt"), b"tool");
    write(&dir.path().join("звалка/Other/__pycache__/x.pyc"), b"x");
    // hidden folders, system clutter, Office lock files and Скриня's own data are never imported
    write(&dir.path().join("звалка/.hidden/a.txt"), b"a");
    write(&dir.path().join("звалка/Thumbs.db"), b"t");
    write(&dir.path().join("звалка/~$report.docx"), b"lock");
    write(&dir.path().join("звалка/дані/skrynia.txt"), b"own data");
    let stats = import_folder(
        &writer,
        &dir.path().join("звалка/дані"),
        &dir.path().join("звалка"),
        |_| {},
    )
    .unwrap();
    assert_eq!(
        stats.projects.into_iter().collect::<Vec<_>>(),
        vec![("звалка/Bagling".to_string(), "Bagling".to_string())]
    );
    assert_eq!(stats.skipped_regen_dirs, 3);
    let con = reader(&dir);
    let mut rels: Vec<String> = rows(&con, "SELECT rel FROM origins")
        .into_iter()
        .map(|r| r[0].clone())
        .collect();
    rels.sort();
    assert_eq!(
        rels,
        [
            "звалка/Bagling/assets/icon.png",
            "звалка/Bagling/package.json",
            "звалка/Bagling/src/app.js",
            "звалка/Other/bin/tool.txt",
        ]
    );
}

#[test]
fn a_second_import_reads_nothing_again() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    for i in 0..5 {
        write(
            &src.join(format!("f{i}.txt")),
            format!("file {i}").as_bytes(),
        );
    }
    let first = import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    assert_eq!(first.new, 5);
    let second = import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    assert_eq!((second.unchanged, second.new, second.copies), (5, 0, 0));
    // a changed file is imported as a new file; the old one stays
    write(&src.join("f0.txt"), b"changed");
    let third = import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    assert_eq!((third.unchanged, third.new), (4, 1));
    assert_eq!(one(&reader(&dir), "SELECT COUNT(*) FROM files"), "6");
}

#[test]
fn an_import_stopped_before_recording_reuses_the_copied_file() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    write(
        &src.join("IMG_2034.jpg"),
        &jpeg_with_exif("2019:08:10 14:00:00", 3),
    );
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    writer.close();
    // a second archive on the same originals folder: the file is on disk but not in its database
    let db2 = dir.path().join("second.sqlite");
    let mut archive = Archive::create(&db2).unwrap();
    archive.ensure_defaults(&volume(&dir)).unwrap();
    let writer2 = skrynia_store::Writer::start(archive);
    let stats = import_folder(&writer2, &dir.path().join("дані"), &src, |_| {}).unwrap();
    assert_eq!(stats.new, 1);
    let files: Vec<_> = walk_files(&volume(&dir));
    assert_eq!(files.len(), 1, "no second copy: {files:?}");
}

fn walk_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out
}

#[test]
fn bytes_from_memory_are_stored_with_their_parent() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    write(&src.join("letter.eml"), b"From: a@b\nSubject: hi\n\nbody");
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    let con = reader(&dir);
    let parent = one(&con, "SELECT id FROM files");
    let batch: i64 = one(&con, "SELECT id FROM batches").parse().unwrap();
    let (fid, new) = store(
        &writer,
        &con,
        Source::Bytes(b"%PDF-1.4 attachment"),
        &Origin {
            name: "рахунок.pdf",
            origin_path: "letter.eml/рахунок.pdf",
            rel: "звалка/letter.eml/рахунок.pdf",
            mtime: None,
            ctime: None,
            batch_id: batch,
            parent_file_id: Some(&parent),
            volume_id: None,
            place: None,
        },
    )
    .unwrap();
    assert!(new);
    assert_eq!(
        rows(
            &con,
            &format!("SELECT parent_file_id, mtime FROM origins WHERE file_id='{fid}'")
        ),
        vec![vec![parent, "NULL".to_string()]]
    );
    assert_eq!(
        one(&con, &format!("SELECT sniffed FROM files WHERE id='{fid}'")),
        "pdf"
    );
}

#[test]
fn check_finds_missing_changed_and_unknown_files() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    write(&src.join("a.txt"), b"aaa");
    write(&src.join("b.txt"), b"bbb");
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    let con = reader(&dir);
    let clean = check(&con, true, |_| {}).unwrap();
    assert_eq!(
        (
            clean.in_db,
            clean.missing.len(),
            clean.bad.len(),
            clean.orphans.len()
        ),
        (2, 0, 0, 0)
    );
    let paths: Vec<String> = rows(&con, "SELECT rel_path FROM locations ORDER BY rel_path")
        .into_iter()
        .map(|r| r[0].clone())
        .collect();
    let a = volume(&dir).join(&paths[0]);
    let mut perm = fs::metadata(&a).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    fs::set_permissions(&a, perm).unwrap();
    fs::remove_file(&a).unwrap();
    write(&volume(&dir).join("stray.txt"), b"?");
    let report = check(&con, false, |_| {}).unwrap();
    assert_eq!(report.missing, vec![a.to_string_lossy().into_owned()]);
    assert_eq!(report.orphans.len(), 1);
    assert!(report.orphans[0].ends_with("stray.txt"));
}

#[test]
fn the_users_write_is_not_held_up_by_an_import() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    for i in 0..400 {
        write(
            &src.join(format!("f{i:03}.txt")),
            format!("file number {i}").repeat(2000).as_bytes(),
        );
    }
    let writer = std::sync::Arc::new(writer);
    let (started, wait_started) = mpsc::channel();
    let w = writer.clone();
    let data = dir.path().join("дані");
    let importing = std::thread::spawn(move || {
        import_folder(&w, &data, &src, |p| {
            if matches!(p, skrynia_import::Progress::Files { done: 50, .. }) {
                let _ = started.send(());
            }
        })
        .unwrap()
    });
    wait_started.recv().unwrap();
    let t = Instant::now();
    writer
        .submit(Priority::User, |con| {
            con.execute("INSERT INTO meta(key, value) VALUES('user-click', '1')", [])?;
            Ok(())
        })
        .wait()
        .unwrap();
    let took = t.elapsed();
    let stats = importing.join().unwrap();
    assert!(
        took < Duration::from_millis(500),
        "the user's write took {took:?}"
    );
    assert_eq!(stats.new, 400);
}

/// Adding a folder in which some files are the same bytes loses nothing: every source file stays as it
/// was, every one is recorded with where it came from, every stored file is on disk, and each copy's own
/// place is known, so the folder it was put in can still show it.
#[test]
fn adding_copies_loses_no_file() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("Тест");
    let mut originals = Vec::new();
    for i in 0..10 {
        let p = src.join(format!("Шрайк/shrike_{i}.jpg"));
        write(&p, &jpeg_with_exif(&format!("2025:03:0{} 10:00:00", i % 9 + 1), i as u8 + 1));
        originals.push(p);
    }
    for i in 0..26 {
        let p = src.join(format!("Говерла/IMG_{i}.txt"));
        write(&p, format!("нотатка {i}").as_bytes());
        originals.push(p);
    }
    // two copies: one of a photo into «Документи», one inside the same folder under another name
    let copy = src.join("Документи/shrike_0.jpg");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    fs::copy(&originals[0], &copy).unwrap();
    originals.push(copy);
    let copy2 = src.join("Говерла/IMG_0 (копія).txt");
    fs::copy(&originals[10], &copy2).unwrap();
    originals.push(copy2);
    let before: Vec<Vec<u8>> = originals.iter().map(|p| fs::read(p).unwrap()).collect();
    assert_eq!(originals.len(), 38);

    let stats = import::import_folder_into(&writer, &dir.path().join("дані"), &src, Some(""), |_| {}).unwrap();
    assert_eq!((stats.files, stats.errors), (38, 0));
    assert_eq!(stats.new + stats.copies, 38, "every file is either stored or recorded as a copy");
    assert_eq!((stats.new, stats.copies), (36, 2));

    // the folder that was added is untouched
    for (p, bytes) in originals.iter().zip(&before) {
        assert_eq!(&fs::read(p).unwrap(), bytes, "{} changed", p.display());
    }
    let con = reader(&dir);
    assert_eq!(one(&con, "SELECT COUNT(*) FROM origins"), "38");
    // every stored file is on disk with its bytes
    let (vid, root) = import::volume_path(&con, None).unwrap();
    for r in rows(&con, "SELECT l.rel_path, f.size FROM locations l JOIN files f ON f.id=l.file_id") {
        let on_disk = fs::metadata(root.join(&r[0])).unwrap().len();
        assert_eq!(on_disk.to_string(), r[1], "{}", r[0]);
    }
    // the places of the two copies are known, each pointing at the one stored file
    let places = import::copy_places(&con, vid).unwrap();
    let mut got: Vec<(String, String)> = places.iter().map(|c| (c.place.clone(), c.kept.clone())).collect();
    got.sort();
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.contains(&("Тест/Говерла/IMG_0 (копія).txt".into(), "Тест/Говерла/IMG_0.txt".into()))
        || got.contains(&("Тест/Говерла/IMG_0.txt".into(), "Тест/Говерла/IMG_0 (копія).txt".into())), "{got:?}");
    assert!(got.iter().any(|(p, k)| (p == "Тест/Шрайк/shrike_0.jpg" && k == "Тест/Документи/shrike_0.jpg")
        || (p == "Тест/Документи/shrike_0.jpg" && k == "Тест/Шрайк/shrike_0.jpg")), "{got:?}");
}

/// A folder whose every file is already in the archive (added on its own) still shows where it was put.
#[test]
fn a_folder_of_only_copies_keeps_its_place() {
    let (dir, writer) = new_writer();
    let data = dir.path().join("дані");
    let a = dir.path().join("Шрайк/shrike_0.jpg");
    write(&a, &jpeg_with_exif("2025:03:01 10:00:00", 7));
    let b = dir.path().join("Документи/shrike_0.jpg");
    fs::create_dir_all(b.parent().unwrap()).unwrap();
    fs::copy(&a, &b).unwrap();
    import::import_folder_into(&writer, &data, a.parent().unwrap(), Some("Фото"), |_| {}).unwrap();
    let s = import::import_folder_into(&writer, &data, b.parent().unwrap(), Some("Фото"), |_| {}).unwrap();
    assert_eq!((s.new, s.copies), (0, 1));
    let con = reader(&dir);
    let (vid, _) = import::volume_path(&con, None).unwrap();
    let got: Vec<(String, String)> =
        import::copy_places(&con, vid).unwrap().into_iter().map(|c| (c.place, c.kept)).collect();
    assert_eq!(got, vec![("Фото/Документи/shrike_0.jpg".to_string(), "Фото/Шрайк/shrike_0.jpg".to_string())]);
}
