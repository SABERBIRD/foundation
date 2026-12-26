//! Office Open XML (docx, xlsx, pptx) and OpenDocument (odt, ods, odp), read as `docs.py` reads them
//! with ElementTree: the same elements, in the same order, joined the same way.

use std::io::{Cursor, Read as _};
use std::sync::OnceLock;

use quick_xml::events::Event;
use regex::Regex;
use serde_json::{Map, Value};
use skrynia_labels::tree::python_strip;

use crate::text::{head, iso, Read, MAX_TEXT};

/// An element as ElementTree keeps it: the local name, the attributes (by local name and whether they
/// had a namespace prefix), the text before the first child, the children, and the text after it.
#[derive(Debug, Default)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, bool, String)>,
    pub text: Option<String>,
    pub tail: Option<String>,
    pub children: Vec<Element>,
}

impl Element {
    /// `el.get(name)` for an attribute without a namespace.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, prefixed, _)| !prefixed && n == name)
            .map(|a| a.2.as_str())
    }

    /// `el.iter()`: this element and everything inside it, in document order.
    pub fn iter(&self) -> Vec<&Element> {
        let mut out = vec![self];
        for c in &self.children {
            out.extend(c.iter());
        }
        out
    }

    /// `"".join(el.itertext())`.
    pub fn itertext(&self) -> String {
        let mut out = self.text.clone().unwrap_or_default();
        for c in &self.children {
            out.push_str(&c.itertext());
            out.push_str(c.tail.as_deref().unwrap_or(""));
        }
        out
    }
}

#[derive(Debug)]
pub struct XmlError(pub String);

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for XmlError {}

fn local(name: &[u8]) -> (String, bool) {
    let s = String::from_utf8_lossy(name);
    match s.rsplit_once(':') {
        Some((_, l)) => (l.to_string(), true),
        None => (s.into_owned(), false),
    }
}

fn push_text(stack: &mut [Element], text: &str) {
    let Some(top) = stack.last_mut() else {
        return;
    };
    match top.children.last_mut() {
        Some(last) => last.tail.get_or_insert_with(String::new).push_str(text),
        None => top.text.get_or_insert_with(String::new).push_str(text),
    }
}

fn open(e: &quick_xml::events::BytesStart) -> Result<Element, XmlError> {
    let (tag, _) = local(e.name().as_ref());
    let mut attrs = Vec::new();
    for a in e.attributes() {
        let a = a.map_err(|e| XmlError(e.to_string()))?;
        if a.key.as_ref().starts_with(b"xmlns") {
            continue; // namespace declarations are not attributes to ElementTree
        }
        let (name, prefixed) = local(a.key.as_ref());
        let value = a
            .unescape_value()
            .map_err(|e| XmlError(e.to_string()))?
            .into_owned();
        attrs.push((name, prefixed, value));
    }
    Ok(Element {
        tag,
        attrs,
        ..Default::default()
    })
}

