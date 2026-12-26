//! Markdown files with a YAML frontmatter: reading, writing them back with unknown fields kept, and
//! moving between YAML and JSON (the window speaks JSON).

use std::path::{Path, PathBuf};

use serde_json::{Map, Number, Value};
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

use crate::{err, Res};

/// A Markdown file: its frontmatter (in the file's order) and the text below it, kept as it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc {
    pub head: Map<String, Value>,
    pub body: String,
}

/// Split a Markdown file into its frontmatter and body. A file without a frontmatter has an empty head.
pub fn parse(text: &str) -> Res<Doc> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let first = lines.next().unwrap_or("");
    if first.trim_end() != "---" {
        return Ok(Doc {
            head: Map::new(),
            body: text.to_string(),
        });
    }
    let mut yaml = String::new();
    let mut offset = first.len();
    let mut closed = false;
    for line in lines {
        offset += line.len();
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        yaml.push_str(line);
    }
    if !closed {
        return Err("у файлі не закрито заголовок (рядок «---»)".into());
    }
    let docs = YamlLoader::load_from_str(&yaml)
        .map_err(|e| format!("заголовок файла не читається: {e}"))?;
    let head = match docs.into_iter().next() {
        None | Some(Yaml::Null) => Map::new(),
        Some(y) => match to_json(&y) {
            Value::Object(m) => m,
            _ => return Err("заголовок файла має бути набором полів".into()),
        },
    };
    Ok(Doc {
        head,
        body: text[offset..].to_string(),
    })
}

/// The file's text: the frontmatter, then the body as it was.
pub fn render(doc: &Doc) -> String {
    let mut out = String::new();
    if !doc.head.is_empty() {
        let mut emitted = String::new();
        let mut em = YamlEmitter::new(&mut emitted);
        // a failed dump can only be a writer error, and a String never fails
        let _ = em.dump(&to_yaml(&Value::Object(doc.head.clone())));
        // the emitter starts with its own "---"
        let body = emitted
            .strip_prefix("---")
            .unwrap_or(&emitted)
            .trim_start_matches('\n');
        out.push_str("---\n");
        out.push_str(body);
        out.push_str("\n---\n");
    }
    out.push_str(&doc.body);
    out
}

/// YAML → JSON. Keys that are not text become text; aliases and unreadable values become null.
pub fn to_json(y: &Yaml) -> Value {
    match y {
        Yaml::Real(s) => s
            .parse::<f64>()
            .ok()
            .and_then(Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(s.clone())),
        Yaml::Integer(i) => Value::from(*i),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Boolean(b) => Value::Bool(*b),
        Yaml::Array(a) => Value::Array(a.iter().map(to_json).collect()),
        Yaml::Hash(h) => {
            let mut m = Map::new();
            for (k, v) in h {
                let key = match k {
                    Yaml::String(s) => s.clone(),
                    Yaml::Integer(i) => i.to_string(),
                    Yaml::Real(s) => s.clone(),
                    Yaml::Boolean(b) => b.to_string(),
                    _ => continue,
                };
                m.insert(key, to_json(v));
            }
            Value::Object(m)
        }
        Yaml::Alias(_) | Yaml::Null | Yaml::BadValue => Value::Null,
    }
}

/// JSON → YAML.
pub fn to_yaml(v: &Value) -> Yaml {
    match v {
        Value::Null => Yaml::Null,
        Value::Bool(b) => Yaml::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => Yaml::Integer(i),
            None => Yaml::Real(n.to_string()),
        },
        Value::String(s) => Yaml::String(s.clone()),
        Value::Array(a) => Yaml::Array(a.iter().map(to_yaml).collect()),
        Value::Object(m) => {
            let mut h = Hash::new();
            for (k, v) in m {
                h.insert(Yaml::String(k.clone()), to_yaml(v));
            }
            Yaml::Hash(h)
        }
    }
}

/// Read a Markdown file.
pub fn read(path: &Path) -> Res<Doc> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Write a file whole or not at all: a temporary file beside it, then a rename.
pub fn write(path: &Path, doc: &Doc) -> Res<()> {
    put(path, &render(doc), || true).map(|_| ())
}

