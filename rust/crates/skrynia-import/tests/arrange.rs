//! Moving the old year/month layout into the archive's top with one press: own names first, nothing
//! written over, a run cut off anywhere finished by the next, a held file left for later while the rest
//! move, the system's small files never keeping a folder, and an archive moved to another folder.

mod common;

use std::fs;
use std::path::Path;

use common::*;
use rusqlite::Connection;
use serde_json::json;
use skrynia_import::arrange::{fix_moved_originals, plan_to_root, run, state};
use skrynia_import::import::{check, import_folder, volume_path};
use skrynia_store::{Archive, Priority, Writer};

fn reader(dir: &Path) -> Connection {
    Archive::reader(dir.join("skrynia.sqlite")).unwrap()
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

fn moved_in_journal(con: &Connection) -> i64 {
    con.query_row("SELECT COUNT(*) FROM journal WHERE action='move'", [], |r| r.get(0))
        .unwrap()
}

/// The database and the disk agree, and nothing is left in year/month folders.
fn all_at_top(con: &Connection) {
    let (_, root) = volume_path(con, None).unwrap();
    for p in paths(con) {
        assert!(!p.contains('/') && !p.contains('\\'), "{p}");
        assert!(root.join(&p).is_file(), "{p}");
    }
    let report = check(con, true, |_| {}).unwrap();
    assert!(report.missing.is_empty() && report.bad.is_empty(), "{report:?}");
}

/// An archive of the old layout: two photos called the same, a note, and a name with spaces.
fn archive_with_old_layout() -> (tempfile::TempDir, Writer) {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка з пробілами");
    write(&src.join("Camera/IMG_1.jpg"), &jpeg_with_exif("2019:08:10 14:00:00", 1));
    write(&src.join("Інше/IMG_1.jpg"), &jpeg_with_exif("2020:01:02 10:00:00", 2));
    write(&src.join("Літо 2019/моє фото.jpg"), &jpeg_with_exif("2019:07:01 09:00:00", 3));
    write(&src.join("нотатка.txt"), "Привіт".as_bytes());
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    (dir, writer)
}

#[test]
fn old_folders_move_to_the_top_by_own_names() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    let before = paths(&con);
    assert!(before.iter().all(|p| p.matches('/').count() == 2), "{before:?}");
    let (_, root) = volume_path(&con, None).unwrap();
    // a name already at the top, which is never written over
    fs::write(root.join("нотатка.txt"), "моє").unwrap();
    assert_eq!(state(&con).unwrap().files, 4);

    let mut seen = Vec::new();
    let done = run(&writer, |d, n| seen.push((d, n))).unwrap();
    assert_eq!(done.moved, 4);
    assert_eq!(done.left, 0);
    assert_eq!(seen.last(), Some(&(4, 4)));
    let mut after = paths(&con);
    after.sort();
    assert_eq!(
        after,
        vec!["IMG_1 (2).jpg", "IMG_1.jpg", "моє фото.jpg", "нотатка (2).txt"]
    );
    all_at_top(&con);
    assert_eq!(fs::read_to_string(root.join("нотатка.txt")).unwrap(), "моє");
    // the emptied year/month folders are gone
    assert!(done.folders_removed >= 2);
    assert!(done.folders_kept.is_empty());
    assert!(!root.join("2019").exists() && !root.join("2020").exists());
    assert_eq!(moved_in_journal(&con), 4);
    // nothing is left to do, and a second press changes nothing
    let s = state(&con).unwrap();
    assert_eq!((s.files, s.unfinished, s.wanted), (0, false, false));
    let again = run(&writer, |_, _| {}).unwrap();
    assert_eq!(again.moved, 0);
    assert_eq!(moved_in_journal(&con), 4);
}

