//! Signals in a file's name (`names.py`): a date in the name, the pattern of a numbered series, copy marks.

use std::sync::OnceLock;

use chrono::{NaiveDate, NaiveDateTime};
use fancy_regex::Regex as FancyRegex;
use regex::Regex;

fn filename_date_re() -> &'static FancyRegex {
    static RE: OnceLock<FancyRegex> = OnceLock::new();
    RE.get_or_init(|| {
        FancyRegex::new(concat!(
            r"(?<!\d)((?:19|20)\d{2})[-_.]?(0[1-9]|1[0-2])[-_.]?(0[1-9]|[12]\d|3[01])",
            r"(?:[ _T.-]{0,3}([01]\d|2[0-3])[-_.:h]?([0-5]\d)[-_.:m]?([0-5]\d)\d{0,3})?(?!\d)"
        ))
        .expect("filename date pattern")
    })
}

fn copy_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(\s*\(\d{1,3}\)|\s*[-—–]\s*(копія|копия|copy)(\s*\(\d{1,3}\))?)+$")
            .expect("copy suffix pattern")
    })
}

fn copy_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(copy of|копія|копия)\s+").expect("copy prefix pattern"))
}

/// A date found in a file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameDate {
    pub date: NaiveDateTime,
    /// The name had a time too; without it the date is at noon.
    pub has_time: bool,
    /// Where the date is in the name, in bytes.
    pub span: (usize, usize),
}

fn number(text: &str) -> Option<u32> {
    text.parse().ok()
}

/// `parse_filename_date`: 20240715_143022, 2024-07-15 14.30.22, IMG-20240715-WA0001 …
pub fn parse_filename_date(name: &str) -> Option<NameDate> {
    let caps = filename_date_re().captures(name).ok()??;
    let whole = caps.get(0)?;
    let get = |i: usize| caps.get(i).map(|m| m.as_str());
    let date =
        NaiveDate::from_ymd_opt(number(get(1)?)? as i32, number(get(2)?)?, number(get(3)?)?)?;
    let (time, has_time) = match get(4) {
        Some(h) => (
            date.and_hms_opt(number(h)?, number(get(5)?)?, number(get(6)?)?)?,
            true,
        ),
        None => (date.and_hms_opt(12, 0, 0)?, false),
    };
    Some(NameDate {
        date: time,
        has_time,
        span: (whole.start(), whole.end()),
    })
}

/// Python's `str.strip()`.
fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

/// `clean_stem`: «фото (1)», «Copy of фото», «фото — копия (2)» → «фото».
pub fn clean_stem(stem: &str) -> String {
    let s = copy_prefix_re().replace(stem, "");
    let s = copy_suffix_re().replace(&s, "");
    let s = py_strip(&s);
    if s.is_empty() {
        stem.to_string()
    } else {
        s.to_string()
    }
}

/// `series`: the pattern and number of a numbered name; 'IMG_2034' → ('IMG_#', 2034). A date in the name
/// is cut out of the pattern, otherwise every frame would be a series of its own.
pub fn series(stem: &str) -> Option<(String, u64)> {
    static DIGITS: OnceLock<Regex> = OnceLock::new();
    static LETTER: OnceLock<Regex> = OnceLock::new();
    let digits_re = DIGITS.get_or_init(|| Regex::new(r"\d+").expect("digits"));
    let letter_re = LETTER.get_or_init(|| Regex::new(r"[^\W\d_]").expect("letter"));
    let mut s = clean_stem(stem);
    if let Some(found) = parse_filename_date(&s) {
        let (a, b) = found.span;
        s = format!("{}{{дата}}{}", &s[..a], &s[b..]);
    }
    let m = digits_re.find_iter(&s).last()?;
    let digits = m.as_str();
    if digits.chars().count() > 6 {
        return None; // looks like an identifier, not a frame number
    }
    let value: u64 = digits.parse().ok()?;
    let before = s[..m.start()].chars().last().unwrap_or(' ');
    if digits.chars().count() == 4 && (1900..=2100).contains(&value) && " (.,".contains(before) {
        return None; // «витрати 2024» is a year, not a number
    }
    let pattern = format!("{}#{}", &s[..m.start()], &s[m.end()..]);
    if !letter_re.is_match(&pattern.replace("{дата}", "")) {
        return None;
    }
    Some((pattern, value))
}

