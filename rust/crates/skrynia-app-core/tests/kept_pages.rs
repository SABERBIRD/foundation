//! Pages read once are kept until the archive changes: the window opens them again, and prepares them
//! while idle, without the core reading the archive anew; any write makes them read again.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skrynia_app_core::pages::{act, page};
use skrynia_app_core::work::Work;
use skrynia_app_core::{people, Core};

#[test]
fn a_page_is_kept_until_the_archive_changes() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("а.txt"), "перший\n").unwrap();
    std::fs::write(src.join("б.txt"), "другий\n").unwrap();
    let core = Arc::new(Core::open_or_create(&dir.path().join("дані")).unwrap());
    core.import(&src, |_, _| {}).unwrap();

    let g0 = core.generation();
    let trash0 = page(&core, "trash", &json!({"source": ""})).unwrap();
    assert_eq!(core.generation(), g0, "reading changes nothing");
    // the same page again is the kept one, also while nothing was written
    assert_eq!(
        page(&core, "trash", &json!({"source": ""})).unwrap(),
        trash0
    );

    // a write through the writer makes it out of date at once (before the caller hears the result)
    let files: Vec<String> = {
        let con = core.reader().unwrap();
        let mut st = con.prepare("SELECT id FROM files").unwrap();
        st.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    act(&core, "trash", &json!({"files": [files[0]]})).unwrap();
    assert!(core.generation() > g0);
    let trash1 = page(&core, "trash", &json!({"source": ""})).unwrap();
    assert_ne!(trash1, trash0, "the trash shows the file just put in it");

    // a change kept outside the database is told with touch()
    let g1 = core.generation();
    core.touch();
    assert_eq!(core.generation(), g1 + 1);

    // the face groups are kept the same way
    let p0 = people::groups(&core, 12).unwrap();
    assert_eq!(people::groups(&core, 12).unwrap(), p0);
}

/// How long each page takes on a real data folder, read anew and then kept:
/// `SKRYNIA_SPEED_DATA=ПАПКА cargo test --release -p skrynia-app-core --test kept_pages -- --ignored --nocapture`
#[test]
#[ignore]
fn page_times_on_a_data_folder() {
    let Ok(data) = std::env::var("SKRYNIA_SPEED_DATA") else {
        return;
    };
    let core = Arc::new(Core::open(std::path::Path::new(&data)).unwrap());
    // the background regrouping first, as in the window after a while
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    let work = Work::start(Arc::clone(&core), move |v| {
        let _ = tx.send(v);
    });
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(120) {
        match rx.recv_timeout(Duration::from_secs(20)) {
            Ok(v) if v["idle"] == true => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    work.pause();
    drop(work);
    let pages: &[(&str, Value)] = &[
        ("findings", json!({"sort": "date", "page": 1})),
        ("findings", json!({"limit": 1})),
        ("labels", json!({})),
        ("albums", json!({})),
        ("unsure", json!({})),
        ("service", json!({"name": "Вміст не розібрано"})),
        ("dups", json!({})),
        ("trash", json!({"source": ""})),
        ("journal", json!({})),
        ("folder", json!({"path": ""})),
    ];
    for (name, args) in pages {
        let t = Instant::now();
        page(&core, name, args).unwrap();
        let first = t.elapsed();
        let t = Instant::now();
        page(&core, name, args).unwrap();
        println!(
            "{name:10} {args}: прочитано {first:?}, вдруге {:?}",
            t.elapsed()
        );
    }
    let t = Instant::now();
    people::groups(&core, 12).unwrap();
    let first = t.elapsed();
    let t = Instant::now();
    people::groups(&core, 12).unwrap();
    println!("people: прочитано {first:?}, вдруге {:?}", t.elapsed());
}