#[test]
fn own_names_come_first_and_numbers_are_nobodys_own() {
    let (dir, writer) = new_writer();
    let src = dir.path().join("звалка");
    write(&src.join("a/photo.jpg"), &jpeg_with_exif("2019:08:10 14:00:00", 1));
    write(&src.join("b/photo.jpg"), &jpeg_with_exif("2019:08:11 14:00:00", 2));
    write(&src.join("c/photo (2).jpg"), &jpeg_with_exif("2019:08:12 14:00:00", 3));
    import_folder(&writer, &dir.path().join("дані"), &src, |_| {}).unwrap();
    let con = reader(dir.path());
    let plan = plan_to_root(&con).unwrap();
    let mut to: Vec<&str> = plan.moves.iter().map(|m| m.to.as_str()).collect();
    to.sort();
    // the file called «photo (2).jpg» keeps its name; the second «photo.jpg» gets (3), not (2) (2)
    assert_eq!(to, vec!["photo (2).jpg", "photo (3).jpg", "photo.jpg"]);
    run(&writer, |_, _| {}).unwrap();
    all_at_top(&con);
}

#[test]
fn a_run_cut_off_by_the_earlier_version_is_finished() {
    // the earlier version moved every file first and was cut off before the database followed: the
    // files are at the top, the database still keeps them in year/month folders
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    let (_, root) = volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    for m in &plan.moves[..2] {
        fs::rename(root.join(&m.from), root.join(&m.to)).unwrap();
    }
    let done = run(&writer, |_, _| {}).unwrap();
    assert_eq!(done.moved, 4);
    assert_eq!(done.missing, 0);
    all_at_top(&con);
    // the files that had moved are taken where they lie, under the names they have
    let after = paths(&con);
    for m in &plan.moves[..2] {
        assert!(after.contains(&m.to), "{after:?}");
    }
}

#[test]
fn a_run_cut_off_midway_goes_on_with_its_own_names() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    let (vid, root) = volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    // the plan was written, two files moved, then the power went before the database followed
    let saved = json!({
        "volume_id": vid,
        "moves": plan.moves.iter().map(|m| json!([m.file_id, m.from, m.to, m.renamed])).collect::<Vec<_>>(),
    })
    .to_string();
    writer
        .submit(Priority::User, move |con| {
            con.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES('to_root_plan', ?)",
                [saved],
            )?;
            con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('to_root_at', '0')", [])?;
            Ok(())
        })
        .wait()
        .unwrap();
    for m in &plan.moves[..2] {
        fs::rename(root.join(&m.from), root.join(&m.to)).unwrap();
    }
    // a new name at the top since then does not change the names of the plan
    fs::write(root.join("новий.txt"), "x").unwrap();
    let s = state(&con).unwrap();
    assert!(s.unfinished && s.resume(), "{s:?}");
    let done = run(&writer, |_, _| {}).unwrap();
    assert_eq!(done.moved, 4);
    all_at_top(&con);
    let mut after = paths(&con);
    after.sort();
    let mut planned: Vec<String> = plan.moves.iter().map(|m| m.to.clone()).collect();
    planned.sort();
    assert_eq!(after, planned);
    assert!(!state(&con).unwrap().unfinished);
}

#[cfg(unix)]
#[test]
fn a_held_file_is_left_for_next_time_and_the_rest_move() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    let (_, root) = volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    // a month folder nothing can be taken out of, as when another program holds its file
    let held = plan
        .moves
        .iter()
        .find(|m| m.from.starts_with("2020/"))
        .unwrap()
        .clone();
    let month = root.join(held.from.rsplit_once('/').unwrap().0);
    // (as root a folder that is only readable still gives its files up; then it is made unchangeable)
    let chattr = |flag: &str| {
        let _ = std::process::Command::new("chattr")
            .arg(flag)
            .arg(&month)
            .stderr(std::process::Stdio::null())
            .status();
    };
    fs::set_permissions(&month, fs::Permissions::from_mode(0o555)).unwrap();
    chattr("+i");
    let done = run(&writer, |_, _| {}).unwrap();
    chattr("-i");
    let _ = fs::set_permissions(&month, fs::Permissions::from_mode(0o755));
    if done.left == 0 {
        // running as root: the folder could not be locked; nothing more to see here
        return;
    }
    assert_eq!(done.moved, 3);
    assert_eq!(done.left, 1);
    // its folder stays, and is not called «the user's files»
    assert!(month.is_dir());
    assert!(done.folders_kept.is_empty(), "{:?}", done.folders_kept);
    let s = state(&con).unwrap();
    assert!(s.wanted && s.resume() && s.files == 1, "{s:?}");
    // next opening: it goes too, without asking again
    let next = run(&writer, |_, _| {}).unwrap();
    assert_eq!((next.moved, next.left), (1, 0));
    all_at_top(&con);
    assert!(!state(&con).unwrap().resume());
}