/// `GENERIC_FOLDERS`: folders that say nothing about what is inside (only a very weak signal).
pub const GENERIC_FOLDERS: &[&str] = &[
    "dcim",
    "camera",
    "100andro",
    "100media",
    "download",
    "downloads",
    "завантаження",
    "загрузки",
    "new folder",
    "нова папка",
    "новая папка",
    "фото",
    "photos",
    "photo",
    "pictures",
    "зображення",
    "изображения",
    "images",
    "img",
    "desktop",
    "робочий стіл",
    "рабочий стол",
    "documents",
    "документи",
    "документы",
    "whatsapp images",
    "whatsapp",
    "telegram",
    "telegram images",
    "screenshots",
    "скріншоти",
    "скриншоты",
    "misc",
    "різне",
    "разное",
    "temp",
    "tmp",
    "backup",
    "copy",
    "копія",
    "media",
    "sent",
    "private",
    "мої документи",
    "мои документы",
    "users",
    "files",
    "файли",
];

/// `is_generic_folder`: DCIM, «Нова папка», 100CANON, 2019, C: …
pub fn is_generic_folder(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE
        .get_or_init(|| Regex::new(r"^(?:\d{3}[a-z_]*|\d{1,4}|[a-z]:?)$").expect("generic folder"));
    let n = py_strip(name).to_lowercase();
    GENERIC_FOLDERS.contains(&n.as_str()) || re.is_match(&n)
}

/// `words`: words for search, also split at CamelCase, underscores and between digits and letters.
pub fn words(text: &str) -> Vec<String> {
    static WORD: OnceLock<Regex> = OnceLock::new();
    static PART: OnceLock<FancyRegex> = OnceLock::new();
    let word = WORD.get_or_init(|| Regex::new(r"[\p{L}\p{N}]+").expect("word"));
    let part = PART.get_or_init(|| {
        FancyRegex::new(r"[A-ZА-ЯІЇЄҐ]?[a-zа-яіїєґ']+|[A-ZА-ЯІЇЄҐ]+(?![a-zа-яіїєґ])|\d+")
            .expect("word part")
    });
    let mut out = Vec::new();
    for w in word.find_iter(text) {
        let parts: Vec<String> = part
            .find_iter(w.as_str())
            .filter_map(Result::ok)
            .map(|m| m.as_str().to_string())
            .collect();
        if parts.is_empty() {
            out.push(w.as_str().to_string());
        } else {
            out.extend(parts);
        }
    }
    out
}

/// `os.path.splitext(name)[1]`: the extension with its dot; leading dots are not an extension.
pub fn splitext_ext(name: &str) -> &str {
    let sep = name.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let Some(dot) = name.rfind('.') else {
        return "";
    };
    if dot < sep {
        return "";
    }
    if name[sep..dot].chars().any(|c| c != '.') {
        &name[dot..]
    } else {
        ""
    }
}

/// `Path(name).stem` (Python 3.13): the name without its last suffix.
pub fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 && i < name.len() - 1 => &name[..i],
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_split_like_python() {
        assert_eq!(
            words("IMG_2034 ФотоЗВідпустки"),
            ["IMG", "2034", "Фото", "З", "Відпустки"]
        );
        assert_eq!(words("PDFReport2024"), ["PDF", "Report", "2024"]);
        assert!(is_generic_folder(" DCIM "));
        assert!(
            is_generic_folder("100CANON")
                && is_generic_folder("c:")
                && !is_generic_folder("Відпустка")
        );
    }

    #[test]
    fn python_examples() {
        // tests/test_core.py test_names
        assert_eq!(series("IMG_2034"), Some(("IMG_#".into(), 2034)));
        assert_eq!(series("картинка 10"), Some(("картинка #".into(), 10)));
        assert_eq!(series("витрати 2024"), None);
        assert_eq!(series("IMG_20240715_143022"), None);
        let d = parse_filename_date("Screenshot_2023-04-15-18-30-00").unwrap();
        assert_eq!(d.date.format("%H").to_string(), "18");
    }

    #[test]
    fn extensions() {
        assert_eq!(splitext_ext("a.JPG"), ".JPG");
        assert_eq!(splitext_ext(".bashrc"), "");
        assert_eq!(splitext_ext("a."), ".");
        assert_eq!(splitext_ext("a.tar.gz"), ".gz");
        assert_eq!(stem("a.tar.gz"), "a.tar");
        assert_eq!(stem(".bashrc"), ".bashrc");
    }
}
