//! Every answer must equal the Python code's answer, recorded in `rust/fixtures/python_import_reference.json`
//! by `rust/tools/python_reference.py`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use skrynia_import::dups::{group_files, FileRow, Vectors};
use skrynia_import::{dates, import, names, sniff};

fn reference() -> Value {
    serde_json::from_str(include_str!(
        "../../../fixtures/python_import_reference.json"
    ))
    .expect("valid fixture")
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

#[test]
fn file_name_signals_match_python() {
    let r = reference();
    let mut wrong = Vec::new();
    for case in r["filename_date"].as_array().unwrap() {
        let got = names::parse_filename_date(s(&case[0]));
        let got = got.map(|d| (d.date.format("%Y-%m-%dT%H:%M:%S").to_string(), d.has_time));
        let want = case[1]
            .as_str()
            .map(|d| (d.to_string(), case[2].as_bool().unwrap()));
        if got != want {
            wrong.push(format!("date {:?}: python {want:?}, rust {got:?}", case[0]));
        }
    }
    for case in r["series"].as_array().unwrap() {
        let got = names::series(s(&case[0]));
        let want = case[1]
            .as_array()
            .map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_u64().unwrap()));
        if got != want {
            wrong.push(format!(
                "series {:?}: python {want:?}, rust {got:?}",
                case[0]
            ));
        }
    }
    for case in r["clean_stem"].as_array().unwrap() {
        let got = names::clean_stem(s(&case[0]));
        if got != s(&case[1]) {
            wrong.push(format!(
                "clean_stem {:?}: python {:?}, rust {got:?}",
                case[0], case[1]
            ));
        }
    }
    for case in r["splitext"].as_array().unwrap() {
        let name = s(&case[0]);
        if names::splitext_ext(name) != s(&case[1]) {
            wrong.push(format!("splitext {name:?}: python {:?}", case[1]));
        }
        if let Some(stem) = case[2].as_str() {
            if !name.contains('/') && names::stem(name) != stem {
                wrong.push(format!("stem {name:?}: python {stem:?}"));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "differs from Python:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn exif_dates_match_python() {
    let mut wrong = Vec::new();
    for case in reference()["exif_dt"].as_array().unwrap() {
        let got = dates::exif_dt(s(&case[0])).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
        let want = case[1].as_str().map(str::to_string);
        if got != want {
            wrong.push(format!("{:?}: python {want:?}, rust {got:?}", case[0]));
        }
    }
    assert!(wrong.is_empty(), "exif_dt differs:\n{}", wrong.join("\n"));
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn sniff_matches_python() {
    let dir = tempfile::tempdir().unwrap();
    let r = reference();
    let mut wrong = Vec::new();
    for (i, case) in r["sniff"].as_array().unwrap().iter().enumerate() {
        let ext = s(&case[1]);
        let path = dir.path().join(format!("s{i}{ext}"));
        std::fs::write(&path, unhex(s(&case[0]))).unwrap();
        let got = sniff::sniff(&path, ext);
        if got != s(&case[2]) {
            wrong.push(format!(
                "sample {i} ({ext}): python {:?}, rust {got:?}",
                case[2]
            ));
        }
    }
    for (k, v) in r["kind_of"].as_object().unwrap() {
        if sniff::kind_of(k) != s(v) {
            wrong.push(format!("kind_of {k}: python {v}"));
        }
    }
    assert!(wrong.is_empty(), "sniff differs:\n{}", wrong.join("\n"));
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| s(x).to_string())
        .collect()
}

#[test]
fn import_rules_match_python() {
    let r = reference();
    for case in r["is_project_dir"].as_array().unwrap() {
        assert_eq!(
            import::is_project_dir(&strings(&case[0]), &strings(&case[1])),
            case[2].as_bool().unwrap(),
            "{case}"
        );
    }
    for case in r["unreliable_mtime"].as_array().unwrap() {
        let entries: Vec<(String, f64)> = case[0]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| (s(&e[0]).to_string(), e[1].as_f64().unwrap()))
            .collect();
        assert_eq!(
            import::unreliable_mtime_folders(&entries),
            strings(&case[1])
        );
    }
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
}

#[test]
fn duplicate_groups_match_python() {
    for (n, scenario) in reference()["dups"].as_array().unwrap().iter().enumerate() {
        let rows: Vec<FileRow> = scenario["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| FileRow {
                id: s(&r["id"]).to_string(),
                pixel_hash: s(&r["pixel_hash"]).to_string(),
                dhash: text(&r["dhash"]),
                width: num(&r["width"]),
                height: num(&r["height"]),
                taken_at: text(&r["taken_at"]),
                date_source: text(&r["date_source"]),
                extra: text(&r["extra"]),
                rel: text(&r["rel"]),
            })
            .collect();
        let vecs: Vectors = scenario["vecs"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| {
                let v = v.as_array().unwrap();
                (
                    k.clone(),
                    v.iter().map(|x| x.as_f64().unwrap() as f32).collect(),
                )
            })
            .collect();
        let found = group_files(&rows, &vecs);
        let got: Vec<Vec<String>> = found
            .groups
            .iter()
            .map(|g| g.iter().map(|m| m.id.clone()).collect())
            .collect();
        let want: Vec<Vec<String>> = scenario["groups"]
            .as_array()
            .unwrap()
            .iter()
            .map(strings)
            .collect();
        assert_eq!(got, want, "groups of scenario {n}");
        let got_how: BTreeMap<String, String> = found
            .how
            .iter()
            .map(|(k, v)| (k.clone(), (*v).to_string()))
            .collect();
        let want_how: BTreeMap<String, String> = scenario["how"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), s(v).to_string()))
            .collect();
        assert_eq!(got_how, want_how, "how files are related, scenario {n}");
        let members: BTreeSet<&String> = got.iter().flatten().collect();
        assert!(!members.is_empty());
    }
}
