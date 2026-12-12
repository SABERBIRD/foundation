//! E-mail files (`.eml`), read as `docs.read_eml` reads them with Python's `email` package: the subject,
//! who wrote to whom, the date, the body (plain text first, else the HTML's text) and the attachments.

use chrono::{FixedOffset, NaiveDate, TimeZone};
use mail_parser::{Address, Message, MessageParser, MimeHeaders, PartType};
use serde_json::{Map, Value};

use crate::text::{head, html_to_text, iso_of, to_local, Read, MAX_TEXT};

const SPECIALS: &str = "()<>@,:;.\"[]";

/// `str(Address)` in Python's `email.headerregistry`: the name, quoted when it holds a special
/// character, and the address in angle brackets; or the address alone.
fn render_one(name: Option<&str>, address: Option<&str>) -> String {
    let addr = address.unwrap_or("");
    match name.filter(|n| !n.is_empty()) {
        Some(n) => {
            let n = if n.chars().any(|c| SPECIALS.contains(c)) {
                format!("\"{}\"", n.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                n.to_string()
            };
            format!("{n} <{addr}>")
        }
        None => addr.to_string(),
    }
}

fn render(a: &Address) -> String {
    match a {
        Address::List(list) => list
            .iter()
            .map(|x| render_one(x.name.as_deref(), x.address.as_deref()))
            .collect::<Vec<_>>()
            .join(", "),
        Address::Group(groups) => groups
            .iter()
            .map(|g| {
                let inner: Vec<String> = g
                    .addresses
                    .iter()
                    .map(|x| render_one(x.name.as_deref(), x.address.as_deref()))
                    .collect();
                match g.name.as_deref() {
                    Some(n) => format!("{n}: {};", inner.join(", ")),
                    None => inner.join(", "),
                }
            })
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// `base64` the forgiving way Python decodes a payload: characters outside the alphabet are skipped.
fn base64_lenient(raw: &[u8]) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &c in raw {
        if c == b'=' {
            break;
        }
        if let Some(v) = val(c) {
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
    }
    out
}

/// Quoted-printable as `quopri` decodes it.
fn quoted_printable(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        if c == b'=' {
            if raw.get(i + 1) == Some(&b'\r') && raw.get(i + 2) == Some(&b'\n') {
                i += 3;
                continue;
            }
            if raw.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            let hex = raw
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(b) = hex {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// `part.get_payload(decode=True)`: the bytes after the transfer encoding, `None` for a part that holds
/// other parts.
fn payload(msg: &Message, id: usize) -> Option<Vec<u8>> {
    let part = msg.parts.get(id)?;
    match &part.body {
        PartType::Binary(b) | PartType::InlineBinary(b) => Some(b.to_vec()),
        PartType::Text(_) | PartType::Html(_) => {
            let raw = msg.raw_message.get(part.offset_body..part.offset_end)?;
            Some(match part.encoding {
                mail_parser::Encoding::Base64 => base64_lenient(raw),
                mail_parser::Encoding::QuotedPrintable => quoted_printable(raw),
                mail_parser::Encoding::None => raw.to_vec(),
            })
        }
        PartType::Message(_) | PartType::Multipart(_) => None,
    }
}

fn content_type(msg: &Message, id: usize) -> (String, String) {
    let ct = msg.parts.get(id).and_then(|p| p.content_type());
    match ct {
        Some(ct) => (
            ct.ctype().to_ascii_lowercase(),
            ct.subtype().unwrap_or("plain").to_ascii_lowercase(),
        ),
        None => ("text".into(), "plain".into()),
    }
}

/// `EmailMessage.iter_attachments()` on the message itself.
fn attachment_ids(msg: &Message) -> Vec<usize> {
    let Some(root) = msg.parts.first() else {
        return Vec::new();
    };
    let PartType::Multipart(children) = &root.body else {
        return Vec::new();
    };
    let (maintype, subtype) = content_type(msg, 0);
    if maintype != "multipart" || subtype == "alternative" {
        return Vec::new();
    }
    let mut parts = children.clone();
    if subtype == "related" {
        let start = root.content_type().and_then(|c| c.attribute("start"));
        match start {
            Some(start) => {
                let start = start.trim_matches(['<', '>']);
                parts.retain(|&p| {
                    msg.parts[p]
                        .content_id()
                        .map(|c| c.trim_matches(['<', '>']))
                        != Some(start)
                });
            }
            None if !parts.is_empty() => {
                parts.remove(0);
            }
            None => {}
        }
        return parts;
    }
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for p in parts {
        let (m, s) = content_type(msg, p);
        let body_type = matches!(
            (m.as_str(), s.as_str()),
            ("text", "plain" | "html") | ("multipart", "related" | "alternative")
        );
        let attachment = msg.parts[p]
            .content_disposition()
            .is_some_and(|d| d.ctype().eq_ignore_ascii_case("attachment"));
        if body_type && !attachment && !seen.contains(&s) {
            seen.push(s);
            continue;
        }
        out.push(p);
    }
    out
}

/// `docs.read_eml`.
pub fn read_eml(data: &[u8]) -> Result<Read, String> {
    let msg = MessageParser::default()
        .parse(data)
        .ok_or("not an e-mail")?;
    let mut meta = Map::new();
    if let Some(s) = msg.subject().filter(|s| !s.is_empty()) {
        meta.insert("title".into(), Value::String(head(s, 500).to_string()));
    }
    for (name, value) in [("from", msg.from()), ("to", msg.to()), ("cc", msg.cc())] {
        if let Some(v) = value.map(render).filter(|v| !v.is_empty()) {
            meta.insert(name.into(), Value::String(head(&v, 500).to_string()));
        }
    }
    if let Some(d) = msg.date() {
        let naive =
            NaiveDate::from_ymd_opt(i32::from(d.year), u32::from(d.month), u32::from(d.day))
                .and_then(|x| {
                    x.and_hms_opt(u32::from(d.hour), u32::from(d.minute), u32::from(d.second))
                });
        if let Some(naive) = naive {
            let secs = i32::from(d.tz_hour) * 3600 + i32::from(d.tz_minute) * 60;
            // "-0000" means the zone is unknown: Python keeps that time as it is
            let local = if d.tz_before_gmt && secs == 0 {
                Some(naive)
            } else {
                FixedOffset::east_opt(if d.tz_before_gmt { -secs } else { secs })
                    .and_then(|z| z.from_local_datetime(&naive).single())
                    .map(to_local)
            };
            if let Some(created) = local.and_then(iso_of) {
                meta.insert("created".into(), Value::String(created));
            }
        }
    }
    let body = match msg
        .text_body
        .first()
        .and_then(|&id| msg.parts.get(id))
        .map(|p| &p.body)
    {
        Some(PartType::Text(t)) => t.to_string(),
        Some(PartType::Html(h)) => html_to_text(h).0,
        _ => String::new(),
    };
    let mut attachments = Vec::new();
    for id in attachment_ids(&msg) {
        let name = msg.parts[id]
            .attachment_name()
            .unwrap_or("вкладення")
            .to_string();
        if let Some(data) = payload(&msg, id).filter(|d| !d.is_empty()) {
            attachments.push((name, data));
        }
    }
    let lines: Vec<String> = [
        ("title", "Тема"),
        ("from", "Від"),
        ("to", "Кому"),
        ("cc", "Копія"),
    ]
    .iter()
    .filter_map(|(k, ua)| {
        meta.get(*k)
            .and_then(Value::as_str)
            .map(|v| format!("{ua}: {v}"))
    })
    .collect();
    let text = format!("{}\n\n{body}", lines.join("\n"));
    Ok(Read {
        text: head(&text, MAX_TEXT).to_string(),
        meta,
        flags: Vec::new(),
        attachments,
    })
}