/// Put `new` in place of `old` in a file another program may be writing too. The file is read once more just before
/// the rename: when it does not hold `old` any more (or is gone), nothing changes and the answer is `false`.
pub fn swap(path: &Path, old: &str, new: &str) -> Res<bool> {
    put(path, new, || {
        std::fs::read(path).is_ok_and(|now| now == old.as_bytes())
    })
}

fn put(path: &Path, text: &str, still: impl FnOnce() -> bool) -> Res<bool> {
    let dir = path.parent().ok_or("у файла немає папки")?;
    std::fs::create_dir_all(dir).map_err(err)?;
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("note")
    ));
    std::fs::write(&tmp, text).map_err(err)?;
    if !still() {
        let _ = std::fs::remove_file(&tmp);
        return Ok(false);
    }
    std::fs::rename(&tmp, path).map(|()| true).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        err(e)
    })
}

/// A file name for a name: characters Windows does not allow become «_», and it is never empty or a
/// reserved device name.
pub fn file_stem(name: &str) -> String {
    let mut s: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '[' | ']' | '#' | '^' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    s = s
        .trim_end_matches(['.', ' '])
        .trim_start_matches('.')
        .to_string();
    let s: String = s.chars().take(120).collect();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "LPT1", "LPT2", "LPT3",
    ];
    if s.is_empty() || reserved.contains(&s.to_uppercase().as_str()) {
        format!("_{s}")
    } else {
        s
    }
}

/// A path for a new file named after `name` in `dir` that no other file has: `Шрайк.md`, then
/// `Шрайк (2).md` and so on.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let stem = file_stem(name);
    let mut p = dir.join(format!("{stem}.md"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} ({n}).md"));
        n += 1;
    }
    p
}

/// The Markdown files of a folder, by name (none when the folder does not exist).
pub fn markdown_files(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .map(str::to_lowercase)
                            .as_deref()
                            == Some("md")
                        && !p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with('.'))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_keeps_order_unknown_fields_and_body() {
        let text = "---\nskrynia: label\nformat: 1\nid: abc\naliases:\n  - Shrike\n  - Сорокопуд\nfuture: {a: 1}\n---\n# Шрайк\n\nСумка з лінійки «Cube».\n";
        let doc = parse(text).unwrap();
        assert_eq!(doc.head["aliases"], json!(["Shrike", "Сорокопуд"]));
        assert_eq!(doc.head["future"], json!({"a": 1}));
        assert_eq!(doc.body, "# Шрайк\n\nСумка з лінійки «Cube».\n");
        let again = parse(&render(&doc)).unwrap();
        assert_eq!(again, doc);
        let keys: Vec<&String> = again.head.keys().collect();
        assert_eq!(keys, ["skrynia", "format", "id", "aliases", "future"]);
    }

    #[test]
    fn links_are_written_quoted_and_read_back() {
        let mut doc = Doc::default();
        doc.head.insert("label".into(), json!("[[Шрайк]]"));
        let text = render(&doc);
        assert!(
            text.contains("\"[[Шрайк]]\"") || text.contains("'[[Шрайк]]'"),
            "{text}"
        );
        assert_eq!(parse(&text).unwrap().head["label"], json!("[[Шрайк]]"));
    }

    #[test]
    fn no_frontmatter_crlf_and_bom() {
        assert_eq!(parse("просто текст").unwrap().head.len(), 0);
        let d = parse("\u{feff}---\r\nid: x\r\n---\r\nтекст").unwrap();
        assert_eq!(d.head["id"], json!("x"));
        assert_eq!(d.body, "текст");
        assert!(parse("---\nid: x\n").is_err());
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_stem("Шрайк: red/black?"), "Шрайк_ red_black_");
        assert_eq!(file_stem("con"), "_con");
        assert_eq!(file_stem("  "), "_");
        assert_eq!(file_stem(".hidden."), "hidden");
    }
}
