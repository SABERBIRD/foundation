//! A space moving to the device, copied, moved, restored; the models becoming one set for every space.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use skrynia_home::{fresh, locate, read_id, rest, saved, settle, Home, Layout, Why, DB};
use skrynia_store::{labels, Archive};

struct Disk {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn disk() -> Disk {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    Disk { _dir: dir, root }
}

fn fid(n: usize) -> String {
    format!("{n:064x}")
}

/// A space of the older layout: its database inside, `n` files, a label the user put on the first.
fn old_space(space: &Path, n: usize) {
    let originals = space.join("Оригінали");
    fs::create_dir_all(&originals).unwrap();
    let mut a = Archive::create(space.join(DB)).unwrap();
    a.ensure_defaults(&originals).unwrap();
    for i in 0..n {
        fs::write(originals.join(format!("{i}.txt")), format!("файл {i}")).unwrap();
    }
    a.write(|con| {
        for i in 0..n {
            let size = format!("файл {i}").len() as i64;
            con.execute("INSERT INTO files(id,size,added_at) VALUES(?,?,'2026-01-01')", rusqlite::params![fid(i), size])?;
            con.execute("INSERT INTO locations(file_id,volume_id,rel_path) VALUES(?,1,?)", rusqlite::params![fid(i), format!("{i}.txt")])?;
            con.execute("INSERT INTO results(file_id,step,model,created_at) VALUES(?,'text','x','2026-01-01')", [fid(i)])?;
        }
        Ok(())
    })
    .unwrap();
    mark(&mut a, "Море", 0);
}

/// The user's own label on file `n`.
fn mark(a: &mut Archive, name: &str, n: usize) {
    a.write(|con| {
        let id = labels::label_id(con, "tag", name, None, None, Some(1), labels::Scope::Own)?;
        con.execute(
            "INSERT INTO user_labels(file_id,label_id,yes,at) VALUES(?,?,1,?)",
            rusqlite::params![fid(n), id, skrynia_store::now()],
        )?;
        Ok(())
    })
    .unwrap();
}

/// (file, label) as the user put them.
fn his(db: &Path) -> Vec<(String, String)> {
    let con = Archive::reader(db).unwrap();
    let mut st = con
        .prepare(
            "SELECT u.file_id, l.name FROM user_labels u JOIN labels l ON l.id=u.label_id
             JOIN file_labels f ON f.file_id=u.file_id AND f.label_id=u.label_id AND f.attribution='user' ORDER BY 1,2",
        )
        .unwrap();
    let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    v
}

fn go(space: &Path, home: &Home) -> Layout {
    settle(space, home, &mut |_, _| {}).unwrap().expect("an archive")
}

fn sea(n: usize) -> (String, String) {
    (fid(n), "Море".to_string())
}

fn volume(db: &Path) -> String {
    Connection::open(db).unwrap().query_row("SELECT path FROM volumes", [], |r| r.get(0)).unwrap()
}

#[test]
fn an_old_space_moves_and_keeps_everything() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 3);
    assert_eq!(locate(&space, &home).unwrap().db(), space.join(DB));
    let l = go(&space, &home);
    assert!(l.fresh && l.stayed.is_none());
    assert_eq!(l.store, home.store(&read_id(&space).unwrap()));
    assert!(!space.join(DB).exists());
    assert_eq!(his(&l.db()), [sea(0)]);
    // the old one waits in the service folder until the new one opened at a later start
    assert!(space.join(".skrynia/moved.sqlite").is_file());
    let again = go(&space, &home);
    assert!(!again.fresh);
    assert_eq!(again.db(), l.db());
    skrynia_home::dbmove::forget_old(&space, &again.store);
    assert!(!space.join(".skrynia/moved.sqlite").exists());
    assert_eq!(locate(&space, &home).unwrap().db(), l.db());
}

