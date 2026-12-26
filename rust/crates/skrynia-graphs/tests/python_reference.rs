//! The Python code writes a synthetic archive (products shot on two dates, the user's own marks); then the
//! Python graphs, fusion, same-thing question, label suggestions and series run on it, and so does Rust. Both
//! must find the same candidates, learn the same weights, form the same groups, outings and series, and
//! propose the same labels.
//!
//! Needs Python 3.10+ with numpy and the repository's `skrynia` package. Without scipy the Python side uses
//! small stand-ins for three scipy functions (see rust/tools/graphs_reference.py). Without Python the test is
//! skipped; set `SKRYNIA_REQUIRE_PYTHON=1` to make it fail instead. `SKRYNIA_PYTHON` selects the interpreter.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use skrynia_graphs::{facts, fusion, graphs, series, suggest};
use skrynia_store::Archive;

fn tool() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/graphs_reference.py")
}

fn python() -> Option<String> {
    let candidates = match std::env::var("SKRYNIA_PYTHON") {
        Ok(p) => vec![p],
        Err(_) => vec!["python3".into(), "python".into()],
    };
    let check = format!(
        "import sys; sys.path.insert(0, {:?}); sys.exit(sys.version_info < (3, 10)); import numpy, skrynia.fusion",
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
            "Python 3.10+ with numpy and the skrynia package is required for the graphs comparison"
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

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol * (1.0 + a.abs().max(b.abs()))
}

fn pairs(p: &[graphs::Pair]) -> Value {
    json!(p.iter().map(|(a, b)| [a, b]).collect::<Vec<_>>())
}

fn same_table(what: &str, rust: &[Value], python: &Value, tol: f64) {
    let python = python.as_array().unwrap();
    assert_eq!(rust.len(), python.len(), "{what}: rows");
    for (r, p) in rust.iter().zip(python) {
        assert_eq!(
            (&r["graph"], &r["level"]),
            (&p["graph"], &p["level"]),
            "{what}: order"
        );
        for key in ["m", "u"] {
            let (x, y) = (r[key].as_f64().unwrap(), p[key].as_f64().unwrap());
            assert!(
                close(x, y, tol),
                "{what}: {} {} {key}: rust {x} python {y}",
                r["graph"],
                r["level"]
            );
        }
    }
}

fn same_numbers(what: &str, rust: &[f64], python: &Value, tol: f64) {
    let python = python.as_array().unwrap();
    assert_eq!(rust.len(), python.len(), "{what}: count");
    for (k, (x, y)) in rust.iter().zip(python).enumerate() {
        let y = y.as_f64().unwrap();
        assert!(close(*x, y, tol), "{what}[{k}]: rust {x} python {y}");
    }
}

fn sorted_groups(groups: impl IntoIterator<Item = Vec<String>>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = groups
        .into_iter()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort();
            g
        })
        .collect();
    out.sort();
    out
}

