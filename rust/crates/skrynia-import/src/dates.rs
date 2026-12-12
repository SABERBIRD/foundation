//! The date a new file is filed under in «Оригінали/РРРР/ММ» (`importer.storage_date`): the EXIF date of a
//! photo, a date in the file name, the creation date of a video, else the time the file was last changed.
//! Once imported, a file never moves.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use regex::Regex;

use crate::names;
use crate::pytime;

/// Where the storage date came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateSource {
    Exif,
    Filename,
    Video,
    Mtime,
}

impl DateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exif => "exif",
            Self::Filename => "filename",
            Self::Video => "video",
            Self::Mtime => "mtime",
        }
    }
}

/// One `strptime` format of `images._exif_dt`, as the regular expression Python builds for it.
struct Format {
    /// Length of the format string: Python reads at most two characters more than this.
    len: usize,
    re: Regex,
    has_time: bool,
    has_seconds: bool,
}

fn formats() -> &'static [Format] {
    static F: OnceLock<Vec<Format>> = OnceLock::new();
    F.get_or_init(|| {
        // the patterns `_strptime` uses for %Y %m %d %H %M %S; a space in the format is \s+
        let y = r"(\d\d\d\d)";
        let m = r"(1[0-2]|0[1-9]|[1-9])";
        let d = r"(3[01]|[12]\d|0[1-9]|[1-9]| [1-9])";
        let hh = r"(2[0-3]|[0-1]\d|\d)";
        let mm = r"([0-5]\d|\d)";
        let ss = r"(6[0-1]|[0-5]\d|\d)";
        let make = |fmt: &str, pattern: String, has_time, has_seconds| Format {
            len: fmt.chars().count(),
            re: Regex::new(&format!("^(?i:{pattern})")).expect("strptime pattern"),
            has_time,
            has_seconds,
        };
        vec![
            make(
                "%Y:%m:%d %H:%M:%S",
                format!(r"{y}:{m}:{d}\s+{hh}:{mm}:{ss}"),
                true,
                true,
            ),
            make(
                "%Y-%m-%d %H:%M:%S",
                format!(r"{y}-{m}-{d}\s+{hh}:{mm}:{ss}"),
                true,
                true,
            ),
            make(
                "%Y:%m:%d %H:%M",
                format!(r"{y}:{m}:{d}\s+{hh}:{mm}"),
                true,
                false,
            ),
            make("%Y:%m:%d", format!(r"{y}:{m}:{d}"), false, false),
        ]
    })
}

fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn strptime(text: &str, f: &Format) -> Option<NaiveDateTime> {
    let caps = f.re.captures(text)?;
    if caps.get(0)?.end() != text.len() {
        return None; // "unconverted data remains"
    }
    let n = |i: usize| -> Option<u32> { caps.get(i)?.as_str().trim().parse().ok() };
    let date = NaiveDate::from_ymd_opt(n(1)? as i32, n(2)?, n(3)?)?;
    if !f.has_time {
        return date.and_hms_opt(0, 0, 0);
    }
    let seconds = if f.has_seconds { n(6)? } else { 0 };
    date.and_hms_opt(n(4)?, n(5)?, seconds)
}

/// `images._exif_dt`: an EXIF date text to a time, or nothing when it is empty, unreadable or outside
/// 1980–2100.
pub fn exif_dt(raw: &str) -> Option<NaiveDateTime> {
    let s = py_strip(raw).replace('\0', "");
    if s.is_empty() {
        return None;
    }
    for f in formats() {
        let cut: String = s.chars().take(f.len + 2).collect();
        if let Some(d) = strptime(py_strip(&cut), f) {
            if !(1980..=2100).contains(&d.year()) {
                return None;
            }
            return Some(d);
        }
    }
    None
}

fn ascii_field(exif: &exif::Exif, tag: exif::Tag) -> Option<String> {
    let field = exif.get_field(tag, exif::In::PRIMARY)?;
    match &field.value {
        exif::Value::Ascii(parts) => parts
            .first()
            .map(|p| p.iter().map(|&b| b as char).collect::<String>()),
        _ => None,
    }
}

