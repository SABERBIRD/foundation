//! The Python code writes a folder of files of every kind a reader opens and imports it into two equal
//! archives. Python parses one, Rust the other; then everything parsing wrote must be the same: the files'
//! dates, states, sizes and hashes, their data, every label and membership with its confidence and value,
//! the stored results, the search index and the queue.
//!
//! Needs Python 3.10+ with Pillow and the repository's `skrynia` package. Without them the test is skipped;
//! set `SKRYNIA_REQUIRE_PYTHON=1` to make it fail instead. `SKRYNIA_PYTHON` selects the interpreter.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use serde_json::Value;
use skrynia_parse::parse::{run_queue, Options};
use skrynia_store::{Archive, Writer};

fn tool() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/parse_reference.py")
}

fn python() -> Option<String> {
    let candidates = match std::env::var("SKRYNIA_PYTHON") {
        Ok(p) => vec![p],
        Err(_) => vec!["python3".into(), "python".into()],
    };
    let check = format!(
        "import sys; sys.path.insert(0, {:?}); sys.exit(sys.version_info < (3, 10)); import PIL, skrynia.process",
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").display().to_string()
    );
    for candidate in candidates {
        if Command::new(&candidate)
            .args(["-I", "-X", "utf8", "-c", &check])
            .status()
            .is_ok_and(|s| s.success())
        {
            return Some(candidate);
        }
    }
    if std::env::var("SKRYNIA_REQUIRE_PYTHON").is_ok_and(|v| v == "1") {
        panic!(
            "Python 3.10+ with Pillow and the skrynia package is required for the parse comparison"
        );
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

/// The reason a broken picture could not be read is worded by each decoder in its own way.
fn normalise(v: &mut Value) {
    const BROKEN: &str = "помилка читання зображення: ";
    match v {
        Value::String(s) => {
            if let Some(i) = s.find(BROKEN) {
                s.truncate(i + BROKEN.len());
                s.push('…');
            }
        }
        Value::Array(a) => a.iter_mut().for_each(normalise),
        Value::Object(o) => o.values_mut().for_each(normalise),
        _ => {}
    }
}

#[test]
fn parsing_matches_python() {
    let Some(py) = python() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let dirs = run(&py, &["build", tmp.path().to_str().unwrap()]);
    run(&py, &["parse", dirs["python"].as_str().unwrap()]);

    let rust = PathBuf::from(dirs["rust"].as_str().unwrap());
    let db = rust.join("skrynia.sqlite");
    skrynia_store::upgrade::upgrade(&db).unwrap();
    let writer = Writer::start(Archive::open(&db).unwrap());
    let reader = Archive::reader(&db).unwrap();
    let counts = run_queue(
        &writer,
        &reader,
        &Options::for_archive(&db),
        None,
        &AtomicBool::new(false),
        |_, _| {},
    )
    .expect("the Rust parse queue runs");
    drop(reader);
    writer.close();
    assert!(counts.ok > 30 && counts.error == 1, "{counts:?}");

    let mut want = run(&py, &["dump", dirs["python"].as_str().unwrap()]);
    let mut got = run(&py, &["dump", rust.to_str().unwrap()]);
    // the Python side keeps what he said of a file inside `extra`; since schema 11 it has a place of its own
    for f in want["files"].as_array_mut().unwrap() {
        let extra = f["extra"].as_object_mut().unwrap();
        extra.remove("date_user");
        extra.remove("sensitive_user");
    }
    normalise(&mut want);
    normalise(&mut got);
    for key in [
        "files",
        "origins",
        "labels",
        "memberships",
        "results",
        "search",
        "tasks",
    ] {
        let (w, g) = (want[key].as_array().unwrap(), got[key].as_array().unwrap());
        let missing: Vec<_> = w.iter().filter(|x| !g.contains(x)).collect();
        let extra: Vec<_> = g.iter().filter(|x| !w.contains(x)).collect();
        assert!(
            missing.is_empty() && extra.is_empty() && w.len() == g.len(),
            "{key} differ from Python\nonly Python:\n{}\nonly Rust:\n{}",
            missing
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            extra
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        );
    }
}
