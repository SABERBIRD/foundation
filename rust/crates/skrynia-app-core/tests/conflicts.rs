//! Adding the same file twice (docs/decisions.md, «The same file twice»; scenarios S31–S35): clashes are
//! asked about, and nothing is replaced, copied or linked without an answer.

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use skrynia_app_core::{browse, conflicts, pages, Core};

fn setup() -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("дані");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    (dir, core)
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn names(core: &Core, dir: &str) -> Vec<String> {
    browse::folder(core, dir).unwrap()["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["disk_name"].as_str().unwrap().to_string())
        .collect()
}

fn questions(s: &Value) -> Vec<Value> {
    s["questions"].as_array().unwrap().clone()
}

#[test]
fn same_name_other_content_asks_and_keep_both_adds_2() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("план.txt"), "Перший план\n");
    write(&a.join("лист.txt"), "Привіт\n");
    core.add_paths(&[a.join("план.txt")], "Плани", |_, _| {})
        .unwrap();

    write(&a.join("план.txt"), "Другий, новіший план\n");
    let s = core
        .add_paths(
            &[a.join("план.txt"), a.join("лист.txt")],
            "Плани",
            |_, _| {},
        )
        .unwrap();
    // the file with no clash goes in at once; the other waits for the answer
    assert_eq!(s["new"], 1, "{s}");
    let q = questions(&s);
    assert_eq!(q.len(), 1, "{s}");
    assert_eq!(q[0]["kind"], "name");
    assert_eq!(q[0]["place"], "Плани/план.txt");
    assert_eq!(
        std::fs::read_to_string(originals.join("Плани/план.txt")).unwrap(),
        "Перший план\n"
    );
    assert!(!originals.join("Плани/план (2).txt").exists());

    // the cards: both files, the folder in words
    let c = conflicts::cards(&core, &q[0]).unwrap();
    assert_eq!(c["existing"]["folder"], "Плани", "{c}");
    assert_eq!(c["existing"]["name"], "план.txt", "{c}");
    assert_eq!(c["new"]["name"], "план.txt", "{c}");
    assert_eq!(c["new"]["from"], "а", "{c}");

    // «Зберегти обидва»: the first stays untouched, the second is «план (2).txt»
    let r = conflicts::answer(&core, &q[0], "both").unwrap();
    assert_eq!(r["place"], "Плани/план (2).txt", "{r}");
    assert_eq!(
        std::fs::read_to_string(originals.join("Плани/план.txt")).unwrap(),
        "Перший план\n"
    );
    assert_eq!(
        std::fs::read_to_string(originals.join("Плани/план (2).txt")).unwrap(),
        "Другий, новіший план\n"
    );
    let mut n = names(&core, "Плани");
    n.sort();
    assert_eq!(n, ["лист.txt", "план (2).txt", "план.txt"]);
    // no answer that does not fit the question
    assert!(conflicts::answer(&core, &q[0], "link").is_err());
}

#[test]
fn replace_puts_the_old_file_in_the_bin() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("план.txt"), "Старий\n");
    core.add_paths(&[a.join("план.txt")], "", |_, _| {})
        .unwrap();
    write(&a.join("план.txt"), "Новий\n");
    let s = core
        .add_paths(&[a.join("план.txt")], "", |_, _| {})
        .unwrap();
    let q = questions(&s);
    conflicts::answer(&core, &q[0], "replace").unwrap();
    assert_eq!(
        std::fs::read_to_string(originals.join("план.txt")).unwrap(),
        "Новий\n"
    );
    // the old one is in «Кошик», from where it can be put back
    let t = pages::page(&core, "trash", &serde_json::json!({})).unwrap();
    assert_eq!(t["total"], 1, "{t}");
    assert_eq!(
        std::fs::read_to_string(originals.join(".trash/план.txt")).unwrap(),
        "Старий\n"
    );
}

