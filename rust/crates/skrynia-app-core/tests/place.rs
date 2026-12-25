//! A space on this device as the window works with it: the older layout moves while it is open, pictures show
//! all the time, and the copy of what the user entered follows his changes.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use skrynia_app_core::place::{move_rest, Keeper};
use skrynia_app_core::{browse, install, pages, work, Core};
use skrynia_home::{saved, Home};

fn put(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// An archive of the older layout with one text file in it; the file's id.
fn old(space: &Path) -> String {
    let src = space.with_file_name("src");
    put(&src.join("лист.txt"), "Привіт");
    let core = Core::open_or_create(space).unwrap();
    core.import(&src, |_, _| {}).unwrap();
    let con = core.reader().unwrap();
    con.query_row("SELECT id FROM files", [], |r| r.get(0)).unwrap()
}

fn open(space: &Path, home: &Home) -> Arc<Core> {
    Arc::new(Core::open_at(space, home, &mut |_, _| {}).unwrap())
}

fn go(core: &Core, home: &Home) -> usize {
    let changed = AtomicUsize::new(0);
    move_rest(core, home, &AtomicBool::new(false), &|| {}, &|c| {
        changed.fetch_add(usize::from(c), Ordering::SeqCst);
    });
    changed.load(Ordering::SeqCst)
}

#[test]
fn an_old_archive_moves_while_it_is_open() {
    let d = tempfile::tempdir().unwrap();
    let (space, home) = (d.path().join("Архів"), Home::at(d.path().join("home")));
    let id = old(&space);
    let preview = format!("кеш/прев'ю/{}/{id}.jpg", &id[..2]);
    put(&space.join(&preview), "jpg");
    let tool = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    put(&space.join("інструменти").join(tool), "x");

    let core = open(&space, &home);
    assert_ne!(core.store, core.data);
    let con = core.reader().unwrap();
    // before anything moved: the preview and the tool are found where they are
    // (the way to it may go through a link, as to the folder for temporary files on a Mac: compared as real paths)
    let shown = |con: &_| fs::canonicalize(browse::thumb(con, &id).unwrap()).unwrap();
    assert_eq!(shown(&con), space.join(&preview).canonicalize().unwrap());
    assert_eq!(core.tools(), space);
    assert!(install::ready(&core.tools(), "video"));

    assert_eq!(go(&core, &home), 1);
    assert_eq!(core.tools(), home.dir());
    assert!(install::ready(&core.tools(), "video"));
    assert_eq!(shown(&con), core.store.join(&preview).canonicalize().unwrap());
    assert!(!space.join("кеш").exists() && !space.join("інструменти").exists());
    assert_eq!(core.place.shown()["step"], json!(null));
    // new previews are written beside the database, never into the folder
    assert!(work::parse_options(&core.store, &core.tools()).previews.starts_with(home.dir()));

    // another, new space: the tool is there without installing it
    let second = Core::open_or_create_at(&d.path().join("Нове"), &home, &mut |_, _| {}).unwrap();
    assert!(install::ready(&second.tools(), "video"));
    let mut names: Vec<_> = fs::read_dir(&second.data).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, [".skrynia", "Оригінали"]);
}

#[test]
fn with_no_room_everything_works_from_the_folder_and_the_window_says_so() {
    let d = tempfile::tempdir().unwrap();
    let space = d.path().join("Архів");
    old(&space);
    let home = Home::at(d.path().join("home")).with_free(0);
    let core = open(&space, &home);
    assert_eq!(core.store, space);
    go(&core, &home);
    assert!(core.place.shown()["room_mb"].as_u64().unwrap() >= 1024);
    assert_eq!(browse::overview(&core).unwrap()["files"], 1);
}

/// He puts a label, the window closes: the folder alone, on another computer, has the label.
#[test]
fn his_labels_go_with_the_folder() {
    let d = tempfile::tempdir().unwrap();
    let (space, home) = (d.path().join("Архів"), Home::at(d.path().join("home")));
    let id = old(&space);
    let core = open(&space, &home);
    let mut keeper = Keeper::start(Arc::clone(&core), home.clone(), || {});
    pages::act(&core, "mark", &json!({"files": [id], "name": "Родина", "sign": 1})).unwrap();
    keeper.finish();
    assert!(!saved::behind(&core.place.layout, &home).unwrap());
    drop(core);

    let there = d.path().join("інший комп'ютер");
    let moved = there.join("Архів");
    fs::create_dir_all(&there).unwrap();
    fs::rename(&space, &moved).unwrap();
    let other = open(&moved, &Home::at(there.join("home")));
    let card = pages::page(&other, "file_card", &json!({"id": id})).unwrap();
    assert!(card.to_string().contains("Родина"), "{card}");
    // the file itself is found in the folder's new place, and waits to be read again
    assert!(browse::on_disk(&other, &id).unwrap().starts_with(&moved));
    let waiting: i64 = other
        .reader()
        .unwrap()
        .query_row("SELECT count(*) FROM tasks WHERE kind='parse' AND state='queued'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(waiting, 1);
}

/// Once the journal has everything and reads back as it is, it stands for the copy of the labels: the copy
/// goes, and the folder alone still has his words on another computer.
#[test]
fn the_journal_takes_the_place_of_the_copy() {
    let d = tempfile::tempdir().unwrap();
    let (space, home) = (d.path().join("Архів"), Home::at(d.path().join("home")));
    let id = old(&space);
    // the copy as the version before the journal left it
    let core = open(&space, &home);
    pages::act(&core, "mark", &json!({"files": [id], "name": "Родина", "sign": 1})).unwrap();
    saved::write(&core.place.layout, &home).unwrap();
    assert!(space.join(".skrynia/saved").is_dir());

    let mut keeper = Keeper::start(Arc::clone(&core), home.clone(), || {});
    let began = std::time::Instant::now();
    while space.join(".skrynia/saved").exists() {
        assert!(began.elapsed().as_secs() < 60, "the copy is still there");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(core.changes().unwrap().proven(&core.reader().unwrap()));
    // a change made after that gets into the journal when the window closes
    pages::act(&core, "mark", &json!({"files": [id], "name": "Листи", "sign": 1})).unwrap();
    keeper.finish();
    assert!(!space.join(".skrynia/saved").exists());
    drop(core);

    let there = d.path().join("інший комп'ютер");
    fs::create_dir_all(&there).unwrap();
    fs::rename(&space, there.join("Архів")).unwrap();
    let other = open(&there.join("Архів"), &Home::at(there.join("home")));
    let card = pages::page(&other, "file_card", &json!({"id": id})).unwrap().to_string();
    assert!(card.contains("Родина") && card.contains("Листи"), "{card}");
}