/// Cut off at every point between the steps, the next start ends with one whole database.
#[test]
fn a_move_cut_off_anywhere_finishes_at_the_next_start() {
    // the state left on disk: which of old / aside / part / new there are, and whether the part is whole
    for cut in ["half a copy", "whole copy, old one in place", "set aside, copy whole", "set aside, copy broken", "set aside, no note"] {
        let d = disk();
        let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
        old_space(&space, 2);
        // a real move, taken back to the state of the cut
        let l = go(&space, &home);
        let (old, aside, new) = (space.join(DB), space.join(".skrynia/moved.sqlite"), l.db());
        let part = new.with_file_name("skrynia.sqlite.part");
        let note = l.store.join("move.json");
        let sha = |p: &Path| {
            let h = <sha2::Sha256 as sha2::Digest>::digest(fs::read(p).unwrap());
            h.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        fs::rename(&new, &part).unwrap();
        fs::write(&note, format!("{{\"sha256\":\"{}\"}}", sha(&part))).unwrap();
        match cut {
            "half a copy" => {
                fs::rename(&aside, &old).unwrap();
                fs::write(&part, b"SQLite").unwrap();
                fs::remove_file(&note).unwrap();
            }
            "whole copy, old one in place" => fs::rename(&aside, &old).unwrap(),
            "set aside, copy whole" => {}
            "set aside, copy broken" => fs::write(&part, b"SQLite").unwrap(),
            _ => fs::remove_file(&note).unwrap(),
        }
        let l = go(&space, &home);
        assert!(l.stayed.is_none(), "{cut}");
        assert_eq!(his(&l.db()), [sea(0)], "{cut}");
        assert!(!old.exists() && !part.exists() && !note.exists(), "{cut}");
    }
}

#[test]
fn with_no_room_the_database_stays_and_works() {
    let d = disk();
    let space = d.root.join("Архів");
    let home = Home::at(d.root.join("home")).with_free(1 << 20);
    old_space(&space, 1);
    let l = go(&space, &home);
    assert!(matches!(l.stayed, Some(Why::NoRoom(n)) if n > 0));
    assert_eq!(l.db(), space.join(DB));
    assert_eq!(his(&l.db()), [sea(0)]);
    // room again: it moves at the next start
    let l = go(&space, &Home::at(home.dir()));
    assert!(l.fresh);
    assert_eq!(his(&l.db()), [sea(0)]);
}

#[test]
fn a_database_another_window_holds_is_left_alone() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 1);
    let other = Archive::open(space.join(DB)).unwrap();
    let l = go(&space, &home);
    assert_eq!(l.stayed, Some(Why::Busy));
    assert_eq!(l.db(), space.join(DB));
    drop(other);
    assert!(go(&space, &home).fresh);
}

/// What was written last and still lies in the `-wal` file comes along.
#[test]
fn unwritten_changes_come_along() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 2);
    let kept = d.root.join("kept");
    fs::create_dir_all(&kept).unwrap();
    {
        let mut a = Archive::open(space.join(DB)).unwrap();
        mark(&mut a, "Гори", 1);
        // the files as a power cut would leave them: the change only in -wal
        for x in ["", "-wal"] {
            fs::copy(space.join(format!("{DB}{x}")), kept.join(format!("{DB}{x}"))).unwrap();
        }
    }
    for x in ["", "-wal"] {
        fs::copy(kept.join(format!("{DB}{x}")), space.join(format!("{DB}{x}"))).unwrap();
    }
    assert!(fs::metadata(space.join(format!("{DB}-wal"))).unwrap().len() > 0);
    let l = go(&space, &home);
    assert_eq!(his(&l.db()), [sea(0), (fid(1), "Гори".into())]);
}

