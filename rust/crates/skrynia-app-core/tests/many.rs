//! Several spaces in one window: «Усі сховища» puts the answers of every space together; each id carries
//! the space it came from; one word finds a label of that name in every space; the same file in two spaces
//! is one tile that knows both; the emoji lives in the space.

use serde_json::{json, Value};
use skrynia_app_core::{many, pages, slices, Core};

fn space(dir: &std::path::Path, name: &str, files: &[(&str, &str)]) -> Core {
    let src = dir.join(format!("{name}-файли"));
    std::fs::create_dir_all(&src).unwrap();
    for (f, text) in files {
        std::fs::write(src.join(f), text).unwrap();
        // one time for all: "newest first" must not hang on which second the test runs in
        let file = std::fs::File::options().write(true).open(src.join(f)).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_750_000_000)).unwrap();
    }
    let core = Core::open_or_create(&dir.join(name)).unwrap();
    core.import(&src, |_, _| {}).unwrap();
    core
}

fn ids(v: &Value) -> Vec<String> {
    v["files"].as_array().unwrap().iter().map(|h| h["id"].as_str().unwrap().to_string()).collect()
}

fn names(v: &Value) -> Vec<String> {
    let mut n: Vec<String> =
        v["files"].as_array().unwrap().iter().map(|h| h["name"].as_str().unwrap().to_string()).collect();
    n.sort();
    n
}

#[test]
fn all_spaces_put_together() {
    let dir = tempfile::tempdir().unwrap();
    let home = space(dir.path(), "Родина", &[("кіт.txt", "Мурчик спить."), ("спільне.txt", "Той самий файл.")]);
    let work = space(dir.path(), "Робота", &[("звіт.txt", "Квартальний звіт."), ("спільне.txt", "Той самий файл.")]);
    let both = [(1u32, &home), (2u32, &work)];
    let everything = json!({"filter": {"all": []}, "sort": "newest"});

    // every file of both spaces, the shared one once, naming both spaces
    let r = many::filter(&both, &everything, 50, 0).unwrap();
    assert_eq!(names(&r), ["звіт.txt", "кіт.txt", "спільне.txt"], "{r}");
    let shared = r["files"].as_array().unwrap().iter().find(|h| h["name"] == "спільне.txt").unwrap();
    assert_eq!(shared["spaces"], json!([1, 2]), "{shared}");
    // each id is tagged with the space it is shown from, and the tag leads back to the plain id
    for h in r["files"].as_array().unwrap() {
        let (num, id) = many::untag(h["id"].as_str().unwrap()).expect("tagged");
        assert_eq!(json!(num), h["space"]);
        assert!(many::is_file_id(id));
    }
    assert_eq!(r["months"].as_array().unwrap().iter().map(|m| m["n"].as_i64().unwrap()).sum::<i64>(), 4);

    // pages: the second page goes on where the first stopped, nothing shown twice
    let a = many::filter(&both, &everything, 2, 0).unwrap();
    let b = many::filter(&both, &everything, 2, 2).unwrap();
    let mut seen = ids(&a);
    seen.extend(ids(&b));
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3, "{a}\n{b}");

    // one label name, a label in each space: the word finds the files of both
    for (core, file) in [(&home, "кіт.txt"), (&work, "звіт.txt")] {
        let found = slices::run(core, &json!({"filter": {"text": file.trim_end_matches(".txt")}}), 10, 0).unwrap();
        let id = found["files"][0]["id"].as_str().unwrap().to_string();
        pages::act(core, "mark", &json!({"files": [id], "name": "Важливе"})).unwrap();
    }
    let by_label = json!({"filter": {"all": [{"label": "Важливе", "id": "§1§00000000-0000-0000-0000-000000000000"}]}});
    let r = many::filter(&both, &by_label, 50, 0).unwrap();
    assert_eq!(names(&r), ["звіт.txt", "кіт.txt"], "{r}");
    // a name only one space has: the other simply adds nothing
    let only = json!({"filter": {"all": [{"label": "Немає ніде такої"}]}});
    assert!(many::filter(&both, &only, 50, 0).is_err() || many::filter(&both, &only, 50, 0).unwrap()["total"] == 0);

    // labels by name: one entry, the files of both added up
    let all = many::labels(&both).unwrap();
    let important: Vec<&Value> = all.iter().filter(|l| l["name"] == "Важливе").collect();
    assert_eq!(important.len(), 1, "{all:?}");
    assert_eq!(important[0]["files"], 2);
    assert!(many::untag(important[0]["id"].as_str().unwrap()).is_some());
    let s = many::suggest(&both, "важл", None, 8).unwrap();
    assert_eq!(s.iter().filter(|l| l["name"] == "Важливе").count(), 1, "{s:?}");

    // the overview adds up
    assert_eq!(many::overview(&both).unwrap()["files"], 4);
}

#[test]
fn tags_go_on_and_off() {
    let file = "a".repeat(64);
    let label = "0b8f6c1e-2f3a-4d5b-9c7e-123456789abc";
    let mut v = json!({"id": file, "labels": [{"id": label, "name": "Кіт"}], "by": {file.clone(): 1}, "n": 3});
    many::tag(&mut v, 7);
    assert_eq!(v["id"], format!("§7§{file}"));
    assert_eq!(v["labels"][0]["id"], format!("§7§{label}"));
    assert_eq!(v["labels"][0]["name"], "Кіт");
    assert!(v["by"].get(format!("§7§{file}")).is_some());
    many::untag_all(&mut v);
    assert_eq!(v["id"], file);
    assert!(v["by"].get(&file).is_some());
    assert_eq!(many::untag("§12§x"), Some((12, "x")));
    assert_eq!(many::untag("x"), None);
}

#[test]
fn the_emoji_lives_in_the_space() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("Родина");
    let _core = Core::open_or_create(&data).unwrap();
    assert_eq!(many::emoji(&data), None);
    many::set_emoji(&data, "🌻").unwrap();
    assert_eq!(many::emoji(&data).as_deref(), Some("🌻"));
    many::set_emoji(&data, "🏠").unwrap();
    assert_eq!(many::emoji(&data).as_deref(), Some("🏠"));
    assert!(many::set_emoji(&data, "  ").is_err());
}
