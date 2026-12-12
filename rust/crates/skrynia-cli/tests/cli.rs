//! The command line on a new archive, and its refusal to import into a copy of the real one.

use std::path::Path;
use std::process::Command;

fn run(data: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_skrynia-rs"))
        .arg("--data")
        .arg(data)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            if e.path().is_dir() {
                files(&e.path())
            } else {
                1
            }
        })
        .sum()
}

#[test]
fn import_status_search_and_text() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("нотатка.txt"),
        "Поїздка до Львова, вокзал о 7:15.\n",
    )
    .unwrap();
    let data = dir.path().join("дані");

    let (ok, out) = run(&data, &["import", src.to_str().unwrap()]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Створено новий архів") && out.contains("нових 1"),
        "{out}"
    );

    let (ok, out) = run(&data, &["status"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Файлів: 1") && out.contains("parse / done: 1"),
        "{out}"
    );

    let (ok, out) = run(&data, &["search", "Львова"]);
    assert!(
        ok && out.contains("Знайдено: 1") && out.contains("нотатка.txt"),
        "{out}"
    );

    let (ok, out) = run(&data, &["text", "нотатка"]);
    assert!(ok && out.contains("вокзал о 7:15"), "{out}");

    // text recognition needs the models: a clear message, nothing changed
    let (ok, out) = run(&data, &["ocr"]);
    assert!(!ok && out.contains("det.onnx"), "{out}");

    // faces: the same, and nothing is named without groups to name
    let (ok, out) = run(&data, &["faces"]);
    assert!(
        !ok && out.contains("faces") && out.contains("det.onnx"),
        "{out}"
    );
    let (ok, out) = run(&data, &["setup", "--face-det", "немає.onnx"]);
    assert!(!ok && out.contains("--face-rec"), "{out}");
    let (ok, out) = run(&data, &["status"]);
    assert!(ok && out.contains("Моделі облич: не встановлено"), "{out}");
    let (ok, out) = run(&data, &["people"]);
    assert!(ok && out.contains("Груп облич ще немає"), "{out}");
    let (ok, out) = run(&data, &["name", "1", "Мама"]);
    assert!(!ok && out.contains("немає групи 1"), "{out}");
    let (ok, out) = run(&data, &["name", "1"]);
    assert!(!ok && out.contains("НОМЕР ІМ'Я"), "{out}");
}

#[test]
fn a_copy_of_an_archive_is_never_imported_into() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), "перший").unwrap();
    let real = dir.path().join("справжній");
    assert!(run(&real, &["import", src.to_str().unwrap()]).0);

    // a copy of the archive file alone: its originals are still the real ones
    let copy = dir.path().join("копія");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(real.join("skrynia.sqlite"), copy.join("skrynia.sqlite")).unwrap();
    std::fs::write(src.join("b.txt"), "другий").unwrap();
    let (ok, out) = run(&copy, &["import", src.to_str().unwrap()]);
    assert!(!ok && out.contains("заборонений"), "{out}");
    let in_real = files(&real.join("Оригінали"));
    assert_eq!(in_real, 1, "nothing new in the real originals");

    // reading the copy is fine
    let (ok, out) = run(&copy, &["reparse"]);
    assert!(ok && out.contains("У черзі на розбір: 1"), "{out}");
}

#[test]
fn an_unknown_command_shows_the_help() {
    let dir = tempfile::tempdir().unwrap();
    let (ok, out) = run(dir.path(), &["щось"]);
    assert!(
        !ok && out.contains("skrynia-rs --data ПАПКА status"),
        "{out}"
    );
}
