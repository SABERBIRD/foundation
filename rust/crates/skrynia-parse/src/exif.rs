//! EXIF, read the way the Python reader reads it with Pillow (`images.read_exif`): the shooting time, the
//! camera, the program, GPS, the orientation and how many tags there are.
//!
//! A small TIFF directory reader of our own, so that every value is converted as Pillow converts it
//! (texts as Latin-1, rationals as fractions, a zero denominator as "not a number").

use chrono::NaiveDateTime;
use skrynia_import::dates::exif_dt;
use skrynia_labels::tree::python_strip;

/// One directory entry: its type, count and raw value bytes, in the file's byte order.
#[derive(Debug, Clone)]
struct Entry {
    kind: u16,
    count: u32,
    data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
struct Ifd {
    entries: Vec<(u16, Entry)>,
}

impl Ifd {
    fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.iter().find(|(t, _)| *t == tag).map(|(_, e)| e)
    }
}

struct Tiff<'a> {
    buf: &'a [u8],
    le: bool,
}

/// Bytes per value of each TIFF type, as Pillow knows them.
fn type_size(kind: u16) -> Option<usize> {
    Some(match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        16..=18 => 8,
        _ => return None,
    })
}

impl<'a> Tiff<'a> {
    fn new(buf: &'a [u8]) -> Option<Self> {
        let le = match buf.get(..4)? {
            b"II*\0" => true,
            b"MM\0*" => false,
            _ => return None,
        };
        Some(Self { buf, le })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.buf.get(at..at + 2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.buf.get(at..at + 4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    fn first(&self) -> Option<usize> {
        self.u32(4).map(|v| v as usize)
    }

    /// The entries of the directory at `at`. Entries of an unknown type, or whose value lies outside the
    /// data, are skipped, as Pillow skips them.
    fn ifd(&self, at: usize) -> Option<Ifd> {
        let n = self.u16(at)? as usize;
        let mut entries = Vec::with_capacity(n);
        for i in 0..n {
            let e = at + 2 + i * 12;
            let (Some(tag), Some(kind), Some(count)) =
                (self.u16(e), self.u16(e + 2), self.u32(e + 4))
            else {
                break;
            };
            let Some(size) = type_size(kind) else {
                continue;
            };
            let total = size.saturating_mul(count as usize);
            let data = if total <= 4 {
                self.buf.get(e + 8..e + 8 + total).map(<[u8]>::to_vec)
            } else {
                self.u32(e + 8)
                    .and_then(|off| {
                        self.buf
                            .get(off as usize..(off as usize).checked_add(total)?)
                    })
                    .map(<[u8]>::to_vec)
            };
            let Some(data) = data else {
                continue;
            };
            entries.push((tag, Entry { kind, count, data }));
        }
        Some(Ifd { entries })
    }

    fn text(&self, e: &Entry) -> Option<String> {
        if e.kind != 2 {
            return None;
        }
        let mut data = e.data.as_slice();
        if let Some(stripped) = data.strip_suffix(b"\0") {
            data = stripped;
        }
        Some(data.iter().map(|&b| b as char).collect())
    }

    fn short(&self, e: &Entry) -> Option<u32> {
        match e.kind {
            3 => {
                let b: [u8; 2] = e.data.get(..2)?.try_into().ok()?;
                Some(u32::from(if self.le {
                    u16::from_le_bytes(b)
                } else {
                    u16::from_be_bytes(b)
                }))
            }
            4 | 13 => {
                let b: [u8; 4] = e.data.get(..4)?.try_into().ok()?;
                Some(if self.le {
                    u32::from_le_bytes(b)
                } else {
                    u32::from_be_bytes(b)
                })
            }
            1 => e.data.first().map(|&v| u32::from(v)),
            _ => None,
        }
    }

    /// Rationals as Pillow's `float(IFDRational)`: numerator over denominator, "not a number" for 0.
    fn rationals(&self, e: &Entry) -> Option<Vec<f64>> {
        if e.kind != 5 && e.kind != 10 {
            return None;
        }
        Some(
            e.data
                .chunks_exact(8)
                .take(e.count as usize)
                .map(|c| {
                    let get = |b: &[u8]| -> u32 {
                        let a: [u8; 4] = b.try_into().unwrap_or([0; 4]);
                        if self.le {
                            u32::from_le_bytes(a)
                        } else {
                            u32::from_be_bytes(a)
                        }
                    };
                    let (n, d) = (get(&c[..4]), get(&c[4..]));
                    if e.kind == 10 {
                        let (n, d) = (n as i32, d as i32);
                        if d == 0 {
                            f64::NAN
                        } else {
                            f64::from(n) / f64::from(d)
                        }
                    } else if d == 0 {
                        f64::NAN
                    } else {
                        f64::from(n) / f64::from(d)
                    }
                })
                .collect(),
        )
    }
}

/// What the reader takes from EXIF.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exif {
    pub taken: Option<NaiveDateTime>,
    /// `DateTimeOriginal` when that tag has a value, else `DateTime` (as the Python reader names it).
    pub taken_tag: Option<&'static str>,
    pub subsec: Option<String>,
    pub camera: Option<String>,
    pub software: Option<String>,
    pub gps: Option<(f64, f64)>,
    /// Tags in the first directory and the EXIF directory together.
    pub tags: Option<usize>,
    pub orientation: u32,
    /// How the picture was taken (exposure, aperture, ISO, lens …), by the names in [`SHOT`].
    pub shot: Vec<(&'static str, ShotValue)>,
}

/// One camera setting: a number (seconds, f-number, millimetres, ISO) or a name (lens, mode).
#[derive(Debug, Clone, PartialEq)]
pub enum ShotValue {
    Number(f64),
    Name(String),
}

/// How a setting is stored in EXIF and what it becomes.
#[derive(Clone, Copy)]
enum Read {
    /// A positive rational or integer, kept as a number.
    Number,
    /// Any value kept as its text (a mode, a lens name).
    Name,
    /// The lowest bit of a flag (flash fired or not).
    Bit,
}

/// The camera settings the archive reads, each with its EXIF tag (all in the EXIF directory). Every one
/// becomes a graph of its own by its type (number or name), with no further list.
pub const SHOT: [(&str, u16); 11] = [
    ("exposure", 33434),
    ("aperture", 33437),
    ("iso", 34855),
    ("focal", 37386),
    ("focal35", 41989),
    ("white_balance", 41987),
    ("flash", 37385),
    ("lens", 42036),
    ("exposure_program", 34850),
    ("metering", 37383),
    ("exposure_bias", 37380),
];

fn read_kind(name: &str) -> Read {
    match name {
        "exposure" | "aperture" | "iso" | "focal" | "focal35" => Read::Number,
        "flash" => Read::Bit,
        _ => Read::Name,
    }
}

const EXIF_IFD: u16 = 0x8769;
const GPS_IFD: u16 = 0x8825;

fn round6(x: f64) -> f64 {
    format!("{x:.6}").parse().unwrap_or(x)
}

/// `images._gps`.
fn gps(t: &Tiff, ifd: &Ifd) -> Option<(f64, f64)> {
    let lat = t.rationals(ifd.get(2)?)?;
    let lon = t.rationals(ifd.get(4)?)?;
    if lat.is_empty() || lon.is_empty() {
        return None;
    }
    let deg = |x: &[f64]| -> Option<f64> {
        if x.len() != 3 {
            return None;
        }
        Some(x[0] + x[1] / 60.0 + x[2] / 3600.0)
    };
    let (mut la, mut lo) = (deg(&lat)?, deg(&lon)?);
    let refs = |tag: u16, default: &str| -> String {
        ifd.get(tag)
            .and_then(|e| t.text(e))
            .unwrap_or_else(|| default.into())
            .to_uppercase()
    };
    if refs(1, "N").starts_with('S') {
        la = -la;
    }
    if refs(3, "E").starts_with('W') {
        lo = -lo;
    }
    if la.abs() < 1e-6 && lo.abs() < 1e-6 {
        return None;
    }
    if !((-90.0..=90.0).contains(&la) && (-180.0..=180.0).contains(&lo)) {
        return None;
    }
    Some((round6(la), round6(lo)))
}

fn clean(text: Option<String>) -> String {
    text.map(|s| python_strip(&s).trim_matches('\0').to_string())
        .unwrap_or_default()
}

/// Read the EXIF of a TIFF structure (the bytes after `Exif\0\0`, an `eXIf` chunk, or a TIFF file).
pub fn read(buf: &[u8]) -> Exif {
    let mut out = Exif {
        orientation: 1,
        ..Default::default()
    };
    let Some(t) = Tiff::new(buf) else {
        return out;
    };
    let Some(ifd0) = t.first().and_then(|at| t.ifd(at)) else {
        return out;
    };
    if ifd0.entries.is_empty() {
        return out;
    }
    let sub = ifd0
        .get(EXIF_IFD)
        .and_then(|e| t.short(e))
        .and_then(|at| t.ifd(at as usize))
        .unwrap_or_default();
    let text_of = |ifd: &Ifd, tag: u16| ifd.get(tag).and_then(|e| t.text(e));
    let original = text_of(&sub, 36867);
    let taken = original
        .as_deref()
        .and_then(exif_dt)
        .or_else(|| text_of(&sub, 36868).as_deref().and_then(exif_dt))
        .or_else(|| text_of(&ifd0, 306).as_deref().and_then(exif_dt));
    if let Some(taken) = taken {
        out.taken = Some(taken);
        out.taken_tag = Some(if original.as_deref().is_some_and(|s| !s.is_empty()) {
            "DateTimeOriginal"
        } else {
            "DateTime"
        });
        let ss = clean(text_of(&sub, 37521));
        // Python's str.isdigit: the digits and, in Latin-1, the superscripts ¹ ² ³
        if !ss.is_empty()
            && ss
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        {
            out.subsec = Some(ss);
        }
    }
    let make = clean(text_of(&ifd0, 271));
    let model = clean(text_of(&ifd0, 272));
    if !model.is_empty() {
        let first = make.split_whitespace().next().unwrap_or("").to_lowercase();
        out.camera = Some(
            if make.is_empty() || model.to_lowercase().starts_with(&first) {
                model
            } else {
                format!("{make} {model}")
            },
        );
    } else if !make.is_empty() {
        out.camera = Some(make);
    }
    let sw = clean(text_of(&ifd0, 305));
    if !sw.is_empty() {
        out.software = Some(sw);
    }
    if let Some(g) = ifd0
        .get(GPS_IFD)
        .and_then(|e| t.short(e))
        .and_then(|at| t.ifd(at as usize))
        .filter(|g| !g.entries.is_empty())
    {
        out.gps = gps(&t, &g);
    }
    for (name, tag) in SHOT {
        let Some(e) = sub.get(tag) else { continue };
        let value = match read_kind(name) {
            Read::Number => t
                .rationals(e)
                .and_then(|v| v.first().copied())
                .or_else(|| t.short(e).map(f64::from))
                .filter(|x| x.is_finite() && *x > 0.0)
                .map(ShotValue::Number),
            Read::Bit => t
                .short(e)
                .map(|v| ShotValue::Name(if v & 1 == 1 { "так" } else { "ні" }.into())),
            Read::Name => t
                .text(e)
                .map(|s| clean(Some(s)))
                .filter(|s| !s.is_empty())
                .or_else(|| t.short(e).map(|v| v.to_string()))
                .or_else(|| {
                    t.rationals(e)
                        .and_then(|v| v.first().copied())
                        .filter(|x| x.is_finite())
                        .map(|x| format!("{}", (x * 100.0).round() / 100.0))
                })
                .map(ShotValue::Name),
        };
        if let Some(v) = value {
            out.shot.push((name, v));
        }
    }
    out.tags = Some(ifd0.entries.len() + sub.entries.len());
    out.orientation = ifd0.get(0x0112).and_then(|e| t.short(e)).unwrap_or(1);
    out
}

/// The EXIF block of a JPEG: the first APP1 segment that starts with `Exif\0\0`.
pub fn from_jpeg(data: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    if data.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    while at + 4 <= data.len() {
        if data[at] != 0xFF {
            return None;
        }
        let marker = data[at + 1];
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([data[at + 2], data[at + 3]]));
        let body = data.get(at + 4..at + 2 + len)?;
        if marker == 0xE1 && body.starts_with(b"Exif\0\0") {
            return Some(&body[6..]);
        }
        at += 2 + len;
    }
    None
}

/// The `EXIF` chunk of a WebP file.
pub fn from_webp(data: &[u8]) -> Option<&[u8]> {
    if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WEBP" {
        return None;
    }
    let mut at = 12;
    while at + 8 <= data.len() {
        let id = &data[at..at + 4];
        let len = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let body = data.get(at + 8..at + 8 + len)?;
        if id == b"EXIF" {
            return Some(body.strip_prefix(b"Exif\0\0").unwrap_or(body));
        }
        at += 8 + len + (len & 1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiff(entries: &[(u16, u16, u32, Vec<u8>)]) -> Vec<u8> {
        // little-endian, one directory right after the header, values after it
        let mut out = b"II*\0".to_vec();
        out.extend(8u32.to_le_bytes());
        let mut values: Vec<u8> = Vec::new();
        let data_at = 8 + 2 + entries.len() * 12 + 4;
        out.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, data) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            if data.len() <= 4 {
                let mut v = data.clone();
                v.resize(4, 0);
                out.extend(v);
            } else {
                out.extend(((data_at + values.len()) as u32).to_le_bytes());
                values.extend(data);
            }
        }
        out.extend(0u32.to_le_bytes());
        out.extend(values);
        out
    }

    #[test]
    fn camera_and_date() {
        let buf = tiff(&[
            (271, 2, 6, b"Canon\0".to_vec()),
            (272, 2, 10, b"Canon EOS\0".to_vec()),
            (306, 2, 20, b"2024:05:06 07:08:09\0".to_vec()),
            (0x0112, 3, 1, 6u16.to_le_bytes().to_vec()),
        ]);
        let e = read(&buf);
        assert_eq!(e.camera.as_deref(), Some("Canon EOS"));
        assert_eq!(e.taken_tag, Some("DateTime"));
        assert_eq!(e.taken.unwrap().to_string(), "2024-05-06 07:08:09");
        assert_eq!(e.orientation, 6);
        assert_eq!(e.tags, Some(4));
    }

    /// A TIFF with the first directory and the EXIF directory it points to.
    fn tiff_with_sub(
        first: &[(u16, u16, u32, Vec<u8>)],
        sub: &[(u16, u16, u32, Vec<u8>)],
    ) -> Vec<u8> {
        fn dir(out: &mut Vec<u8>, at: usize, entries: &[(u16, u16, u32, Vec<u8>)]) {
            let data_at = at + 2 + entries.len() * 12 + 4;
            let mut values: Vec<u8> = Vec::new();
            out.extend((entries.len() as u16).to_le_bytes());
            for (tag, kind, count, data) in entries {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(count.to_le_bytes());
                if data.len() <= 4 {
                    let mut v = data.clone();
                    v.resize(4, 0);
                    out.extend(v);
                } else {
                    out.extend(((data_at + values.len()) as u32).to_le_bytes());
                    values.extend(data);
                }
            }
            out.extend(0u32.to_le_bytes());
            out.extend(values);
        }
        let mut out = b"II*\0".to_vec();
        out.extend(8u32.to_le_bytes());
        let mut first = first.to_vec();
        // the pointer's value is filled once the first directory's length is known
        first.push((EXIF_IFD, 4, 1, 0u32.to_le_bytes().to_vec()));
        let mut probe = Vec::new();
        dir(&mut probe, 8, &first);
        let sub_at = 8 + probe.len();
        first.last_mut().unwrap().3 = (sub_at as u32).to_le_bytes().to_vec();
        dir(&mut out, 8, &first);
        dir(&mut out, sub_at, sub);
        out
    }

    fn rational(n: u32, d: u32) -> Vec<u8> {
        let mut v = n.to_le_bytes().to_vec();
        v.extend(d.to_le_bytes());
        v
    }

    #[test]
    fn camera_settings() {
        let buf = tiff_with_sub(
            &[(272, 2, 5, b"X100\0".to_vec())],
            &[
                (33434, 5, 1, rational(1, 250)),
                (33437, 5, 1, rational(28, 10)),
                (34855, 3, 1, 400u16.to_le_bytes().to_vec()),
                (41987, 3, 1, 1u16.to_le_bytes().to_vec()),
                (37385, 3, 1, 0x19u16.to_le_bytes().to_vec()),
                (42036, 2, 9, b"XF23mmF2\0".to_vec()),
            ],
        );
        let e = read(&buf);
        assert_eq!(e.camera.as_deref(), Some("X100"));
        let get = |k: &str| e.shot.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone());
        assert_eq!(get("exposure"), Some(ShotValue::Number(0.004)));
        assert_eq!(get("aperture"), Some(ShotValue::Number(2.8)));
        assert_eq!(get("iso"), Some(ShotValue::Number(400.0)));
        assert_eq!(get("white_balance"), Some(ShotValue::Name("1".into())));
        assert_eq!(get("flash"), Some(ShotValue::Name("так".into())));
        assert_eq!(get("lens"), Some(ShotValue::Name("XF23mmF2".into())));
        assert_eq!(get("focal"), None);
    }
}
