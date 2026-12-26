//! Plain texts, HTML and RTF (`docs.py`), and the helpers every document reader shares: decoding bytes
//! as Python decodes them, document dates, junk metadata and the language guess.

use std::sync::OnceLock;

use chrono::{DateTime, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use fancy_regex::Regex as Fancy;
use regex::Regex;
use serde_json::{Map, Value};
use skrynia_labels::tree::python_strip;

use crate::tables;

/// `docs.MAX_TEXT`: the most text kept from one document, in characters.
pub const MAX_TEXT: usize = 300_000;

/// What a document reader returns.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Read {
    pub text: String,
    pub meta: Map<String, Value>,
    pub flags: Vec<String>,
    /// Files inside the document (an e-mail's attachments): name and bytes.
    pub attachments: Vec<(String, Vec<u8>)>,
}

/// Python's `s[:n]` on a string: the first `n` characters.
pub fn head(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((at, _)) => &s[..at],
        None => s,
    }
}

/// Python's `re.sub` with a pattern: every match replaced.
fn sub(re: &Regex, text: &str, with: &str) -> String {
    re.replace_all(text, regex::NoExpand(with)).into_owned()
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("pattern"))
}

fn fancy(cell: &'static OnceLock<Fancy>, pattern: &str) -> &'static Fancy {
    cell.get_or_init(|| Fancy::new(pattern).expect("pattern"))
}

// ---------------------------------------------------------------- decoding

/// The name Python's codec lookup arrives at: lower case, punctuation runs made one `_`, then the alias.
fn codec(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let mut norm = String::new();
    let mut punct = false;
    for c in lower.chars() {
        if c.is_alphanumeric() || c == '.' {
            if punct && !norm.is_empty() {
                norm.push('_');
            }
            if c.is_ascii() {
                norm.push(c);
            }
            punct = false;
        } else {
            punct = true;
        }
    }
    let find = |n: &str| {
        tables::ALIASES
            .binary_search_by(|(k, _)| k.cmp(&n))
            .ok()
            .map(|i| tables::ALIASES[i].1)
    };
    find(&norm).or_else(|| find(&norm.replace('.', "_")))
}

/// `bytes.decode(encoding, "replace")`; `None` when Python does not know the encoding (or this port does
/// not: it knows the common Cyrillic, Western and East Asian ones).
pub fn decode_as(raw: &[u8], encoding: &str) -> Option<String> {
    let name = codec(encoding)?;
    if let Some((_, table)) = tables::CODE_PAGES.iter().find(|(n, _)| *n == name) {
        return Some(
            raw.iter()
                .map(|&b| char::from_u32(u32::from(table[usize::from(b)])).unwrap_or('\u{fffd}'))
                .collect(),
        );
    }
    let label = tables::MULTI_BYTE.iter().find(|(n, _)| *n == name)?.1;
    if label == "utf-8" {
        return Some(String::from_utf8_lossy(raw).into_owned());
    }
    let enc = encoding_rs::Encoding::for_label(label.as_bytes())?;
    Some(enc.decode_without_bom_handling(raw).0.into_owned())
}

/// Python's strict `utf-16-le` decoding.
fn utf16le_strict(raw: &[u8]) -> Option<String> {
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let units = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

/// `docs.decode_bytes`: a BOM, then strict UTF-8, then UTF-16 when the start is full of zero bytes, then
/// Windows-1251.
pub fn decode_bytes(raw: &[u8]) -> String {
    if let Some(rest) = raw.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if raw.starts_with(b"\xff\xfe") || raw.starts_with(b"\xfe\xff") {
        let enc = if raw[0] == 0xff {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        return enc.decode_without_bom_handling(&raw[2..]).0.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    if raw[..raw.len().min(200)]
        .iter()
        .filter(|&&b| b == 0)
        .count()
        > 20
    {
        if let Some(s) = utf16le_strict(raw) {
            return s;
        }
    }
    decode_as(raw, "cp1251").expect("cp1251 is in the tables")
}

// ---------------------------------------------------------------- dates and metadata

fn num(s: &str) -> Option<u32> {
    if s.bytes().all(|b| b.is_ascii_digit()) && !s.is_empty() {
        s.parse().ok()
    } else {
        None
    }
}

/// Python's `datetime.fromisoformat` (3.13) for the forms documents use: an extended or basic date, any
/// one character before the time, `HH[:MM[:SS[.f…]]]` or `HHMM[SS]`, and `Z` or an offset.
pub fn from_isoformat(s: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    let chars: Vec<char> = s.chars().collect();
    let take =
        |a: usize, b: usize| -> Option<String> { chars.get(a..b).map(|c| c.iter().collect()) };
    // the date: YYYY-MM-DD or YYYYMMDD
    let (date, rest) = if chars.get(4) == Some(&'-') {
        let y = num(&take(0, 4)?)?;
        if chars.get(7) != Some(&'-') {
            return None;
        }
        (
            NaiveDate::from_ymd_opt(y as i32, num(&take(5, 7)?)?, num(&take(8, 10)?)?)?,
            10,
        )
    } else {
        let y = num(&take(0, 4)?)?;
        (
            NaiveDate::from_ymd_opt(y as i32, num(&take(4, 6)?)?, num(&take(6, 8)?)?)?,
            8,
        )
    };
    if chars.len() == rest {
        return Some((date.and_hms_opt(0, 0, 0)?, None));
    }
    let time: String = chars[rest + 1..].iter().collect();
    // the offset: Z, or + / - and what follows
    let (clock, tz) = match time.find(['Z', '+', '-']) {
        Some(at) => (&time[..at], Some(&time[at..])),
        None => (time.as_str(), None),
    };
    let (main, frac) = match clock.find(['.', ',']) {
        Some(at) => (&clock[..at], Some(&clock[at + 1..])),
        None => (clock, None),
    };
    let parts: Vec<&str> = if main.contains(':') {
        main.split(':').collect()
    } else {
        main.as_bytes()
            .chunks(2)
            .map(|c| std::str::from_utf8(c).unwrap_or("x"))
            .collect()
    };
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.len() != 2) {
        return None;
    }
    if frac.is_some() && parts.len() != 3 {
        return None;
    }
    let mut hms = [0u32; 3];
    for (i, p) in parts.iter().enumerate() {
        hms[i] = num(p)?;
    }
    if let Some(f) = frac {
        num(f)?;
    }
    let t = NaiveTime::from_hms_opt(hms[0], hms[1], hms[2])?;
    let offset = match tz {
        None => None,
        Some("Z") => Some(FixedOffset::east_opt(0)?),
        Some(z) => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let body = &z[1..];
            let p: Vec<&str> = if body.contains(':') {
                body.split(':').collect()
            } else {
                body.as_bytes()
                    .chunks(2)
                    .map(|c| std::str::from_utf8(c).unwrap_or("x"))
                    .collect()
            };
            if p.is_empty() || p.len() > 3 || p.iter().any(|x| x.len() != 2 && !x.contains('.')) {
                return None;
            }
            let h = num(p[0])?;
            let m = p.get(1).map_or(Some(0), |v| num(v))?;
            let s = p
                .get(2)
                .map_or(Some(0), |v| num(v.split('.').next().unwrap_or("x")))?;
            if h > 23 || m > 59 || s > 59 {
                return None;
            }
            Some(FixedOffset::east_opt(
                sign * (h * 3600 + m * 60 + s) as i32,
            )?)
        }
    };
    Some((date.and_time(t), offset))
}

/// A zoned time as local time without the zone (Python's `.astimezone().replace(tzinfo=None)`).
pub fn to_local(d: DateTime<FixedOffset>) -> NaiveDateTime {
    d.with_timezone(&Local).naive_local()
}

/// `docs._iso`: a document date (PDF `D:…`, ISO 8601) as ISO local time without the zone, or `None`.
pub fn iso(s: &str) -> Option<String> {
    static PDF: OnceLock<Regex> = OnceLock::new();
    let s = python_strip(s);
    if s.is_empty() {
        return None;
    }
    let pdf = re(&PDF, r"^D:(\d{4})(\d{2})?(\d{2})?(\d{2})?(\d{2})?(\d{2})?");
    let d = if let Some(c) = pdf.captures(s) {
        let part =
            |i: usize, default: u32| c.get(i).map_or(Some(default), |m| m.as_str().parse().ok());
        let date = NaiveDate::from_ymd_opt(part(1, 1)? as i32, part(2, 1)?, part(3, 1)?)?;
        date.and_hms_opt(part(4, 0)?, part(5, 0)?, part(6, 0)?)?
    } else {
        let (naive, tz) = from_isoformat(&s.replace('Z', "+00:00"))?;
        match tz {
            Some(z) => to_local(z.from_local_datetime(&naive).single()?),
            None => naive,
        }
    };
    iso_of(d)
}

/// The tail of `_iso`: the year check and the ISO form without fractions.
pub fn iso_of(d: NaiveDateTime) -> Option<String> {
    use chrono::Datelike;
    if !(1980..=2100).contains(&d.year()) {
        return None;
    }
    Some(d.format("%Y-%m-%dT%H:%M:%S").to_string())
}

const JUNK_META: [&str; 17] = [
    "anonymous",
    "untitled",
    "unknown",
    "user",
    "admin",
    "administrator",
    "author",
    "owner",
    "користувач",
    "пользователь",
    "без назви",
    "без названия",
    "document",
    "документ",
    "noname",
    "-",
    "",
];

/// `docs.clean_meta`: empty and template values («anonymous», «untitled» …) dropped.
pub fn clean_meta(meta: &Map<String, Value>) -> Map<String, Value> {
    meta.iter()
        .filter(|(_, v)| match v {
            Value::Null => false,
            Value::String(s) => {
                !s.is_empty() && !JUNK_META[..16].contains(&python_strip(s).to_lowercase().as_str())
            }
            _ => true,
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// `docs.detect_lang`: `uk`, `ru`, `cyr` (Cyrillic, can't tell which), `en`, or `None` for too little text.
pub fn detect_lang(text: &str) -> Option<&'static str> {
    let sample = head(text, 20_000).to_lowercase();
    let (mut cyr, mut lat, mut uk, mut ru) = (0usize, 0usize, 0usize, 0usize);
    for c in sample.chars() {
        if ('а'..='я').contains(&c) || "іїєґё".contains(c) {
            cyr += 1;
        }
        if c.is_ascii_lowercase() {
            lat += 1;
        }
        if "іїєґ".contains(c) {
            uk += 1;
        }
        if "ыэъё".contains(c) {
            ru += 1;
        }
    }
    if cyr + lat < 30 {
        return None;
    }
    if cyr > lat {
        if uk >= ru && uk > 0 {
            return Some("uk");
        }
        if ru > uk {
            return Some("ru");
        }
        return Some("cyr");
    }
    Some("en")
}

// ---------------------------------------------------------------- plain text

/// `docs.read_text`.
pub fn read_text(raw: &[u8]) -> Read {
    let raw = &raw[..raw.len().min(MAX_TEXT * 2)];
    Read {
        text: head(&decode_bytes(raw), MAX_TEXT).to_string(),
        ..Default::default()
    }
}

// ---------------------------------------------------------------- HTML

fn html5_lookup(name: &str) -> Option<&'static str> {
    tables::HTML5
        .binary_search_by(|(k, _)| k.cmp(&name))
        .ok()
        .map(|i| tables::HTML5[i].1)
}

/// `html.unescape`.
pub fn unescape(s: &str) -> String {
    static CHARREF: OnceLock<Regex> = OnceLock::new();
    if !s.contains('&') {
        return s.to_string();
    }
    let charref = re(
        &CHARREF,
        r"&(#[0-9]+;?|#[xX][0-9a-fA-F]+;?|[^\t\n\x0c <&#;]{1,32};?)",
    );
    charref
        .replace_all(s, |c: &regex::Captures| {
            let s = &c[1];
            if let Some(n) = s.strip_prefix('#') {
                let (digits, radix) = match n.strip_prefix(['x', 'X']) {
                    Some(h) => (h.trim_end_matches(';'), 16),
                    None => (n.trim_end_matches(';'), 10),
                };
                // a number too big for any character counts as past the last one
                let num = u32::from_str_radix(digits, radix).unwrap_or(u32::MAX);
                if let Some(&(_, ch)) = tables::INVALID_CHARREFS.iter().find(|(k, _)| *k == num) {
                    return ch.to_string();
                }
                if (0xD800..=0xDFFF).contains(&num) || num > 0x10FFFF {
                    return "\u{fffd}".into();
                }
                if tables::INVALID_CODEPOINTS.binary_search(&num).is_ok() {
                    return String::new();
                }
                return char::from_u32(num).map_or_else(|| "\u{fffd}".into(), String::from);
            }
            if let Some(v) = html5_lookup(s) {
                return v.to_string();
            }
            let cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
            for x in (2..cuts.len()).rev() {
                if let Some(v) = html5_lookup(&s[..cuts[x]]) {
                    return format!("{v}{}", &s[cuts[x]..]);
                }
            }
            format!("&{s}")
        })
        .into_owned()
}

/// What `docs._HTMLText` collects while `html.parser.HTMLParser` walks the page.
#[derive(Default)]
struct HtmlText {
    out: String,
    skip: usize,
    in_title: bool,
    title: String,
}

const BLOCK: [&str; 14] = [
    "p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "table", "section", "article",
];

impl HtmlText {
    fn start(&mut self, tag: &str) {
        if matches!(tag, "script" | "style" | "noscript") {
            self.skip += 1;
        } else if tag == "title" {
            self.in_title = true;
        } else if BLOCK.contains(&tag) {
            self.out.push('\n');
        }
    }

    fn end(&mut self, tag: &str) {
        if matches!(tag, "script" | "style" | "noscript") && self.skip > 0 {
            self.skip -= 1;
        } else if tag == "title" {
            self.in_title = false;
        } else if matches!(tag, "td" | "th") {
            self.out.push('\t');
        }
    }

    fn data(&mut self, data: &str) {
        if self.in_title {
            self.title.push_str(data);
        } else if self.skip == 0 {
            self.out.push_str(data);
        }
    }
}

const CDATA: [&str; 6] = ["script", "style", "xmp", "iframe", "noembed", "noframes"];
const RCDATA: [&str; 2] = ["textarea", "title"];

/// `html.parser.HTMLParser(convert_charrefs=True)` fed the whole page and closed, reporting start tags,
/// end tags and text (comments, declarations and attributes are not needed here).
fn html_walk(raw: &str, h: &mut HtmlText) {
    static STARTTAGOPEN: OnceLock<Regex> = OnceLock::new();
    static ENDTAGOPEN: OnceLock<Regex> = OnceLock::new();
    static TAGFIND: OnceLock<Fancy> = OnceLock::new();
    static ATTRFIND: OnceLock<Fancy> = OnceLock::new();
    static LOCATETAGEND: OnceLock<Fancy> = OnceLock::new();
    static COMMENTABRUPT: OnceLock<Regex> = OnceLock::new();
    static COMMENTCLOSE: OnceLock<Regex> = OnceLock::new();
    static AMP_END: OnceLock<Regex> = OnceLock::new();
    let starttagopen = re(&STARTTAGOPEN, r"^<[a-zA-Z]");
    let endtagopen = re(&ENDTAGOPEN, r"^</[a-zA-Z]");
    let tagfind = fancy(
        &TAGFIND,
        r"([a-zA-Z][^\t\n\r\x0c />]*)(?:[\t\n\r\x0c ]|/(?!>))*",
    );
    let attrfind = fancy(
        &ATTRFIND,
        concat!(
            r#"((?<=['"\t\n\r\x0c /])[^\t\n\r\x0c />][^\t\n\r\x0c /=>]*)"#,
            r#"([\t\n\r\x0c ]*=[\t\n\r\x0c ]*('[^']*'|"[^"]*"|(?!['"])[^>\t\n\r\x0c ]*))?"#,
            r"(?:[\t\n\r\x0c ]|/(?!>))*"
        ),
    );
    let locatetagend = fancy(
        &LOCATETAGEND,
        concat!(
            r"[a-zA-Z][^\t\n\r\x0c />]*[\t\n\r\x0c /]*",
            r#"(?:(?<=['"\t\n\r\x0c /])[^\t\n\r\x0c />][^\t\n\r\x0c /=>]*"#,
            r#"(?:[\t\n\r\x0c ]*=[\t\n\r\x0c ]*(?:'[^']*'|"[^"]*"|(?!['"])[^>\t\n\r\x0c ]*))?"#,
            r"[\t\n\r\x0c /]*)*>?"
        ),
    );
    let commentabrupt = re(&COMMENTABRUPT, r"^-?>");
    let commentclose = re(&COMMENTCLOSE, r"--!?>");
    let amp_end = re(&AMP_END, r"[\t\n\r\x0c ;]");
    // a match that has to start exactly at `at`
    let at_match = |rx: &Fancy, at: usize| -> Option<fancy_regex::Captures<'_>> {
        rx.captures_from_pos(raw, at)
            .ok()
            .flatten()
            .filter(|c| c.get(0).is_some_and(|m| m.start() == at))
    };
    let find = |pat: &str, from: usize| raw.get(from..).and_then(|r| r.find(pat)).map(|p| p + from);
    let n = raw.len();
    let mut cdata: Option<(String, bool)> = None; // the element, and whether it is escapable
    let mut i = 0;
    while i < n {
        let j = match &cdata {
            None => match find("<", i) {
                Some(j) => j,
                None => {
                    let from = i.max(n.saturating_sub(34));
                    let from = (from..=n).find(|&p| raw.is_char_boundary(p)).unwrap_or(n);
                    if let Some(amp) = raw[from..].rfind('&').map(|p| p + from) {
                        if !amp_end.is_match(&raw[amp..]) {
                            break;
                        }
                    }
                    n
                }
            },
            Some((elem, _)) => {
                // `</elem` followed by whitespace, / or >, in any case
                let mut found = None;
                let lower = raw[i..].to_ascii_lowercase();
                let pat = format!("</{elem}");
                let mut from = 0;
                while let Some(p) = lower[from..].find(&pat) {
                    let at = from + p;
                    let after = lower.as_bytes().get(at + pat.len());
                    if matches!(
                        after,
                        Some(b'\t' | b'\n' | b'\r' | b'\x0c' | b' ' | b'/' | b'>')
                    ) {
                        found = Some(i + at);
                        break;
                    }
                    from = at + 1;
                }
                match found {
                    Some(j) => j,
                    None => break,
                }
            }
        };
        if i < j {
            let escapable = cdata.as_ref().is_none_or(|c| c.1);
            if escapable {
                h.data(&unescape(&raw[i..j]));
            } else {
                h.data(&raw[i..j]);
            }
        }
        i = j;
        if i == n {
            break;
        }
        let rest = &raw[i..];
        let mut k: Option<usize> = None; // None: not terminated
        if starttagopen.is_match(rest) {
            // check_for_whole_start_tag, then parse_starttag
            let end = at_match(locatetagend, i + 1).map(|c| c.get(0).map_or(i + 1, |m| m.end()));
            if let Some(endpos) = end.filter(|&e| raw[..e].ends_with('>')) {
                let tm = at_match(tagfind, i + 1).expect("a tag name follows <letter");
                let tag = tm.get(1).map_or("", |m| m.as_str()).to_lowercase();
                let mut kk = tm.get(0).map_or(i + 1, |m| m.end());
                while kk < endpos {
                    match at_match(attrfind, kk) {
                        Some(m) => kk = m.get(0).map_or(kk, |m| m.end()),
                        None => break,
                    }
                }
                let tail = python_strip(raw.get(kk..endpos).unwrap_or(""));
                if tail != ">" && tail != "/>" {
                    h.data(&raw[i..endpos]);
                } else if tail.ends_with("/>") {
                    h.start(&tag);
                    h.end(&tag);
                } else {
                    h.start(&tag);
                    if CDATA.contains(&tag.as_str()) || tag == "plaintext" {
                        cdata = Some((tag.clone(), false));
                    } else if RCDATA.contains(&tag.as_str()) {
                        cdata = Some((tag.clone(), true));
                    }
                }
                k = Some(endpos);
            }
        } else if rest.starts_with("</") {
            // parse_endtag
            if find(">", i + 2).is_some() {
                if !endtagopen.is_match(rest) {
                    if rest.starts_with("</>") {
                        k = Some(i + 3);
                    } else {
                        k = find(">", i + 2).map(|p| p + 1);
                    }
                } else {
                    let end =
                        at_match(locatetagend, i + 2).map(|c| c.get(0).map_or(i + 2, |m| m.end()));
                    if let Some(j) = end.filter(|&e| raw[..e].ends_with('>')) {
                        let tm = at_match(tagfind, i + 2).expect("a tag name follows </letter");
                        let tag = tm.get(1).map_or("", |m| m.as_str()).to_lowercase();
                        h.end(&tag);
                        cdata = None;
                        k = Some(j);
                    }
                }
            }
        } else if rest.starts_with("<!--") {
            k = match commentabrupt.find(&raw[i + 4..]) {
                Some(m) => Some(i + 4 + m.end()),
                None => commentclose.find(&raw[i + 4..]).map(|m| i + 4 + m.end()),
            };
        } else if rest.starts_with("<?") {
            k = find(">", i + 2).map(|p| p + 1);
        } else if rest.starts_with("<!") {
            k = if rest.starts_with("<![CDATA[") {
                find("]]>", i + 9).map(|p| p + 3)
            } else if rest
                .get(..9)
                .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype"))
            {
                find(">", i + 9).map(|p| p + 1)
            } else {
                find(">", i + 2).map(|p| p + 1)
            };
        } else {
            h.data("<");
            k = Some(i + 1);
        }
        let k = match k {
            Some(k) => k,
            None => {
                // the page ends inside this markup: what Python reports as text is only a bare "</"
                if rest.starts_with("</") && i + 2 == n {
                    h.data("</");
                }
                n
            }
        };
        i = k;
    }
    if i < n {
        let escapable = cdata.as_ref().is_none_or(|c| c.1);
        if escapable {
            h.data(&unescape(&raw[i..n]));
        } else {
            h.data(&raw[i..n]);
        }
    }
}

/// `docs.html_to_text`: the text of a page and its title.
pub fn html_to_text(src: &str) -> (String, String) {
    static SPACES: OnceLock<Regex> = OnceLock::new();
    static GAPS: OnceLock<Regex> = OnceLock::new();
    let mut h = HtmlText::default();
    html_walk(src, &mut h);
    let text = sub(re(&SPACES, r"[ \t\r\x0c\x0b]+"), &h.out, " ");
    let text = sub(re(&GAPS, r"\n[\s\x1c-\x1f]*\n+"), &text, "\n\n");
    (
        python_strip(&text).to_string(),
        python_strip(&h.title).to_string(),
    )
}

/// `docs.read_html`.
pub fn read_html(raw: &[u8]) -> Read {
    static CHARSET: OnceLock<regex::bytes::Regex> = OnceLock::new();
    let raw = &raw[..raw.len().min(MAX_TEXT * 4)];
    let charset = CHARSET.get_or_init(|| {
        regex::bytes::Regex::new(r#"(?i-u)charset=["']?([A-Za-z0-9_-]+)"#).expect("charset pattern")
    });
    let src = charset
        .captures(&raw[..raw.len().min(4000)])
        .and_then(|c| std::str::from_utf8(&c[1]).ok().map(str::to_string))
        .and_then(|name| decode_as(raw, &name));
    let (text, title) = html_to_text(&src.unwrap_or_else(|| decode_bytes(raw)));
    let mut meta = Map::new();
    if !title.is_empty() {
        meta.insert("title".into(), Value::String(title));
    }
    Read {
        text: head(&text, MAX_TEXT).to_string(),
        meta,
        ..Default::default()
    }
}

// ---------------------------------------------------------------- RTF

const RTF_SKIP: [&str; 27] = [
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "object",
    "header",
    "footer",
    "headerl",
    "headerr",
    "footerl",
    "footerr",
    "listtable",
    "listoverridetable",
    "revtbl",
    "rsidtbl",
    "generator",
    "xmlnstbl",
    "themedata",
    "colorschememapping",
    "latentstyles",
    "datastore",
    "filetbl",
    "fldinst",
    "mmathPr",
    "pgdsctbl",
    "",
];

/// `docs.rtf_to_text`.
pub fn rtf_to_text(src: &str) -> String {
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    static CPG: OnceLock<Regex> = OnceLock::new();
    static GAPS: OnceLock<Regex> = OnceLock::new();
    let token = re(
        &TOKEN,
        r"(?s)\\([a-zA-Z]+)(-?\d+)? ?|\\'([0-9a-fA-F]{2})|\\(.)|([{}])|([^\\{}]+)",
    );
    let mut codepage = "cp1252".to_string();
    if let Some(c) = re(&CPG, r"\\ansicpg(\d+)").captures(head(src, 2000)) {
        codepage = format!("cp{}", &c[1]);
    }
    let decode = |bytes: &[u8]| {
        decode_as(bytes, &codepage).unwrap_or_else(|| decode_as(bytes, "cp1252").expect("cp1252"))
    };
    let mut out = String::new();
    let mut stack: Vec<(bool, i64)> = Vec::new();
    let (mut skip, mut uc, mut pending_skip) = (false, 1i64, 0i64);
    let mut hexbuf: Vec<u8> = Vec::new();
    for c in token.captures_iter(src) {
        if let Some(hx) = c.get(3) {
            if pending_skip > 0 {
                pending_skip -= 1;
                continue;
            }
            hexbuf.push(u8::from_str_radix(hx.as_str(), 16).unwrap_or(0));
            continue;
        }
        if !hexbuf.is_empty() {
            if !skip {
                out.push_str(&decode(&hexbuf));
            }
            hexbuf.clear();
        }
        if let Some(b) = c.get(5) {
            if b.as_str() == "{" {
                stack.push((skip, uc));
            } else if let Some((s, u)) = stack.pop() {
                skip = s;
                uc = u;
            }
        } else if let Some(ch) = c.get(4) {
            match ch.as_str() {
                "*" => skip = true,
                "\\" | "{" | "}" if !skip => out.push_str(ch.as_str()),
                "~" if !skip => out.push(' '),
                "\n" if !skip => out.push('\n'),
                _ => {}
            }
        } else if let Some(word) = c.get(1) {
            let word = word.as_str();
            let arg = c.get(2).map(|m| m.as_str()).filter(|a| !a.is_empty());
            if RTF_SKIP[..26].contains(&word) {
                skip = true;
            } else if word == "uc" && arg.is_some() {
                uc = arg.and_then(|a| a.parse().ok()).unwrap_or(1);
            } else if word == "u" && arg.is_some() {
                if !skip {
                    let n: i64 = arg.and_then(|a| a.parse().ok()).unwrap_or(0);
                    let code = if n < 0 { n + 65536 } else { n };
                    out.push(
                        u32::try_from(code)
                            .ok()
                            .and_then(char::from_u32)
                            .unwrap_or('\u{fffd}'),
                    );
                }
                pending_skip = uc;
            } else if skip {
                continue;
            } else if matches!(word, "par" | "line" | "row" | "sect" | "page") {
                out.push('\n');
            } else if matches!(word, "tab" | "cell") {
                out.push('\t');
            }
        } else if let Some(text) = c.get(6) {
            let mut text = text.as_str();
            if pending_skip > 0 {
                let drop = (pending_skip as usize).min(text.chars().count());
                let at = text.char_indices().nth(drop).map_or(text.len(), |(i, _)| i);
                text = &text[at..];
                pending_skip -= drop as i64;
            }
            if !skip {
                out.push_str(&text.replace(['\r', '\n'], ""));
            }
        }
    }
    if !hexbuf.is_empty() && !skip {
        out.push_str(&decode(&hexbuf));
    }
    let out = sub(re(&GAPS, r"\n[\s\x1c-\x1f]*\n+"), &out, "\n\n");
    python_strip(&out).to_string()
}

/// `docs.read_rtf`.
pub fn read_rtf(raw: &[u8]) -> Read {
    let raw = &raw[..raw.len().min(MAX_TEXT * 8)];
    let src: String = raw.iter().map(|&b| char::from(b)).collect();
    Read {
        text: head(&rtf_to_text(&src), MAX_TEXT).to_string(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_decode_like_python() {
        assert_eq!(decode_bytes("привіт".as_bytes()), "привіт");
        assert_eq!(decode_bytes(b"\xef\xf0\xe8\x98"), "при\u{fffd}");
        assert_eq!(decode_as(b"\xc1", "Windows-1251").unwrap(), "Б");
        assert_eq!(decode_as(b"x", "no-such-codec"), None);
    }

    #[test]
    fn unescape_like_python() {
        assert_eq!(
            unescape("a&amp;b &lt;&#1092;&#x41;&notit; &copy &#150;"),
            "a&b <фA¬it; © –"
        );
    }

    #[test]
    fn html_text_and_title() {
        let (text, title) = html_to_text(
            "<html><head><title>T &amp; t</title><style>p{}</style></head>\
             <body><p>One</p><script>if (a<b) x()</script><table><tr><td>a<td>b</table></body></html>",
        );
        assert_eq!(title, "T & t");
        assert_eq!(text, "One\n\nab");
    }

    #[test]
    fn rtf_codepage_and_unicode() {
        let t = rtf_to_text(
            r"{\rtf1\ansi\ansicpg1251{\fonttbl{\f0 Arial;}}\f0 \'cf\'f0\'e8 \u1111?\par x}",
        );
        assert_eq!(t, "При ї\nx");
    }

    #[test]
    fn document_dates() {
        assert_eq!(
            iso("D:20210304101112+02'00'").as_deref(),
            Some("2021-03-04T10:11:12")
        );
        assert_eq!(iso("D:1975").as_deref(), None);
        assert_eq!(
            iso("2021-03-04T10:11:12.123456789").as_deref(),
            Some("2021-03-04T10:11:12")
        );
    }
}
