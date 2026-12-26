//! Python and Rust on one archive: each side reads what the other wrote.
//!
//! Needs Python 3 with the repository's `skrynia` package importable (only the standard library is used).
//! Without Python the test is skipped; set `SKRYNIA_REQUIRE_PYTHON=1` to make it fail instead.
//! `SKRYNIA_PYTHON` selects the interpreter.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use skrynia_store::journal::log;
use skrynia_store::labels::{assign, label_id, mark_uncertain, search, Assign, Scope};
use skrynia_store::queue::{enqueue, save_result, ResultMeta};
use skrynia_store::Archive;

fn tool() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/interop_python.py")
}

fn python() -> Option<String> {
    let candidates = match std::env::var("SKRYNIA_PYTHON") {
        Ok(p) => vec![p],
        Err(_) => vec!["python3".into(), "python".into()],
    };
    for candidate in candidates {
        let ok = Command::new(&candidate)
            .args([
                "-I",
                "-c",
                "import sqlite3, sys; sys.exit(sys.version_info < (3, 10))",
            ])
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return Some(candidate);
        }
    }
    if std::env::var("SKRYNIA_REQUIRE_PYTHON").is_ok_and(|v| v == "1") {
        panic!("Python 3.10+ is required for the interop test");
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

#[test]
fn python_and_rust_share_one_archive() {
    let Some(py) = python() else {
        eprintln!("skipped: no Python 3.10+ found");
        return;
    };
    let python_dir = tempfile::tempdir().unwrap();
    let rust_dir = tempfile::tempdir().unwrap();
    let p = python_dir.path().to_str().unwrap();
    let r = rust_dir.path().to_str().unwrap();

    // 1. A new archive made by Rust is the archive Python makes, and Python opens it without migrating.
    run(&py, &["create", p]);
    // Python makes schema 9; schema 10 only adds the user's own store (schema/v10.sql)
    skrynia_store::upgrade::upgrade(&python_dir.path().join("skrynia.sqlite")).unwrap();
    let mut made = Archive::create(rust_dir.path().join("skrynia.sqlite")).unwrap();
    made.ensure_defaults(&rust_dir.path().join("Оригінали"))
        .unwrap();
    drop(made);
    let (from_python, from_rust) = (run(&py, &["schema", p]), run(&py, &["schema", r]));
    assert_eq!(
        from_rust, from_python,
        "the schema snapshot is out of date: run rust/tools/python_reference.py"
    );

    // 2. Rust writes into the archive that Python made …
    let mut archive = Archive::open(python_dir.path().join("skrynia.sqlite")).unwrap();
    let photo = "f".repeat(64);
    let shrike = archive
        .write(|con| {
            con.execute(
                "INSERT INTO files(id,size,added_at) VALUES(?,1,'2020-01-01')",
                [&photo],
            )?;
            let extra = json!({"kind": "виріб"});
            let shrike = label_id(
                con,
                "tag",
                "Шрайк",
                None,
                extra.as_object(),
                Some(1),
                Scope::Own,
            )?;
            assign(
                con,
                &photo,
                &shrike,
                "user",
                &Assign {
                    attribution: Some("user"),
                    ..Default::default()
                },
            )?;
            assign(
                con,
                &photo,
                &shrike,
                "model",
                &Assign {
                    model: "suggest",
                    confidence: 0.82,
                    ..Default::default()
                },
            )?;
            mark_uncertain(con, &photo, "dates", "дата з назви", 0.4, None)?;
            log(
                con,
                "set",
                "label",
                &json!(shrike),
                Some(json!({"label": 7}).as_object().unwrap()),
                None,
                Some(1),
            )?;
            enqueue(con, "recheck", "", Some(&shrike), 30)?;
            save_result(
                con,
                &photo,
                "exif",
                "pillow",
                &json!({"камера": "Canon", "ширина": 4000}),
                &ResultMeta::default(),
            )?;
            Ok(shrike)
        })
        .unwrap();
    drop(archive);

    // … and Python reads exactly what Rust meant.
    let seen = run(&py, &["read", p, &photo]);
    assert_eq!(
        seen["statements"],
        json!([
            {"name": "Невпевнено", "source": "model", "model": "dates", "sign": 1, "confidence": 0.4,
             "value": "{\"чому\":\"дата з назви\"}", "statement_source": null, "attribution": "archive", "solid": 0,
             "confirmations": 1},
            {"name": "Шрайк", "source": "model", "model": "suggest", "sign": 1, "confidence": 0.82, "value": null,
             "statement_source": null, "attribution": "archive", "solid": 0, "confirmations": 1},
            {"name": "Шрайк", "source": "user", "model": "", "sign": 1, "confidence": 1.0, "value": null,
             "statement_source": "set", "attribution": "user", "solid": 1, "confirmations": 1},
        ])
    );
    assert_eq!(seen["search"], json!(["Шрайк"]));
    assert_eq!(seen["result"], json!({"камера": "Canon", "ширина": 4000}));
    assert_eq!(seen["journal"][0][0], "set");
    assert_eq!(seen["journal"][0][1][0], shrike);
    assert_eq!(seen["tasks"], json!([["recheck", shrike, 30, "queued"]]));
    assert_eq!(seen["kind_branch"], "Вироби");

    // 3. Python's assign finds the statement Rust wrote instead of adding a second one.
    let again = run(&py, &["assign-again", p, &photo, &shrike]);
    assert_eq!(again, json!({"rows": 2, "confirmations": 2}));

    // 4. Rust finds the label Python created, under the same id.
    let created = run(&py, &["write", p]);
    let mut archive = Archive::open(python_dir.path().join("skrynia.sqlite")).unwrap();
    archive
        .write(|con| {
            let same = label_id(
                con,
                "tag",
                "Мітка з Python",
                None,
                None,
                Some(1),
                Scope::Own,
            )?;
            assert_eq!(json!(same), created["label"]);
            assert_eq!(
                json!(search(con, "Мітка з Python", 1, 5)?[0].id),
                created["label"]
            );
            Ok(())
        })
        .unwrap();
}