#[test]
fn a_moved_or_renamed_folder_keeps_its_database() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 2);
    let l = go(&space, &home);
    let there = d.root.join("Інший диск").join("Фото");
    fs::create_dir_all(there.parent().unwrap()).unwrap();
    fs::rename(&space, &there).unwrap();
    assert_eq!(locate(&there, &home).unwrap().db(), l.db());
    let m = go(&there, &home);
    assert_eq!(m.db(), l.db());
    assert_eq!(m.moved_from.as_deref(), Some(space.as_path()));
    assert_eq!(volume(&m.db()), there.join("Оригінали").to_string_lossy());
    assert_eq!(go(&there, &home).moved_from, None);
}

/// The database can name the folder in another way than the window does (letters of another case).
#[test]
fn a_moved_folder_written_another_way_keeps_its_files() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 1);
    let l = go(&space, &home);
    let con = Connection::open(l.db()).unwrap();
    let old = d.root.join("АРХІВ").join("Оригінали");
    con.execute("UPDATE volumes SET path=?", [old.to_string_lossy()]).unwrap();
    con.execute("INSERT INTO volumes(node_id, name, path, kind) VALUES(1, 'x', '/other/Оригінали', 'hdd')", []).unwrap();
    drop(con);
    let to = d.root.join("Нова назва");
    fs::rename(&space, &to).unwrap();
    let l = go(&to, &home);
    let all: Vec<String> = Connection::open(l.db()).unwrap()
        .prepare("SELECT path FROM volumes ORDER BY id").unwrap()
        .query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    // a folder on another disk that is not there now is not mistaken for it
    assert_eq!(all, [to.join("Оригінали").to_string_lossy().into_owned(), "/other/Оригінали".into()]);
}

fn copy_dir(a: &Path, b: &Path) {
    fs::create_dir_all(b).unwrap();
    for e in fs::read_dir(a).unwrap().flatten() {
        if e.path().is_dir() {
            copy_dir(&e.path(), &b.join(e.file_name()));
        } else {
            fs::copy(e.path(), b.join(e.file_name())).unwrap();
        }
    }
}

#[test]
fn a_copy_of_the_folder_gets_its_own_database_with_his_labels() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 2);
    let l = go(&space, &home);
    saved::write(&l, &home).unwrap();
    let copy = d.root.join("Архів — копія");
    copy_dir(&space, &copy);
    assert!(locate(&copy, &home).is_none());
    let c = go(&copy, &home);
    assert!(c.restored);
    assert_ne!(c.id, l.id);
    assert_eq!(his(&c.db()), [sea(0)]);
    // each has its own files and its own labels from now on
    assert_eq!(volume(&c.db()), copy.join("Оригінали").to_string_lossy());
    mark(&mut Archive::open(c.db()).unwrap(), "Гори", 1);
    assert_eq!(his(&go(&space, &home).db()), [sea(0)]);
    assert_eq!(go(&space, &home).id, l.id);
    assert_eq!(his(&go(&copy, &home).db()).len(), 2);
}

/// A link to the folder is not a copy of it.
#[cfg(unix)]
#[test]
fn another_name_of_the_same_folder_is_the_same_space() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 1);
    let l = go(&space, &home);
    let link = d.root.join("посилання");
    std::os::unix::fs::symlink(&space, &link).unwrap();
    let m = go(&link, &home);
    assert_eq!((m.id, m.moved_from), (l.id, None));
}

