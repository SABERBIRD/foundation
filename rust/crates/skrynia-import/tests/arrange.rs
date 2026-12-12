//! Moving the old year/month layout into the archive's top: the preview, name clashes, nothing written
//! over, and everything put back when a step fails.

mod common;

use std::fs;

use common::*;
use rusqlite::Connection;
use skrynia_import::arrange::{apply, plan_to_root, Move};
use skrynia_import::import::{check, import_folder};
use skrynia_store::Archive;

fn reader(dir: &tempfile::TempDir) -> Connection {
    Archive::reader(dir.path().join("skrynia.sqlite")).unwrap()
}

fn paths(con: &Connection) -> Vec<String> {
    let mut st = con
        .prepare("SELECT rel_path FROM locations ORDER BY rel_path")
        .unwrap();
    st.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn archive_with_old_layout() -> (tempfile::TempDir, skrynia_store::Writer) {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    write(&src.join("Camera/IMG_1.jpg"), &jpeg_with_exif("2019:08:10 14:00:00", 1));
    write(&src.join("Інше/IMG_1.jpg"), &jpeg_with_exif("2020:01:02 10:00:00", 2));
    write(&src.join("нотатка.txt"), "Привіт".as_bytes());
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    (dir, writer)
}

#[test]
fn old_folders_move_to_the_top_by_own_names() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(&dir);
    let before = paths(&con);
    assert!(before.iter().all(|p| p.matches('/').count() == 2), "{before:?}");
    let (_, root) = skrynia_import::import::volume_path(&con, None).unwrap();
    // a name already at the top, which is never written over
    fs::write(root.join("нотатка.txt"), "моє").unwrap();

    let plan = plan_to_root(&con).unwrap();
    assert_eq!(plan.moves.len(), 3);
    let preview = plan.to_json();
    assert_eq!(preview["files"], 3);
    let mut to: Vec<&str> = plan.moves.iter().map(|m| m.to.as_str()).collect();
    to.sort();
    assert_eq!(to, vec!["IMG_1 (2).jpg", "IMG_1.jpg", "нотатка (2).txt"]);
    assert_eq!(preview["renamed"].as_array().unwrap().len(), 2);
    // the preview changed nothing
    assert_eq!(paths(&con), before);

    let done = apply(&writer, &plan).unwrap();
    assert_eq!(done.moved, 3);
    let after = paths(&con);
    assert!(after.iter().all(|p| !p.contains('/')), "{after:?}");
    for p in &after {
        assert!(root.join(p).is_file(), "{p}");
    }
    assert_eq!(fs::read_to_string(root.join("нотатка.txt")).unwrap(), "моє");
    // the emptied year/month folders are gone; the database and the disk agree
    assert!(done.folders_removed >= 2);
    assert!(!root.join("2019").exists());
    let report = check(&con, true, |_| {}).unwrap();
    assert!(report.missing.is_empty() && report.bad.is_empty(), "{report:?}");
    // the journal says where each file went
    let moved: i64 = con
        .query_row("SELECT COUNT(*) FROM journal WHERE action='move'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(moved, 3);
    // run again: nothing left to move
    assert!(plan_to_root(&con).unwrap().moves.is_empty());
}

#[test]
fn a_folder_with_something_else_left_in_it_stays() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(&dir);
    let (_, root) = skrynia_import::import::volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    let month = plan.moves[0].from.rsplit_once('/').unwrap().0.to_string();
    fs::write(root.join(&month).join("чуже.txt"), "не з архіву").unwrap();
    apply(&writer, &plan).unwrap();
    assert!(root.join(&month).join("чуже.txt").is_file());
}

#[test]
fn a_name_that_turned_up_after_the_preview_puts_everything_back() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(&dir);
    let before = paths(&con);
    let (_, root) = skrynia_import::import::volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    fs::write(root.join(&plan.moves[2].to), "з'явився після перегляду").unwrap();
    let e = apply(&writer, &plan).unwrap_err().to_string();
    assert!(e.contains("уже є"), "{e}");
    assert_eq!(paths(&con), before);
    for p in &before {
        assert!(root.join(p).is_file(), "{p}");
    }
    assert!(!root.join(&plan.moves[0].to).exists());
}

#[test]
fn a_database_that_does_not_match_puts_the_files_back() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(&dir);
    let before = paths(&con);
    let (_, root) = skrynia_import::import::volume_path(&con, None).unwrap();
    let mut plan = plan_to_root(&con).unwrap();
    // a file on disk in a dated folder that the database does not record there
    fs::create_dir_all(root.join("2021/05")).unwrap();
    fs::write(root.join("2021/05/зайвий.txt"), "x").unwrap();
    plan.moves.push(Move {
        file_id: "немає".into(),
        from: "2021/05/зайвий.txt".into(),
        to: "зайвий.txt".into(),
        renamed: false,
    });
    assert!(apply(&writer, &plan).is_err());
    assert_eq!(paths(&con), before);
    for p in &before {
        assert!(root.join(p).is_file(), "{p}");
    }
    assert!(root.join("2021/05/зайвий.txt").is_file());
    assert!(!root.join("зайвий.txt").exists());
    let moved: i64 = con
        .query_row("SELECT COUNT(*) FROM journal WHERE action='move'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(moved, 0);
}