/// `images.quick_taken`: only the EXIF date, for filing the file on import.
pub fn quick_taken(path: &Path) -> Option<NaiveDateTime> {
    let file = File::open(path).ok()?;
    let exif = exif::Reader::new()
        .read_from_container(&mut BufReader::new(file))
        .ok()?;
    [
        exif::Tag::DateTimeOriginal,
        exif::Tag::DateTimeDigitized,
        exif::Tag::DateTime,
    ]
    .into_iter()
    .find_map(|tag| ascii_field(&exif, tag).as_deref().and_then(exif_dt))
}

/// A video with a creation date the Python code cannot represent: its import fails like there.
#[derive(Debug)]
pub struct DateOutOfRange;

pub(crate) fn read_exact_or_none<R: Read>(f: &mut R, n: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0; n];
    f.read_exact(&mut buf).ok()?;
    Some(buf)
}

pub(crate) fn atoms(f: &mut File, start: u64, end: u64) -> Vec<([u8; 4], u64, u64)> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        if f.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let Some(hdr) = read_exact_or_none(f, 8) else {
            break;
        };
        let mut size = u64::from(u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]));
        let typ = [hdr[4], hdr[5], hdr[6], hdr[7]];
        let mut hsize = 8;
        if size == 1 {
            let Some(big) = read_exact_or_none(f, 8) else {
                break;
            };
            size = u64::from_be_bytes(big.try_into().expect("8 bytes"));
            hsize = 16;
        } else if size == 0 {
            size = end - pos;
        }
        if size < hsize {
            break;
        }
        out.push((typ, pos + hsize, pos.saturating_add(size)));
        pos = pos.saturating_add(size);
    }
    out
}

/// `media.mp4_meta`: the creation time (local) and the length in seconds, from the `mvhd` atom.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Mp4Meta {
    pub created: Option<NaiveDateTime>,
    /// Python's `round(duration / scale, 1)`.
    pub duration: Option<f64>,
}

/// `media.mp4_meta`.
pub fn mp4_meta(path: &Path) -> Mp4Meta {
    let mut out = Mp4Meta::default();
    let Ok(mut f) = File::open(path) else {
        return out;
    };
    let Ok(end) = f.seek(SeekFrom::End(0)) else {
        return out;
    };
    for (typ, body, stop) in atoms(&mut f, 0, end) {
        if &typ != b"moov" {
            continue;
        }
        for (t2, b2, _) in atoms(&mut f, body, stop) {
            if &t2 != b"mvhd" {
                continue;
            }
            if f.seek(SeekFrom::Start(b2)).is_err() {
                return out;
            }
            let Some(version) = read_exact_or_none(&mut f, 1) else {
                return out;
            };
            if read_exact_or_none(&mut f, 3).is_none() {
                return out;
            }
            let (created, scale, dur) = if version[0] == 1 {
                let Some(raw) = read_exact_or_none(&mut f, 28) else {
                    return out;
                };
                let q = |i: usize| u64::from_be_bytes(raw[i..i + 8].try_into().expect("8 bytes"));
                (
                    q(0),
                    u64::from(u32::from_be_bytes(raw[16..20].try_into().expect("4 bytes"))),
                    q(20),
                )
            } else {
                let Some(raw) = read_exact_or_none(&mut f, 16) else {
                    return out;
                };
                let d = |i: usize| {
                    u64::from(u32::from_be_bytes(
                        raw[i..i + 4].try_into().expect("4 bytes"),
                    ))
                };
                (d(0), d(8), d(12))
            };
            if created > 0 {
                let epoch = Utc
                    .with_ymd_and_hms(1904, 1, 1, 0, 0, 0)
                    .single()
                    .expect("1904");
                let d = i64::try_from(created)
                    .ok()
                    .and_then(Duration::try_seconds)
                    .and_then(|s| epoch.checked_add_signed(s));
                if let Some(d) = d.filter(|d| (1990..=2100).contains(&d.year())) {
                    out.created = Some(d.with_timezone(&Local).naive_local());
                }
            }
            if scale != 0 {
                let secs = dur as f64 / scale as f64;
                out.duration = Some(format!("{secs:.1}").parse().unwrap_or(secs));
            }
            return out;
        }
    }
    out
}

