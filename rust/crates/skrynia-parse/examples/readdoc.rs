//! Print what a document reader finds, as JSON, to compare with Python's `docs` readers.
//! `cargo run -p skrynia-parse --example readdoc -- KIND FILE`

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&args[2]).expect("read file");
    let out = match skrynia_parse::readers::read(&args[1], data) {
        Ok(r) => {
            let atts: Vec<Value> = r
                .attachments
                .iter()
                .map(|(n, d)| json!([n, format!("{:x}", Sha256::digest(d))]))
                .collect();
            json!({"text": r.text, "meta": r.meta, "flags": r.flags, "attachments": atts})
        }
        Err(e) => json!({"error": e}),
    };
    println!("{out}");
}