#[test]
fn on_another_computer_his_labels_are_there_and_files_are_read_again() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 3);
    let l = go(&space, &home);
    saved::write(&l, &home).unwrap();
    assert!(!saved::behind(&l, &home).unwrap());
    mark(&mut Archive::open(l.db()).unwrap(), "Гори", 2);
    assert!(saved::behind(&l, &home).unwrap());
    saved::write(&l, &home).unwrap();
    assert!(!saved::behind(&l, &home).unwrap());

    let elsewhere = d.root.join("other").join("Архів");
    copy_dir(&space, &elsewhere);
    let other = Home::at(d.root.join("other home"));
    let o = go(&elsewhere, &other);
    assert!(o.restored);
    assert_eq!(his(&o.db()), [sea(0), (fid(2), "Гори".into())]);
    let mut a = Archive::open(o.db()).unwrap();
    let n = |sql: &str| a.connection().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(n("SELECT count(*) FROM tasks WHERE kind='parse' AND state='queued'"), 3);
    assert_eq!(n("SELECT count(*) FROM results"), 0);
    // the name indexes and the guards of his labels work as in any database
    assert_eq!(n("SELECT count(*) FROM labels l JOIN label_names n ON n.rowid=l.rowid AND n.name_key=l.name_key"), n("SELECT count(*) FROM labels"));
    assert!(a.write(|c| Ok(c.execute("UPDATE file_labels SET value=-0.9 WHERE attribution='user'", [])?)).is_err());
    mark(&mut a, "Ліс", 1);
    // it has the same schema objects as a new archive
    let list = |c: &Connection| -> Vec<(String, String)> {
        c.prepare("SELECT type,name FROM sqlite_master ORDER BY 1,2").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    let clean = Archive::create(d.root.join("clean.sqlite")).unwrap();
    assert_eq!(list(a.connection()), list(clean.connection()));
}

#[test]
fn a_folder_that_lost_its_service_folder_is_known_by_its_files() {
    let d = disk();
    let (space, home) = (d.root.join("Архів"), Home::at(d.root.join("home")));
    old_space(&space, 2);
    let l = go(&space, &home);
    fs::remove_dir_all(space.join(".skrynia")).unwrap();
    assert_eq!(go(&space, &home).id, l.id);
    // the same path with other files is not that space
    fs::remove_dir_all(&space).unwrap();
    fs::create_dir_all(&space).unwrap();
    assert!(settle(&space, &home, &mut |_, _| {}).unwrap().is_none());
    let new = fresh(&space, &home).unwrap();
    assert_ne!(new.id, l.id);
    assert!(l.db().is_file());
}

// ---------------------------------------------------------------- models, previews

