//! The real type of a file by its content (its signature), not only by its extension (`sniff.py`).

use std::fs::File;
use std::io::Read;
use std::path::Path;

const SIGNATURES: &[(&[u8], &str)] = &[
    (b"\xff\xd8\xff", "jpeg"),
    (b"\x89PNG\r\n\x1a\n", "png"),
    (b"GIF87a", "gif"),
    (b"GIF89a", "gif"),
    (b"BM", "bmp"),
    (b"II*\x00", "tiff"),
    (b"MM\x00*", "tiff"),
    (b"%PDF", "pdf"),
    (b"{\\rtf", "rtf"),
    (b"8BPS", "psd"),
    (b"7z\xbc\xaf\x27\x1c", "7z"),
    (b"Rar!", "rar"),
    (b"\x1f\x8b", "gzip"),
    (b"MZ", "exe"),
    (b"SQLite format 3\x00", "sqlite"),
    (b"OggS", "ogg"),
    (b"fLaC", "flac"),
    (b"ID3", "mp3"),
    (b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "ole"), // old DOC/XLS/PPT
];

fn ftyp_brand(brand: &[u8]) -> &'static str {
    match brand {
        b"heic" | b"heix" | b"mif1" | b"msf1" | b"heim" | b"heis" => "heic",
        b"avif" => "avif",
        b"qt  " => "mov",
        b"M4A " | b"M4B " => "m4a",
        b"3gp4" | b"3gp5" | b"3g2a" => "3gp",
        _ => "mp4",
    }
}

/// `kind_of`: image, document, video, audio, archive or other.
pub fn kind_of(sniffed: &str) -> &'static str {
    match sniffed {
        "jpeg" | "png" | "gif" | "bmp" | "tiff" | "webp" | "heic" | "avif" | "psd" => "image",
        "pdf" | "rtf" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "text" | "html"
        | "eml" | "ole" => "document",
        "mp4" | "mov" | "3gp" | "mkv" | "avi" | "webm" => "video",
        "mp3" | "m4a" | "ogg" | "wav" | "flac" => "audio",
        "zip" | "7z" | "rar" | "gzip" => "archive",
        _ => "other",
    }
}

const HTML_EXT: &[&str] = &[".html", ".htm", ".xhtml"];

fn zip_kind(path: &Path) -> &'static str {
    let Ok(file) = File::open(path) else {
        return "zip";
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return "zip";
    };
    let names: std::collections::HashSet<String> =
        archive.file_names().map(str::to_string).collect();
    if names.contains("mimetype") {
        if let Ok(mut entry) = archive.by_name("mimetype") {
            let mut raw = Vec::new();
            if entry.read_to_end(&mut raw).is_ok() {
                let text: String = raw
                    .iter()
                    .filter(|b| b.is_ascii())
                    .map(|&b| b as char)
                    .collect();
                let mt = text.trim_matches(|c: char| {
                    c.is_ascii_whitespace() || ('\x1c'..='\x1f').contains(&c)
                });
                if mt.ends_with("opendocument.text") {
                    return "odt";
                }
                if mt.ends_with("opendocument.spreadsheet") {
                    return "ods";
                }
                if mt.ends_with("opendocument.presentation") {
                    return "odp";
                }
            }
        }
    }
    if names.contains("word/document.xml") {
        return "docx";
    }
    if names.contains("xl/workbook.xml") {
        return "xlsx";
    }
    if names.contains("ppt/presentation.xml") {
        return "pptx";
    }
    "zip"
}

fn looks_text(head: &[u8]) -> bool {
    if head.is_empty() {
        return true;
    }
    if head.starts_with(b"\xef\xbb\xbf")
        || head.starts_with(b"\xff\xfe")
        || head.starts_with(b"\xfe\xff")
    {
        return true;
    }
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => return true,
        // a multibyte letter cut at the end of the 4 KB read
        Err(e) if e.valid_up_to() + 4 > head.len() => return true,
        Err(_) => {}
    }
    // cp1251 has one undefined byte
    !head.contains(&0x98)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// `sniff`: a short type (jpeg, pdf, docx, mp4, text, eml …) or `unknown`.
pub fn sniff(path: &Path, ext: &str) -> String {
    let mut head = Vec::with_capacity(4096);
    match File::open(path) {
        Ok(f) => {
            if f.take(4096).read_to_end(&mut head).is_err() {
                return "unknown".into();
            }
        }
        Err(_) => return "unknown".into(),
    }
    for (sig, typ) in SIGNATURES {
        if head.starts_with(sig) {
            return (*typ).into();
        }
    }
    if head.starts_with(b"RIFF") && head.len() >= 12 {
        let sub = &head[8..12];
        return match sub {
            b"WEBP" => "webp",
            b"AVI " => "avi",
            b"WAVE" => "wav",
            b"CDR " => "cdr",
            _ if sub.starts_with(b"CDR") => "cdr",
            _ => "riff",
        }
        .into();
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        let end = head.len().min(12);
        return ftyp_brand(&head[8..end]).into();
    }
    if head.starts_with(b"PK\x03\x04") {
        return zip_kind(path).into();
    }
    if head.starts_with(b"\x1aE\xdf\xa3") {
        return if ext == ".webm" { "webm" } else { "mkv" }.into();
    }
    if looks_text(&head) {
        let low: Vec<u8> = head[..head.len().min(2048)].to_ascii_lowercase();
        if HTML_EXT.contains(&ext) || contains(&low, b"<html") || contains(&low, b"<!doctype html")
        {
            return "html".into();
        }
        let mail_start = [
            &b"from:"[..],
            b"received:",
            b"return-path:",
            b"delivered-to:",
            b"mime-version:",
            b"date:",
            b"message-id:",
            b"to:",
        ];
        if ext == ".eml"
            || (contains(&low, b"\nsubject:") && mail_start.iter().any(|s| low.starts_with(s)))
        {
            return "eml".into();
        }
        return "text".into();
    }
    "unknown".into()
}