/// `ElementTree.fromstring`: the root element, or an error for XML that is not well formed.
pub fn parse(xml: &[u8]) -> Result<Element, XmlError> {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let mut buf = Vec::new();
    loop {
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| XmlError(e.to_string()))?;
        match ev {
            Event::Start(e) => stack.push(open(&e)?),
            Event::Empty(e) => {
                let el = open(&e)?;
                match stack.last_mut() {
                    Some(top) => top.children.push(el),
                    None if root.is_none() => root = Some(el),
                    None => return Err(XmlError("junk after document element".into())),
                }
            }
            Event::End(_) => {
                let el = stack
                    .pop()
                    .ok_or_else(|| XmlError("unexpected end tag".into()))?;
                match stack.last_mut() {
                    Some(top) => top.children.push(el),
                    None if root.is_none() => root = Some(el),
                    None => return Err(XmlError("junk after document element".into())),
                }
            }
            Event::Text(t) => {
                let s = t.unescape().map_err(|e| XmlError(e.to_string()))?;
                if stack.is_empty() {
                    if !python_strip(&s).is_empty() {
                        return Err(XmlError("text outside the document element".into()));
                    }
                } else {
                    push_text(&mut stack, &s);
                }
            }
            Event::CData(t) => push_text(&mut stack, &String::from_utf8_lossy(&t)),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !stack.is_empty() {
        return Err(XmlError("no element found".into()));
    }
    root.ok_or_else(|| XmlError("no element found".into()))
}

/// A zip archive read the way `zipfile.ZipFile` is used here.
pub struct Zip {
    inner: zip::ZipArchive<Cursor<Vec<u8>>>,
}

impl Zip {
    pub fn new(data: Vec<u8>) -> Result<Zip, XmlError> {
        Ok(Zip {
            inner: zip::ZipArchive::new(Cursor::new(data)).map_err(|e| XmlError(e.to_string()))?,
        })
    }

    /// `z.namelist()`, in the archive's own order.
    pub fn names(&self) -> Vec<String> {
        (0..self.inner.len())
            .filter_map(|i| self.inner.name_for_index(i).map(str::to_string))
            .collect()
    }

    /// `z.read(name)`; `None` when there is no such member (Python's `KeyError`).
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, XmlError> {
        let mut f = match self.inner.by_name(name) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(XmlError(e.to_string())),
        };
        let mut out = Vec::new();
        f.read_to_end(&mut out)
            .map_err(|e| XmlError(e.to_string()))?;
        Ok(Some(out))
    }

    fn need(&mut self, name: &str) -> Result<Vec<u8>, XmlError> {
        self.read(name)?
            .ok_or_else(|| XmlError(format!("There is no item named '{name}' in the archive")))
    }

    /// `ET.fromstring(z.read(name))`, with a missing member or bad XML as `None` (the `except` in the
    /// metadata readers).
    fn tree(&mut self, name: &str) -> Option<Element> {
        self.read(name).ok().flatten().and_then(|x| parse(&x).ok())
    }
}

fn strip_text(el: &Element) -> String {
    python_strip(el.text.as_deref().unwrap_or("")).to_string()
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_numeric() && c.is_ascii_digit())
}

/// Keep only the truthy values (`{k: v for k, v in meta.items() if v}`).
fn truthy(meta: Map<String, Value>) -> Map<String, Value> {
    meta.into_iter()
        .filter(|(_, v)| match v {
            Value::Null => false,
            Value::String(s) => !s.is_empty(),
            Value::Number(n) => n.as_f64() != Some(0.0),
            Value::Bool(b) => *b,
            _ => true,
        })
        .collect()
}

fn opt(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::String)
}

/// `docs._ooxml_meta`.
fn ooxml_meta(z: &mut Zip) -> Map<String, Value> {
    let mut meta = Map::new();
    if let Some(root) = z.tree("docProps/core.xml") {
        for el in &root.children {
            let v = strip_text(el);
            if v.is_empty() {
                continue;
            }
            match el.tag.as_str() {
                "title" => meta.insert("title".into(), Value::String(v)),
                "creator" => meta.insert("author".into(), Value::String(v)),
                "lastModifiedBy" => meta.insert("modified_by".into(), Value::String(v)),
                "created" => meta.insert("created".into(), opt(iso(&v))),
                "modified" => meta.insert("modified".into(), opt(iso(&v))),
                _ => None,
            };
        }
    }
    if let Some(root) = z.tree("docProps/app.xml") {
        for el in &root.children {
            let v = strip_text(el);
            if el.tag == "Application" && !v.is_empty() {
                meta.insert("app".into(), Value::String(v));
            } else if el.tag == "Pages" && is_digits(&v) {
                meta.insert(
                    "pages".into(),
                    v.parse::<i64>().map_or(Value::Null, Value::from),
                );
            }
        }
    }
    truthy(meta)
}

fn gaps(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"\n{3,}").expect("gaps"));
    re.replace_all(text, "\n\n").into_owned()
}

