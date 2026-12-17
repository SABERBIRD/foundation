//! Back and forward (ui/nav.js) in a small stand-in for the window, run with node: the order of steps,
//! a view coming back as it was left, a press counted twice, what is open over the page closing first,
//! Backspace in a field, pages read again only when the archive changed. Skipped where node is missing.

use std::path::Path;
use std::process::Command;

#[test]
fn back_and_forward_keep_every_step() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("nav_history.js");
    let out = match Command::new("node").arg(&script).output() {
        Ok(out) => out,
        Err(_) => {
            eprintln!("node is missing: the history of nav.js is not checked here");
            return;
        }
    };
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
}
