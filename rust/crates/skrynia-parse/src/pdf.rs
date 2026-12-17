//! PDF: the document's own fields (title, author, program, dates) and the text of its pages.
//!
//! The Python reader uses pypdf; this one uses lopdf and pdf-extract, so it is a reader of its own
//! (`pdf`), and the text can differ from pypdf's in spaces and line breaks.

use pdf_extract::{Document, Object};
use serde_json::{Map, Value};
use skrynia_labels::tree::python_strip;

use crate::text::{head, iso, Read, MAX_TEXT};

/// The reader's name and version.
pub const READER: (&str, u32) = ("pdf", 1);

/// PDFDocEncoding, where it differs from Latin-1.
fn pdf_doc_char(b: u8) -> char {
    const HIGH: [char; 33] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{fffd}', '€',
    ];
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    match b {
        0x18..=0x1f => LOW[usize::from(b - 0x18)],
        0x80..=0xa0 => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

/// A PDF text string: UTF-16 with its byte order mark, UTF-8 with one, or PDFDocEncoding.
pub fn text_string(raw: &[u8]) -> String {
    if let Some(rest) = raw.strip_prefix(b"\xfe\xff") {
        let units = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect();
    }
    if let Some(rest) = raw.strip_prefix(b"\xff\xfe") {
        let units = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect();
    }
    if let Some(rest) = raw.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    raw.iter().map(|&b| pdf_doc_char(b)).collect()
}

fn info_value(doc: &Document, obj: &Object) -> Option<String> {
    let obj = match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        o => o,
    };
    match obj {
        Object::String(bytes, _) => Some(text_string(bytes)),
        Object::Name(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        _ => None,
    }
}

/// `docs.read_pdf`, with lopdf and pdf-extract in place of pypdf.
pub fn read_pdf(data: &[u8]) -> Result<Read, String> {
    let mut doc = Document::load_mem(data).map_err(|e| e.to_string())?;
    if doc.is_encrypted() && doc.decrypt("").is_err() {
        let mut meta = Map::new();
        meta.insert("encrypted".into(), Value::Bool(true));
        return Ok(Read {
            meta,
            flags: vec!["зашифрований".into()],
            ..Default::default()
        });
    }
    let pages = doc.get_pages();
    let mut meta = Map::new();
    meta.insert("pages".into(), Value::from(pages.len()));
    let info = doc.trailer.get(b"Info").ok().and_then(|o| match o {
        Object::Reference(id) => doc.get_dictionary(*id).ok().cloned(),
        Object::Dictionary(d) => Some(d.clone()),
        _ => None,
    });
    if let Some(info) = info {
        for (key, name) in [
            ("Title", "title"),
            ("Author", "author"),
            ("Creator", "app"),
            ("Producer", "producer"),
        ] {
            if let Some(v) = info
                .get(key.as_bytes())
                .ok()
                .and_then(|o| info_value(&doc, o))
            {
                let v = python_strip(&v);
                if !v.is_empty() {
                    meta.insert(name.into(), Value::String(v.to_string()));
                }
            }
        }
        for (key, name) in [("CreationDate", "created"), ("ModDate", "modified")] {
            if let Some(v) = info
                .get(key.as_bytes())
                .ok()
                .and_then(|o| info_value(&doc, o))
                .and_then(|v| iso(&v))
            {
                meta.insert(name.into(), Value::String(v));
            }
        }
    }
    let mut parts = Vec::new();
    let mut total = 0;
    for &number in pages.keys().take(300) {
        let page = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut s = String::new();
            let mut out = pdf_extract::PlainTextOutput::new(&mut s);
            pdf_extract::output_doc_page(&doc, &mut out, number)
                .ok()
                .map(|_| s)
        }))
        .ok()
        .flatten()
        .unwrap_or_default();
        total += page.chars().count();
        parts.push(page);
        if total > MAX_TEXT {
            break;
        }
    }
    let joined = parts.join("\n\n");
    let text = head(python_strip(&joined), MAX_TEXT).to_string();
    let mut flags = Vec::new();
    let solid = text
        .chars()
        .filter(|c| !(c.is_whitespace() || ('\x1c'..='\x1f').contains(c)))
        .count();
    if solid < 20 * pages.len().clamp(1, 3) {
        flags.push("скан без тексту".to_string());
    }
    Ok(Read {
        text,
        meta,
        flags,
        ..Default::default()
    })
}