fn put(p: PathBuf, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn no() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn models_become_one_set_for_every_space() {
    let d = disk();
    let (a, b, home) = (d.root.join("А"), d.root.join("Б"), Home::at(d.root.join("home")));
    old_space(&a, 1);
    old_space(&b, 1);
    for s in [&a, &b] {
        put(s.join("моделі/ocr/det.onnx"), "det");
        put(s.join("моделі/ocr/model.json"), "{}");
        put(s.join("інструменти/ffmpeg"), "ffmpeg");
        put(s.join("інструменти/avcodec.dll"), "av");
    }
    put(b.join("моделі/speech/encoder.onnx"), "enc");
    put(a.join("моделі/faces/rec.onnx"), "one");
    put(b.join("моделі/faces/rec.onnx"), "another");
    put(a.join("моделі/describe/own.json"), r#"{"models":[{"id":"m1"}]}"#);
    put(b.join("моделі/describe/own.json"), r#"{"models":[{"id":"m1"},{"id":"m2"}]}"#);
    put(a.join("моделі/describe/choice.json"), r#"{"id":"m1"}"#);

    let la = go(&a, &home);
    assert_eq!(la.tools, a, "not moved yet: read from the space");
    rest::take_tools(&a, &home, &no(), &mut |_, _| {}).unwrap();
    rest::tidy_tools(&a, &home);
    assert!(!a.join("моделі").exists() && !a.join("інструменти").exists());
    assert_eq!(go(&a, &home).tools, home.dir());

    rest::take_tools(&b, &home, &no(), &mut |_, _| {}).unwrap();
    rest::tidy_tools(&b, &home);
    let read = |p: &str| fs::read_to_string(home.dir().join(p)).unwrap();
    assert_eq!(read("моделі/speech/encoder.onnx"), "enc");
    assert_eq!(read("моделі/faces/rec.onnx"), "one");
    assert_eq!(read("моделі/describe/own.json").matches("\"id\"").count(), 2);
    // the different faces model stays where it was; the rest is gone from the space
    assert_eq!(fs::read_to_string(b.join("моделі/faces/rec.onnx")).unwrap(), "another");
    assert!(!b.join("моделі/ocr").exists() && !b.join("інструменти").exists());
    assert_eq!(go(&b, &home).tools, home.dir());
}

#[test]
fn previews_move_and_nothing_moves_without_room() {
    let d = disk();
    let (space, home) = (d.root.join("А"), Home::at(d.root.join("home")));
    old_space(&space, 1);
    put(space.join("кеш/прев'ю/ab/abc.jpg"), "jpg");
    put(space.join("skrynia-before-schema-10-20261214-101010.sqlite"), "db");
    let l = go(&space, &home);
    // the device has a folder of previews of its own already, one of them
    put(l.store.join("кеш/прев'ю/cd/cde.jpg"), "new");
    rest::take_cache(&space, &l.store, &home, &no(), &mut |_, _| {}).unwrap();
    assert_eq!(fs::read_to_string(l.store.join("кеш/прев'ю/ab/abc.jpg")).unwrap(), "jpg");
    assert!(l.store.join("skrynia-before-schema-10-20261214-101010.sqlite").is_file());
    let mut left: Vec<String> = fs::read_dir(&space).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, [".skrynia", "Оригінали"]);
}

/// Two disks (the archive on one, the device's folder on another): copied, checked, then deleted.
#[cfg(target_os = "linux")]
#[test]
fn between_two_disks_files_are_copied() {
    let Ok(far) = tempfile::tempdir_in("/dev/shm") else { return };
    let d = disk();
    let (space, dir) = (d.root.join("А"), far.path().join("home"));
    let home = Home::at(&dir);
    old_space(&space, 2);
    put(space.join("кеш/прев'ю/ab/abc.jpg"), "jpg");
    put(space.join("моделі/ocr/det.onnx"), "det");
    put(space.join("інструменти/libonnxruntime.so.1"), "lib");
    std::os::unix::fs::symlink("libonnxruntime.so.1", space.join("інструменти/libonnxruntime.so")).unwrap();
    let l = go(&space, &home);
    assert!(l.fresh);
    assert_eq!(his(&l.db()), [sea(0)]);

    // no room: both stay, whole, and are read from the space
    let full = Home::at(&dir).with_free(1 << 20);
    assert!(matches!(rest::take_tools(&space, &full, &no(), &mut |_, _| {}), Err(Why::NoRoom(_))));
    assert!(matches!(rest::take_cache(&space, &l.store, &full, &no(), &mut |_, _| {}), Err(Why::NoRoom(_))));
    assert_eq!(go(&space, &full).tools, space);
    assert!(space.join("кеш/прев'ю/ab/abc.jpg").is_file());

    // stopped in the middle, then finished
    let stop = AtomicBool::new(true);
    assert!(matches!(rest::take_tools(&space, &home, &stop, &mut |_, _| {}), Err(Why::Stopped)));
    assert_eq!(go(&space, &home).tools, space);
    let mut last = (0, 0);
    rest::take_tools(&space, &home, &no(), &mut |a, b| last = (a, b)).unwrap();
    assert!(last.0 == last.1 && last.1 > 0);
    assert!(space.join("моделі/ocr/det.onnx").is_file(), "still there for a program that uses it");
    rest::tidy_tools(&space, &home);
    assert!(!space.join("моделі").exists() && !space.join("інструменти").exists());
    assert_eq!(fs::read_to_string(dir.join("інструменти/libonnxruntime.so")).unwrap(), "lib");
    rest::take_cache(&space, &l.store, &home, &no(), &mut |_, _| {}).unwrap();
    assert!(!space.join("кеш").exists());
    assert_eq!(fs::read_to_string(l.store.join("кеш/прев'ю/ab/abc.jpg")).unwrap(), "jpg");
}
