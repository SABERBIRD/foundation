//! What is inside a video container, read from its atoms without decoding anything: which codecs its video
//! and sound tracks use, and so whether the interface can play it as it is.
//!
//! The user's requirement of 2026-12-12: .mov files must open. Most phone and camera MOV files hold H.264
//! video and AAC sound, which a web view plays when they are served as `video/mp4`; iPhones also record
//! HEVC, which needs a playback copy. The original file is never changed. See docs/rust-core.md.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::path::Path;

use crate::dates::{atoms, read_exact_or_none};

/// The sample formats (four-letter codes) of the tracks of an MP4/MOV/3GP file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Codecs {
    /// e.g. `avc1` (H.264), `hvc1`/`hev1` (HEVC), `mp4v`, `apcn` (ProRes).
    pub video: Vec<String>,
    /// e.g. `mp4a` (AAC), `lpcm`, `sowt`, `ac-3`.
    pub audio: Vec<String>,
}

/// How the interface can play a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Playback {
    /// Serve the original as `video/mp4`; the web view plays it.
    AsMp4,
    /// Needs an H.264 playback copy, made in the background into the preview cache.
    NeedsCopy,
    /// Not a video container this reader knows.
    Unknown,
}

fn fourcc(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

fn child(f: &mut File, start: u64, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    atoms(f, start, end)
        .into_iter()
        .find(|(t, _, _)| t == name)
        .map(|(_, b, e)| (b, e))
}

/// Read the codecs of every track: moov → trak → mdia → (hdlr, minf → stbl → stsd).
pub fn codecs(path: &Path) -> Option<Codecs> {
    let mut f = File::open(path).ok()?;
    let end = f.seek(SeekFrom::End(0)).ok()?;
    let (mb, me) = child(&mut f, 0, end, b"moov")?;
    let mut out = Codecs::default();
    for (t, tb, te) in atoms(&mut f, mb, me) {
        if &t != b"trak" {
            continue;
        }
        let Some((db, de)) = child(&mut f, tb, te, b"mdia") else {
            continue;
        };
        // the handler says what the track is: `vide` or `soun`
        let Some((hb, _)) = child(&mut f, db, de, b"hdlr") else {
            continue;
        };
        f.seek(SeekFrom::Start(hb + 8)).ok()?;
        let Some(handler) = read_exact_or_none(&mut f, 4) else {
            continue;
        };
        let Some((nb, ne)) = child(&mut f, db, de, b"minf") else {
            continue;
        };
        let Some((sb, se)) = child(&mut f, nb, ne, b"stbl") else {
            continue;
        };
        let Some((db2, _)) = child(&mut f, sb, se, b"stsd") else {
            continue;
        };
        // version/flags (4), entry count (4), then the first entry: size (4) and its format (4)
        f.seek(SeekFrom::Start(db2 + 12)).ok()?;
        let Some(format) = read_exact_or_none(&mut f, 4) else {
            continue;
        };
        match handler.as_slice() {
            b"vide" => out.video.push(fourcc(&format)),
            b"soun" => out.audio.push(fourcc(&format)),
            _ => {}
        }
    }
    Some(out)
}

/// Whether a web view can play these tracks as they are.
pub fn playback(c: &Codecs) -> Playback {
    let video_ok = c
        .video
        .iter()
        .all(|v| matches!(v.as_str(), "avc1" | "avc3"));
    let audio_ok = c
        .audio
        .iter()
        .all(|a| matches!(a.as_str(), "mp4a" | ".mp3"));
    if c.video.is_empty() && c.audio.is_empty() {
        Playback::Unknown
    } else if video_ok && audio_ok {
        Playback::AsMp4
    } else {
        Playback::NeedsCopy
    }
}

/// [`codecs`] and [`playback`] together, for a file on disk.
pub fn probe(path: &Path) -> Playback {
    codecs(path).map_or(Playback::Unknown, |c| playback(&c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(name);
        out.extend_from_slice(body);
        out
    }

    fn track(handler: &[u8; 4], format: &[u8; 4]) -> Vec<u8> {
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(handler);
        hdlr.extend_from_slice(&[0; 12]);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(atom(format, &[0; 8]));
        let stbl = atom(b"stbl", &atom(b"stsd", &stsd));
        let mdia = [atom(b"hdlr", &hdlr), atom(b"minf", &stbl)].concat();
        atom(b"trak", &atom(b"mdia", &mdia))
    }

    fn movie(tracks: &[Vec<u8>]) -> Vec<u8> {
        [
            atom(b"ftyp", b"qt  \0\0\0\0"),
            atom(b"moov", &tracks.concat()),
        ]
        .concat()
    }

    #[test]
    fn tells_h264_from_hevc() {
        let dir = tempfile::tempdir().unwrap();
        let h264 = dir.path().join("a.mov");
        std::fs::write(
            &h264,
            movie(&[track(b"vide", b"avc1"), track(b"soun", b"mp4a")]),
        )
        .unwrap();
        let hevc = dir.path().join("b.mov");
        std::fs::write(
            &hevc,
            movie(&[track(b"vide", b"hvc1"), track(b"soun", b"mp4a")]),
        )
        .unwrap();
        assert_eq!(
            codecs(&h264).unwrap(),
            Codecs {
                video: vec!["avc1".into()],
                audio: vec!["mp4a".into()]
            }
        );
        assert_eq!(probe(&h264), Playback::AsMp4);
        assert_eq!(probe(&hevc), Playback::NeedsCopy);
        let text = dir.path().join("c.mov");
        std::fs::write(&text, b"not a movie").unwrap();
        assert_eq!(probe(&text), Playback::Unknown);
    }
}