/// `media.mp4_meta(...)["created"]`: the creation time of an MP4/MOV/3GP from its `mvhd` atom, in local
/// time.
pub fn mp4_created(path: &Path) -> Result<Option<NaiveDateTime>, DateOutOfRange> {
    let Ok(mut f) = File::open(path) else {
        return Ok(None);
    };
    let Ok(end) = f.seek(SeekFrom::End(0)) else {
        return Ok(None);
    };
    for (typ, body, stop) in atoms(&mut f, 0, end) {
        if &typ != b"moov" {
            continue;
        }
        for (t2, b2, _) in atoms(&mut f, body, stop) {
            if &t2 != b"mvhd" {
                continue;
            }
            if f.seek(SeekFrom::Start(b2)).is_err() {
                return Ok(None);
            }
            let Some(version) = read_exact_or_none(&mut f, 1) else {
                return Ok(None);
            };
            if read_exact_or_none(&mut f, 3).is_none() {
                return Ok(None);
            }
            let created = if version[0] == 1 {
                let Some(raw) = read_exact_or_none(&mut f, 28) else {
                    return Ok(None);
                };
                u64::from_be_bytes(raw[..8].try_into().expect("8 bytes"))
            } else {
                let Some(raw) = read_exact_or_none(&mut f, 16) else {
                    return Ok(None);
                };
                u64::from(u32::from_be_bytes(raw[..4].try_into().expect("4 bytes")))
            };
            if created == 0 {
                return Ok(None);
            }
            let epoch = Utc
                .with_ymd_and_hms(1904, 1, 1, 0, 0, 0)
                .single()
                .expect("1904");
            // Python's datetime ends at the year 9999; a later date stops the file's import there
            let seconds = i64::try_from(created).map_err(|_| DateOutOfRange)?;
            let d = Duration::try_seconds(seconds)
                .and_then(|s| epoch.checked_add_signed(s))
                .filter(|d| d.year() <= 9999)
                .ok_or(DateOutOfRange)?;
            if !(1990..=2100).contains(&d.year()) {
                return Ok(None);
            }
            return Ok(Some(d.with_timezone(&Local).naive_local()));
        }
    }
    Ok(None)
}

/// `storage_date`: the date a new file is filed under and where it came from. `name` is the file's own
/// name (its extension decides which readers are tried); `path` is where its bytes are.
pub fn storage_date(
    path: &Path,
    name: &str,
    ext: &str,
    mtime: f64,
) -> Result<(NaiveDateTime, DateSource), DateOutOfRange> {
    if matches!(ext, ".jpg" | ".jpeg" | ".tif" | ".tiff" | ".webp" | ".png") {
        if let Some(d) = quick_taken(path) {
            return Ok((d, DateSource::Exif));
        }
    }
    if let Some(found) = names::parse_filename_date(names::stem(name)) {
        return Ok((found.date, DateSource::Filename));
    }
    if matches!(ext, ".mp4" | ".mov" | ".3gp" | ".m4v") {
        if let Some(d) = mp4_created(path)? {
            return Ok((d, DateSource::Video));
        }
    }
    let d = pytime::from_timestamp(mtime).ok_or(DateOutOfRange)?;
    Ok((d, DateSource::Mtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exif_text_forms() {
        let d = exif_dt("2019:08:10 14:00:00").unwrap();
        assert_eq!(d.to_string(), "2019-08-10 14:00:00");
        assert_eq!(
            exif_dt("2019:08:10 14:00").unwrap().to_string(),
            "2019-08-10 14:00:00"
        );
        assert_eq!(
            exif_dt("2019:08:10").unwrap().to_string(),
            "2019-08-10 00:00:00"
        );
        assert_eq!(exif_dt("0000:00:00 00:00:00"), None);
        assert_eq!(exif_dt("1970:01:01 00:00:00"), None);
        assert_eq!(exif_dt("    "), None);
    }
}