#[test]
fn backslashes_in_the_database_are_no_trouble() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    writer
        .submit(Priority::User, |con| {
            con.execute(
                "UPDATE locations SET rel_path=replace(rel_path, '/', '\\') WHERE rowid IN
                 (SELECT rowid FROM locations ORDER BY rowid LIMIT 2)",
                [],
            )?;
            Ok(())
        })
        .wait()
        .unwrap();
    assert!(paths(&con).iter().any(|p| p.contains('\\')));
    let done = run(&writer, |_, _| {}).unwrap();
    assert_eq!(done.moved, 4);
    all_at_top(&con);
}

#[test]
fn the_systems_small_files_do_not_keep_a_folder_but_the_users_do() {
    let (dir, writer) = archive_with_old_layout();
    let con = reader(dir.path());
    let (_, root) = volume_path(&con, None).unwrap();
    let plan = plan_to_root(&con).unwrap();
    let months: Vec<String> = plan
        .moves
        .iter()
        .map(|m| m.from.rsplit_once('/').unwrap().0.to_string())
        .collect();
    let (first, other) = (&months[0], months.iter().find(|m| *m != &months[0]).unwrap());
    fs::write(root.join(first).join("Thumbs.db"), "x").unwrap();
    fs::write(root.join(first).join("desktop.ini"), "x").unwrap();
    fs::write(root.join(other).join("чуже.txt"), "не з архіву").unwrap();
    let done = run(&writer, |_, _| {}).unwrap();
    assert!(!root.join(first).exists());
    assert!(root.join(other).join("чуже.txt").is_file());
    assert_eq!(done.folders_kept, vec![other.replace('/', " › ")]);
}

#[test]
fn an_archive_moved_to_another_folder_finds_its_originals() {
    let (dir, writer) = archive_with_old_layout();
    drop(writer);
    // the whole archive goes to another folder (another disk, as far as the archive can tell)
    let moved = dir.path().parent().unwrap().join(format!(
        "{} Моя Скриня",
        dir.path().file_name().unwrap().to_string_lossy()
    ));
    fs::rename(dir.path(), &moved).unwrap();
    let archive = Archive::open(moved.join("skrynia.sqlite")).unwrap();
    let writer = Writer::start(archive);
    assert!(fix_moved_originals(&writer, &moved).unwrap());
    let con = reader(&moved);
    assert_eq!(volume_path(&con, None).unwrap().1, moved.join("Оригінали"));
    // once found, it is not looked at again
    assert!(!fix_moved_originals(&writer, &moved).unwrap());
    let done = run(&writer, |_, _| {}).unwrap();
    assert_eq!(done.moved, 4);
    all_at_top(&con);
    // Windows moves no folder while a file in it is open
    drop(con);
    drop(writer);
    fs::rename(&moved, dir.path()).unwrap();
}

#[test]
fn originals_that_are_still_where_recorded_are_left_alone() {
    // a copy of the database next to other files: the recorded originals exist, so nothing changes
    let (dir, writer) = archive_with_old_layout();
    let other = tempfile::tempdir().unwrap();
    fs::create_dir_all(other.path().join("Оригінали")).unwrap();
    assert!(!fix_moved_originals(&writer, other.path()).unwrap());
    let con = reader(dir.path());
    assert_eq!(volume_path(&con, None).unwrap().1, volume(&dir));
}