#[test]
fn rust_and_python_agree_on_graphs_events_things_suggestions_and_series() {
    // the Python program is the reference for the old way of adding votes
    skrynia_graphs::weigh::use_reference(true);
    let Some(python) = python() else { return };
    // The one test in this file, so no other thread reads the environment meanwhile.
    std::env::set_var("SKRYNIA_FAKE_CLIP", "1");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_str().unwrap();
    let built = run(&python, &["build", folder]);
    assert_eq!(built["files"], 240);
    let py = run(&python, &["compute", folder]);
    skrynia_store::upgrade::upgrade(&dir.path().join("skrynia.sqlite")).unwrap();
    let con = Archive::reader(dir.path().join("skrynia.sqlite")).unwrap();

    // facts
    let all = facts::load(&con, &facts::LoadOptions::default()).unwrap();
    let pf = py["facts"].as_array().unwrap();
    assert_eq!(all.len(), pf.len());
    for (f, p) in all.iter().zip(pf) {
        assert_eq!(json!(f.id), p["id"]);
        assert!(
            close(f.t.unwrap(), p["t"].as_f64().unwrap(), 0.0),
            "{} time",
            f.id
        );
        assert_eq!(json!(f.camera), p["camera"]);
        assert_eq!(json!(f.gps.map(|g| [g.0, g.1])), p["gps"]);
        assert_eq!(json!(f.folders), p["folders"]);
        assert_eq!(
            json!(f
                .seqs
                .iter()
                .map(|(s, n)| json!([s, *n as i64]))
                .collect::<Vec<_>>()),
            p["seqs"]
        );
        assert_eq!(json!(f.reliable()), p["reliable"]);
        let look: Vec<f64> = f.look.as_ref().unwrap()[..4]
            .iter()
            .map(|x| *x as f64)
            .collect();
        same_numbers("look", &look, &p["look"], 1e-7);
    }
    let things = facts::load_with_user_labels(&con, 1).unwrap();
    let marked: serde_json::Map<String, Value> = things
        .iter()
        .filter(|f| !f.user_labels.is_empty())
        .map(|f| (f.id.clone(), json!(f.user_labels)))
        .collect();
    assert_eq!(Value::Object(marked), py["user_labels"]);

    // candidates and random pairs
    let by_rule = graphs::candidates(&all, None);
    let names: Vec<&str> = by_rule.iter().map(|(r, _)| *r).collect();
    assert_eq!(names, ["time", "folder", "picture", "gps", "look"]);
    for (rule, set) in &by_rule {
        assert_eq!(
            pairs(&set.iter().copied().collect::<Vec<_>>()),
            py["candidates"][rule],
            "candidates {rule}"
        );
    }
    assert_eq!(
        pairs(&graphs::random_pairs(all.len(), 2400, 1)),
        py["random"]
    );

    // learning the event weights
    let union = graphs::union(&by_rule);
    assert_eq!(pairs(&union), py["learn"]["pairs"]);
    let (model, levels) = fusion::learn(
        &all,
        &union,
        graphs::python_event_graphs(false),
        &by_rule,
        true,
        None,
        None,
    );
    same_table(
        "event weights",
        &model.table(),
        &py["learn"]["weights"],
        1e-6,
    );
    assert!(close(
        model.prior,
        py["learn"]["prior"].as_f64().unwrap(),
        1e-9
    ));
    same_numbers(
        "event scores",
        &model.score(&levels),
        &py["learn"]["scores"],
        1e-9,
    );

    // events and outings
    let events = fusion::events_with(
        &all,
        true,
        false,
        Some(graphs::python_event_graphs(false)),
        skrynia_graphs::weigh::Combine::SUM,
        &[],
    );
    // the parts are Python's; the rhythm step that glued them into outings is gone (docs/decisions.md,
    // 2026-12-23), so each part stands alone and its members' support is counted inside the part
    let sorted = |v: &serde_json::Value| {
        let mut g: Vec<Vec<String>> = serde_json::from_value(v.clone()).unwrap();
        for x in &mut g {
            x.sort();
        }
        g.sort();
        g
    };
    assert_eq!(
        sorted(&json!(events.groups)),
        sorted(&py["events"]["groups"]),
        "event parts"
    );
    assert_eq!(events.sessions.len(), events.groups.len(), "one part each");
    assert!(events
        .sessions
        .iter()
        .enumerate()
        .all(|(i, s)| s == &vec![i]));
    assert!(events.pause.is_none(), "no learned pause");
    assert!(
        events.groups.windows(2).all(|w| w[0].len() >= w[1].len()),
        "largest part first"
    );
    same_table(
        "event weights in events",
        &events.model.table(),
        &py["events"]["weights"],
        1e-6,
    );
    for g in &events.groups {
        for id in g {
            let v = events.member_support.get(id).copied().unwrap_or(f64::NAN);
            assert!(v > 0.0 && v <= 1.0, "support {id}");
        }
    }
    let outings = fusion::events_with(
        &all,
        true,
        true,
        Some(graphs::python_event_graphs(true)),
        skrynia_graphs::weigh::Combine::SUM,
        &[],
    );
    assert_eq!(
        json!(outings.groups),
        py["outings"]["groups"],
        "outing parts"
    );
    assert_eq!(json!(outings.sessions), py["outings"]["sessions"]);
    same_table(
        "outing weights",
        &outings.model.table(),
        &py["outings"]["weights"],
        1e-6,
    );
    let (ours, theirs) = (
        outings.model.graphs[0].params(),
        &py["outings"]["params"]["час"],
    );
    for key in ["gap", "inside"] {
        let (x, y) = (ours[key].as_f64().unwrap(), theirs[key].as_f64().unwrap());
        assert!(close(x, y, 1e-9), "outing {key}: rust {x} python {y}");
    }

    // the same-thing question
    let parents = fusion::label_parents(&con).unwrap();
    let thing = fusion::same_thing().affinities_with(
        &things,
        &parents,
        false,
        graphs::python_event_graphs(false),
        skrynia_graphs::weigh::Combine::SUM,
    );
    let py_thing = &py["same_thing"];
    assert_eq!(pairs(&thing.pairs), py_thing["pairs"]);
    same_table(
        "same-thing weights",
        &thing.model.table(),
        &py_thing["weights"],
        1e-6,
    );
    assert!(
        close(thing.cutoff, py_thing["cutoff"].as_f64().unwrap(), 1e-9),
        "same-thing cutoff"
    );
    same_numbers(
        "same-thing scores",
        &thing.scores,
        &py_thing["scores"],
        1e-9,
    );
    assert_eq!(
        thing.trace.last().unwrap()["training"],
        py_thing["training"]
    );
    let groups = fusion::groups(
        &things,
        &thing.pairs,
        &thing.scores,
        &thing.model,
        thing.cutoff,
        2500,
    );
    let ids = sorted_groups(
        groups
            .into_iter()
            .map(|g| g.into_iter().map(|i| things[i].id.clone()).collect()),
    );
    assert_eq!(json!(ids), py_thing["groups"]);

    // label suggestions: the same rows as Python's, each with reasons from the graphs
    let mut cache = None;
    let plan = suggest::plan(&con, &mut cache).unwrap();
    let rows = py["suggestions"]["rows"].as_array().unwrap();
    assert_eq!(
        py["suggestions"]["published"],
        json!({"labels": plan.labels, "suggested": plan.suggestions.len()})
    );
    let mut ours: Vec<&suggest::Suggestion> = plan.suggestions.iter().collect();
    ours.sort_by(|a, b| (&a.file, &a.label).cmp(&(&b.file, &b.label)));
    assert!(
        !ours.is_empty(),
        "the synthetic marks must reach their neighbours"
    );
    for (s, r) in ours.iter().zip(rows) {
        assert_eq!(
            (json!(s.file), json!(s.label), json!(s.sign)),
            (r[0].clone(), r[1].clone(), r[2].clone())
        );
        for (k, x) in [(3, s.confidence), (4, s.prior), (5, s.impact)] {
            assert!(
                close(x, r[k].as_f64().unwrap(), 1e-9),
                "suggestion {} {} column {k}",
                s.file,
                s.label
            );
        }
        let evidence: Value = serde_json::from_str(r[6].as_str().unwrap()).unwrap();
        let ev = s.evidence();
        for (a, b) in ev
            .as_array()
            .unwrap()
            .iter()
            .zip(evidence.as_array().unwrap())
        {
            assert_eq!(a[0], b[0], "evidence anchors");
            assert!(close(a[1].as_f64().unwrap(), b[1].as_f64().unwrap(), 1e-9));
        }
    }
    // reasons: every anchor's path ends at the file, through links the graph has, with every graph's say
    let thing_cache = cache.as_ref().unwrap();
    for (s, why) in plan.suggestions.iter().zip(plan.reasons.iter()) {
        let anchors = why["anchors"].as_array().unwrap();
        assert_eq!(anchors.len(), s.contributions.len());
        for a in anchors {
            let links = a["links"].as_array().unwrap();
            assert!((1..=2).contains(&links.len()));
            assert_eq!(links[0]["from"], a["anchor"]);
            assert_eq!(links.last().unwrap()["to"], json!(s.file));
            for l in links {
                assert!(l["weight"].as_f64().unwrap() >= thing_cache.cutoff.min(0.99) - 1e-12);
                let graphs = l["graphs"].as_array().unwrap();
                assert_eq!(graphs.len(), thing_cache.model.graphs.len());
                assert!(graphs
                    .iter()
                    .any(|g| g["graph"] == "спільні мітки" && g["counted"] == false));
            }
        }
    }

    // publishing goes through the single writer at background priority and keeps the reasons
    let writer =
        skrynia_store::Writer::start(Archive::open(dir.path().join("skrynia.sqlite")).unwrap());
    let (first_file, first_label) = (
        plan.suggestions[0].file.clone(),
        plan.suggestions[0].label.clone(),
    );
    let count = plan.suggestions.len();
    let done = writer
        .submit(skrynia_store::Priority::Background, move |con| {
            suggest::publish(con, &plan)
        })
        .wait()
        .unwrap();
    assert_eq!(
        done,
        suggest::Published::Done {
            labels: py["suggestions"]["published"]["labels"].as_u64().unwrap() as usize,
            suggested: count
        }
    );
    writer.close();
    let stored: i64 = con
        .query_row("SELECT COUNT(*) FROM label_suggestions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(stored as usize, rows.len());
    let why = suggest::reasons_of(&con, &first_file, &first_label)
        .unwrap()
        .expect("reasons kept");
    assert_eq!(why["file"], json!(first_file));

    // series over the outings
    let found =
        series::compute_python(&con, &suggest::thing_revision(&con).unwrap(), &json!({})).unwrap();
    let ours: Vec<Value> = found["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["visits"].clone())
        .collect();
    assert_eq!(json!(ours), py["series"]["groups"], "series");
    let by_visit: BTreeSet<Vec<String>> = ours
        .iter()
        .flat_map(|g| serde_json::from_value::<Vec<Vec<String>>>(g.clone()).unwrap())
        .collect();
    assert!(
        !by_visit.is_empty(),
        "the products shot twice must form series"
    );
    eprintln!(
        "compared: {} suggestions, {} same-thing groups, {} series, {} event parts",
        count,
        ids.len(),
        ours.len(),
        events.groups.len()
    );
}