fn numbered(names: &[String], pattern: &str) -> Vec<String> {
    let re = Regex::new(pattern).expect("member pattern");
    let mut found: Vec<(u64, String)> = names
        .iter()
        .filter_map(|n| {
            re.captures(n)
                .and_then(|c| c[1].parse().ok())
                .map(|k| (k, n.clone()))
        })
        .collect();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// `docs.read_docx`.
pub fn read_docx(data: Vec<u8>) -> Result<Read, XmlError> {
    let mut z = Zip::new(data)?;
    let root = parse(&z.need("word/document.xml")?)?;
    let mut paras = Vec::new();
    for p in root.iter().into_iter().filter(|e| e.tag == "p") {
        let mut parts = String::new();
        for el in p.iter() {
            match el.tag.as_str() {
                "t" => parts.push_str(el.text.as_deref().unwrap_or("")),
                "tab" => parts.push('\t'),
                "br" | "cr" => parts.push('\n'),
                _ => {}
            }
        }
        paras.push(parts);
    }
    let meta = ooxml_meta(&mut z);
    let text = gaps(&paras.join("\n"));
    Ok(Read {
        text: head(python_strip(&text), MAX_TEXT).to_string(),
        meta,
        ..Default::default()
    })
}

/// `docs.read_xlsx`.
pub fn read_xlsx(data: Vec<u8>) -> Result<Read, XmlError> {
    let max_rows = 3000;
    let mut z = Zip::new(data)?;
    let names = z.names();
    let mut shared = Vec::new();
    if names.iter().any(|n| n == "xl/sharedStrings.xml") {
        let root = parse(&z.need("xl/sharedStrings.xml")?)?;
        for si in &root.children {
            let s: String = si
                .iter()
                .iter()
                .filter(|t| t.tag == "t")
                .map(|t| t.text.as_deref().unwrap_or(""))
                .collect();
            shared.push(s);
        }
    }
    let sheet_names: Vec<Option<String>> = match z.read("xl/workbook.xml")? {
        Some(x) => match parse(&x) {
            Ok(wb) => wb
                .iter()
                .into_iter()
                .filter(|e| e.tag == "sheet")
                .map(|e| e.get("name").map(str::to_string))
                .collect(),
            Err(_) => Vec::new(),
        },
        None => Vec::new(),
    };
    let sheets = numbered(&names, r"^xl/worksheets/sheet(\d+)\.xml\n?$");
    let mut out: Vec<String> = Vec::new();
    for (i, sh) in sheets.iter().enumerate() {
        let title = match sheet_names.get(i) {
            Some(Some(n)) => n.clone(),
            Some(None) => "None".into(),
            None => sh.clone(),
        };
        out.push(format!("## {title}"));
        let mut rows = 0;
        let root = parse(&z.need(sh)?)?;
        for row in root.iter().into_iter().filter(|e| e.tag == "row") {
            let mut cells: Vec<String> = Vec::new();
            for c in row.children.iter().filter(|c| c.tag == "c") {
                let t = c.get("t");
                let v = c
                    .children
                    .iter()
                    .find(|x| x.tag == "v")
                    .map(|x| x.text.clone());
                let v: Option<String> = v.flatten();
                if t == Some("s") && v.as_deref().is_some_and(is_digits) {
                    let idx: usize = v
                        .as_deref()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(usize::MAX);
                    if idx < shared.len() {
                        cells.push(shared[idx].clone());
                        continue;
                    }
                }
                if t == Some("inlineStr") {
                    cells.push(
                        c.iter()
                            .iter()
                            .filter(|x| x.tag == "t")
                            .map(|x| x.text.as_deref().unwrap_or(""))
                            .collect(),
                    );
                } else if let Some(v) = v {
                    cells.push(v);
                }
            }
            if cells.iter().any(|c| !c.is_empty()) {
                out.push(cells.join("\t"));
            }
            rows += 1;
            if rows >= max_rows {
                out.push("…".into());
                break;
            }
        }
    }
    let mut meta = ooxml_meta(&mut z);
    meta.insert("sheets".into(), Value::from(sheets.len()));
    Ok(Read {
        text: head(&out.join("\n"), MAX_TEXT).to_string(),
        meta,
        ..Default::default()
    })
}

/// `docs.read_pptx`.
pub fn read_pptx(data: Vec<u8>) -> Result<Read, XmlError> {
    let mut z = Zip::new(data)?;
    let slides = numbered(&z.names(), r"^ppt/slides/slide(\d+)\.xml\n?$");
    let mut out = Vec::new();
    for s in &slides {
        let root = parse(&z.need(s)?)?;
        let words: Vec<&str> = root
            .iter()
            .into_iter()
            .filter(|t| t.tag == "t")
            .filter_map(|t| t.text.as_deref().filter(|s| !s.is_empty()))
            .collect();
        out.push(words.join(" "));
    }
    let mut meta = ooxml_meta(&mut z);
    meta.insert("pages".into(), Value::from(slides.len()));
    Ok(Read {
        text: head(&out.join("\n"), MAX_TEXT).to_string(),
        meta,
        ..Default::default()
    })
}

/// `docs._odf_meta`.
fn odf_meta(z: &mut Zip) -> Map<String, Value> {
    let mut meta = Map::new();
    let Some(root) = z.tree("meta.xml") else {
        return meta;
    };
    for el in root.iter() {
        let v = strip_text(el);
        match el.tag.as_str() {
            "title" if !v.is_empty() => {
                meta.insert("title".into(), Value::String(v));
            }
            "initial-creator" if !v.is_empty() => {
                meta.insert("author".into(), Value::String(v));
            }
            "creator" if !v.is_empty() => {
                meta.entry("author").or_insert(Value::String(v));
            }
            "creation-date" if !v.is_empty() => {
                meta.insert("created".into(), opt(iso(&v)));
            }
            "date" if !v.is_empty() => {
                meta.insert("modified".into(), opt(iso(&v)));
            }
            "generator" if !v.is_empty() => {
                meta.insert("app".into(), Value::String(v));
            }
            "document-statistic" => {
                for (k, _, val) in &el.attrs {
                    if k == "page-count" && is_digits(val) {
                        meta.insert(
                            "pages".into(),
                            val.parse::<i64>().map_or(Value::Null, Value::from),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    truthy(meta)
}

/// Walk an OpenDocument body as `read_odf` does: a table row is taken whole and what is inside it is
/// not visited again (`el.clear()`), a paragraph or heading is taken and walked into.
fn odf_walk(el: &Element, out: &mut Vec<String>) {
    match el.tag.as_str() {
        "table-row" => {
            let cells: Vec<String> = el
                .children
                .iter()
                .filter(|c| c.tag == "table-cell")
                .map(|c| python_strip(&c.itertext()).to_string())
                .collect();
            if cells.iter().any(|c| !c.is_empty()) {
                out.push(cells.join("\t"));
            }
            return;
        }
        "p" | "h" => out.push(el.itertext()),
        _ => {}
    }
    for c in &el.children {
        odf_walk(c, out);
    }
}

/// `docs.read_odf`.
pub fn read_odf(data: Vec<u8>) -> Result<Read, XmlError> {
    let mut z = Zip::new(data)?;
    let root = parse(&z.need("content.xml")?)?;
    let mut out = Vec::new();
    odf_walk(&root, &mut out);
    let meta = odf_meta(&mut z);
    let text = gaps(&out.join("\n"));
    Ok(Read {
        text: head(python_strip(&text), MAX_TEXT).to_string(),
        meta,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_tree_text_and_tail() {
        let root = parse(b"<a>x<b>y</b>z<c/>w</a>").unwrap();
        assert_eq!(root.text.as_deref(), Some("x"));
        assert_eq!(root.children[0].tail.as_deref(), Some("z"));
        assert_eq!(root.itertext(), "xyzw");
        assert!(parse(b"<a><b></a>").is_err());
    }
}
