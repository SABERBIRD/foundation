//! The window's scripts share one global scope: a function or top-level `let`/`const` defined twice (often
//! after a merge) silently replaces the other one. This test fails on such a clash.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[test]
fn no_global_name_is_defined_twice() {
    let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut clashes = Vec::new();
    let mut files: Vec<_> = fs::read_dir(&ui)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "js"))
        .collect();
    files.sort();
    for path in files {
        let file = path.file_name().unwrap().to_string_lossy().to_string();
        for line in fs::read_to_string(&path).unwrap().lines() {
            // only top-level definitions: no indentation
            let rest = line
                .strip_prefix("async function ")
                .or_else(|| line.strip_prefix("function "))
                .or_else(|| line.strip_prefix("const "))
                .or_else(|| line.strip_prefix("let "))
                .or_else(|| line.strip_prefix("var "));
            let Some(rest) = rest else { continue };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
                .collect();
            if name.is_empty() {
                continue;
            }
            if let Some(first) = seen.insert(name.clone(), file.clone()) {
                clashes.push(format!("{name}: {first} and {file}"));
            }
        }
    }
    assert!(clashes.is_empty(), "defined twice: {clashes:?}");
}
