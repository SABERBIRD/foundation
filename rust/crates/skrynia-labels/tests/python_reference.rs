//! Every answer must equal the Python code's answer, recorded in `rust/fixtures/python_reference.json`
//! by `rust/tools/python_reference.py`.

use serde_json::Value;
use skrynia_labels::{membership_source, name_key, slice_name, tree};

fn reference() -> Value {
    serde_json::from_str(include_str!("../../../fixtures/python_reference.json"))
        .expect("valid fixture")
}

fn opt(v: &Value) -> Option<&str> {
    v.as_str()
}

#[test]
fn name_key_matches_python() {
    let mut wrong = Vec::new();
    for case in reference()["name_key"].as_array().unwrap() {
        let (name, expected) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
        let got = name_key(name);
        if got != expected {
            wrong.push(format!("{name:?}: python {expected:?}, rust {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "name_key differs:\n{}", wrong.join("\n"));
}

#[test]
fn membership_source_matches_python() {
    let cases = reference()["membership_source"].as_array().unwrap().clone();
    assert!(cases.len() > 1000);
    for case in cases {
        let got = membership_source(
            opt(&case[0]),
            opt(&case[1]),
            opt(&case[2]),
            opt(&case[3]),
            case[4].as_f64(),
        );
        assert_eq!(got.as_deref().ok(), case[5].as_str(), "inputs {case:?}");
    }
}

#[test]
fn slice_name_matches_python() {
    for case in reference()["slice_name"].as_array().unwrap() {
        let got = slice_name(case[0].as_str().unwrap(), opt(&case[1]), opt(&case[2]));
        assert_eq!(Some(got.as_str()), case[3].as_str(), "inputs {case:?}");
    }
}

#[test]
fn branch_tables_match_python() {
    let r = reference();
    let branches: Vec<&str> = r["branches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(branches, tree::BRANCHES);
    let pairs = |key: &str| -> Vec<(String, (String, Option<String>))> {
        let mut out: Vec<_> = r[key]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    (
                        v[0].as_str().unwrap().to_owned(),
                        v[1].as_str().map(str::to_owned),
                    ),
                )
            })
            .collect();
        out.sort();
        out
    };
    let ours = |table: &[(&str, (&str, Option<&str>))]| {
        let mut out: Vec<_> = table
            .iter()
            .map(|(k, (b, g))| (k.to_string(), (b.to_string(), g.map(str::to_owned))))
            .collect();
        out.sort();
        out
    };
    assert_eq!(pairs("kind_branch"), ours(&tree::KIND_BRANCH));
    assert_eq!(pairs("facet_branch"), ours(&tree::FACET_BRANCH));
}