#[test]
fn the_same_file_in_its_folder_offers_skip_or_both() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("фото.txt"), "одне й те саме\n");
    core.add_paths(&[a.join("фото.txt")], "Фото", |_, _| {})
        .unwrap();
    let s = core
        .add_paths(&[a.join("фото.txt")], "Фото", |_, _| {})
        .unwrap();
    // the same path, size and time: already there, nothing to ask
    assert_eq!(s["unchanged"], 1, "{s}");
    assert!(questions(&s).is_empty());

    let b = dir.path().join("б");
    write(&b.join("фото.txt"), "одне й те саме\n");
    let s = core
        .add_paths(&[b.join("фото.txt")], "Фото", |_, _| {})
        .unwrap();
    let q = questions(&s);
    assert_eq!(q[0]["kind"], "same", "{s}");
    assert!(conflicts::answer(&core, &q[0], "replace").is_err());
    let r = conflicts::answer(&core, &q[0], "both").unwrap();
    assert_eq!(r["place"], "Фото/фото (2).txt");
    assert!(originals.join("Фото/фото (2).txt").is_file());
    let f = browse::folder(&core, "Фото").unwrap();
    let copy = f["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["disk_name"] == "фото (2).txt")
        .unwrap();
    assert_eq!(copy["place_kind"], "copy", "{f}");
    assert_eq!(copy["kept"], "Фото", "{f}");
}

#[test]
fn content_in_another_folder_asks_and_a_link_shows_as_the_file() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("IMG_1.txt"), "кадр\n");
    core.add_paths(&[a.join("IMG_1.txt")], "Фото/2020", |_, _| {})
        .unwrap();
    let b = dir.path().join("б");
    write(&b.join("IMG_1.txt"), "кадр\n");
    write(&b.join("IMG_2.txt"), "інший кадр\n");
    let s = core
        .add_paths(
            &[b.join("IMG_1.txt"), b.join("IMG_2.txt")],
            "Карпати",
            |_, _| {},
        )
        .unwrap();
    let q = questions(&s);
    assert_eq!(q.len(), 1, "{s}");
    assert_eq!(q[0]["kind"], "elsewhere");
    assert_eq!(q[0]["existing_place"], "Фото/2020/IMG_1.txt");
    let c = conflicts::cards(&core, &q[0]).unwrap();
    assert_eq!(c["existing"]["folder"], "Фото › 2020", "{c}");
    // before the answer, the folder shows only the new file: no «та сама, що в …» tile
    assert_eq!(names(&core, "Карпати"), ["IMG_2.txt"]);

    let r = conflicts::answer(&core, &q[0], "link").unwrap();
    assert_eq!(r["place"], "Карпати/IMG_1.txt");
    let link = std::fs::read_to_string(originals.join("Карпати/IMG_1.txt.skrynia")).unwrap();
    assert!(link.starts_with("Скриня: посилання на файл"), "{link}");
    let (fid, name) = skrynia_import::places::read_link(&link).unwrap();
    assert_eq!(name, "IMG_1.txt");
    assert_eq!(fid, q[0]["new_id"].as_str().unwrap());
    // shown in the folder as the file itself, marked; the real one carries the same mark
    let f = browse::folder(&core, "Карпати").unwrap();
    let tile = f["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["disk_name"] == "IMG_1.txt")
        .unwrap();
    assert_eq!(tile["place_kind"], "link", "{f}");
    assert_eq!(tile["linked"], true);
    assert_eq!(tile["id"], q[0]["new_id"]);
    let real = browse::folder(&core, "Фото/2020").unwrap();
    assert_eq!(real["files"][0]["linked"], true, "{real}");
    // the archive's check knows the link file
    let rep = skrynia_import::import::check(&core.reader().unwrap(), false, |_| {}).unwrap();
    assert!(rep.orphans.is_empty(), "{:?}", rep.orphans);
    // taking the link away leaves the real file
    conflicts::remove_place(&core, "Карпати/IMG_1.txt").unwrap();
    assert!(!originals.join("Карпати/IMG_1.txt.skrynia").exists());
    assert!(originals.join("Фото/2020/IMG_1.txt").is_file());
    assert_eq!(names(&core, "Карпати"), ["IMG_2.txt"]);
    assert!(browse::folder(&core, "Фото/2020").unwrap()["files"][0]
        .get("linked")
        .is_none());
}

#[test]
fn content_elsewhere_copy_or_skip() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("лист.txt"), "текст\n");
    core.add_paths(&[a.join("лист.txt")], "Пошта", |_, _| {})
        .unwrap();
    let b = dir.path().join("б");
    write(&b.join("лист.txt"), "текст\n");
    let q = questions(
        &core
            .add_paths(&[b.join("лист.txt")], "Архів листів", |_, _| {})
            .unwrap(),
    );
    conflicts::answer(&core, &q[0], "copy").unwrap();
    assert_eq!(
        std::fs::read_to_string(originals.join("Архів листів/лист.txt")).unwrap(),
        "текст\n"
    );

    let c = dir.path().join("в");
    write(&c.join("лист.txt"), "текст\n");
    let q = questions(
        &core
            .add_paths(&[c.join("лист.txt")], "Інше", |_, _| {})
            .unwrap(),
    );
    conflicts::answer(&core, &q[0], "skip").unwrap();
    // «Не додавати»: nothing in that folder, and next time the same file is not asked about again
    assert!(names(&core, "Інше").is_empty());
    assert!(!originals.join("Інше").exists());
    let again = core
        .add_paths(&[c.join("лист.txt")], "Інше", |_, _| {})
        .unwrap();
    assert_eq!(again["unchanged"], 1, "{again}");
}

#[test]
fn content_in_the_bin_comes_back_here() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("чек.txt"), "120 грн\n");
    core.add_paths(&[a.join("чек.txt")], "Старе", |_, _| {})
        .unwrap();
    let id = browse::folder(&core, "Старе").unwrap()["files"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    pages::act(&core, "trash", &serde_json::json!({"files": [id]})).unwrap();
    let b = dir.path().join("б");
    write(&b.join("чек.txt"), "120 грн\n");
    let q = questions(
        &core
            .add_paths(&[b.join("чек.txt")], "Покупки", |_, _| {})
            .unwrap(),
    );
    assert_eq!(q[0]["kind"], "bin");
    assert_eq!(
        conflicts::cards(&core, &q[0]).unwrap()["existing"]["folder"],
        "Кошик"
    );
    conflicts::answer(&core, &q[0], "restore").unwrap();
    assert!(originals.join("Покупки/чек.txt").is_file());
    assert_eq!(names(&core, "Покупки"), ["чек.txt"]);
    let t = pages::page(&core, "trash", &serde_json::json!({})).unwrap();
    assert_eq!(t["total"], 0, "{t}");
}

/// A file with links goes to the bin only with them (the window asks first, file by file); out of the
/// bin, its links come back where they were (docs/decisions.md, «Links when the file itself goes to the
/// bin»; scenario S36).
#[test]
fn a_linked_file_goes_to_the_bin_with_its_links_and_comes_back_with_them() {
    let (dir, core) = setup();
    let originals = core.data.join("Оригінали");
    let a = dir.path().join("а");
    write(&a.join("IMG_1.txt"), "кадр\n");
    write(&a.join("IMG_9.txt"), "без посилань\n");
    core.add_paths(
        &[a.join("IMG_1.txt"), a.join("IMG_9.txt")],
        "Фото",
        |_, _| {},
    )
    .unwrap();
    let b = dir.path().join("б");
    write(&b.join("IMG_1.txt"), "кадр\n");
    let q = questions(
        &core
            .add_paths(&[b.join("IMG_1.txt")], "Карпати", |_, _| {})
            .unwrap(),
    );
    conflicts::answer(&core, &q[0], "link").unwrap();
    let fid = q[0]["new_id"].as_str().unwrap().to_string();
    let other = browse::folder(&core, "Фото").unwrap()["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["disk_name"] == "IMG_9.txt")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // the window learns which files to ask about: only the one with a link
    let l = pages::page(
        &core,
        "links_of",
        &serde_json::json!({"files": [fid, other]}),
    )
    .unwrap();
    let asked = l["files"].as_array().unwrap();
    assert_eq!(asked.len(), 1, "{l}");
    assert_eq!(asked[0]["id"], fid.as_str());
    assert_eq!(asked[0]["where"], "Фото");
    assert_eq!(asked[0]["links"][0], "Карпати");

    // «У кошик разом з посиланнями»
    pages::act(
        &core,
        "trash",
        &serde_json::json!({"files": [fid], "how": "key"}),
    )
    .unwrap();
    assert!(!originals.join("Карпати/IMG_1.txt.skrynia").exists());
    assert!(names(&core, "Карпати").is_empty());
    let rep = skrynia_import::import::check(&core.reader().unwrap(), false, |_| {}).unwrap();
    assert!(rep.orphans.is_empty(), "{:?}", rep.orphans);

    // out of the bin: the link is back, pointing at the file in its place
    pages::act(&core, "restore", &serde_json::json!({"files": [fid]})).unwrap();
    let link = std::fs::read_to_string(originals.join("Карпати/IMG_1.txt.skrynia")).unwrap();
    assert_eq!(skrynia_import::places::read_link(&link).unwrap().0, fid);
    assert!(originals.join("Фото/IMG_1.txt").is_file());
    assert_eq!(names(&core, "Карпати"), ["IMG_1.txt"]);
    assert_eq!(
        browse::folder(&core, "Карпати").unwrap()["files"][0]["place_kind"],
        "link"
    );
}
