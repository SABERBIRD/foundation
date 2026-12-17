#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use skrynia_store::{Archive, Writer};
use tempfile::TempDir;

/// A new archive with its default rows, and a writer on it. The originals volume is `<dir>/Оригінали`.
pub fn new_writer() -> (TempDir, Writer) {
    let dir = tempfile::tempdir().unwrap();
    let mut archive = Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
    archive
        .ensure_defaults(&dir.path().join("Оригінали"))
        .unwrap();
    (dir, Writer::start(archive))
}

pub fn volume(dir: &TempDir) -> PathBuf {
    dir.path().join("Оригінали")
}

pub fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

pub fn set_mtime(path: &Path, secs: u64) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
        .unwrap();
}

/// A real 1×1 grey JPEG (Pillow, quality 50), so that both Pillow and the Rust reader open it.
const TINY_JPEG: &str = concat!(
    "ffd8ffe000104a46494600010100000100010000ffdb004300100b0c0e0c0a100e0d0e1211101318281a181616183123",
    "251d283a333d3c3933383740485c4e404457453738506d51575f626768673e4d71797064785c656763ffc0000b080001",
    "000101011100ffc4001f0000010501010101010100000000000000000102030405060708090a0bffc400b51000020103",
    "03020403050504040000017d01020300041105122131410613516107227114328191a1082342b1c11552d1f024336272",
    "82090a161718191a25262728292a3435363738393a434445464748494a535455565758595a636465666768696a737475",
    "767778797a838485868788898a92939495969798999aa2a3a4a5a6a7a8a9aab2b3b4b5b6b7b8b9bac2c3c4c5c6c7c8c9",
    "cad2d3d4d5d6d7d8d9dae1e2e3e4e5e6e7e8e9eaf1f2f3f4f5f6f7f8f9faffda0008010100003f002bffd9",
);

/// A tiny real JPEG whose EXIF says it was taken at `when` ("2019:08:10 14:00:00").
pub fn jpeg_with_exif(when: &str, salt: u8) -> Vec<u8> {
    assert_eq!(when.len(), 19);
    // TIFF, little endian: IFD0 with one entry (the Exif IFD pointer), then the Exif IFD with
    // DateTimeOriginal pointing at the text.
    let mut tiff = b"II*\0".to_vec();
    tiff.extend(8u32.to_le_bytes()); // IFD0 at 8
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x8769u16.to_le_bytes());
    tiff.extend(4u16.to_le_bytes()); // LONG
    tiff.extend(1u32.to_le_bytes());
    tiff.extend(26u32.to_le_bytes()); // Exif IFD at 26
    tiff.extend(0u32.to_le_bytes()); // no next IFD
    assert_eq!(tiff.len(), 26);
    tiff.extend(1u16.to_le_bytes());
    tiff.extend(0x9003u16.to_le_bytes());
    tiff.extend(2u16.to_le_bytes()); // ASCII
    tiff.extend(20u32.to_le_bytes());
    tiff.extend(44u32.to_le_bytes()); // text at 44
    tiff.extend(0u32.to_le_bytes());
    assert_eq!(tiff.len(), 44);
    tiff.extend(when.as_bytes());
    tiff.push(0);
    let mut app1 = b"Exif\0\0".to_vec();
    app1.extend(tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend(((app1.len() + 2) as u16).to_be_bytes());
    out.extend(app1);
    out.extend([0xFF, 0xFE, 0x00, 0x03, salt]); // a comment, so files can differ
                                                // the picture itself, without its start marker
    let picture: Vec<u8> = (0..TINY_JPEG.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&TINY_JPEG[i..i + 2], 16).unwrap())
        .collect();
    out.extend(&picture[2..]);
    out
}

fn atom(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(name);
    out.extend_from_slice(body);
    out
}

/// A tiny MP4-shaped file whose `mvhd` says it was created `secs_since_1904` after 1904-01-01 UTC.
pub fn mp4_created(secs_since_1904: u32) -> Vec<u8> {
    let mut mvhd = vec![0, 0, 0, 0];
    mvhd.extend(secs_since_1904.to_be_bytes());
    mvhd.extend(secs_since_1904.to_be_bytes());
    mvhd.extend(1000u32.to_be_bytes());
    mvhd.extend(5000u32.to_be_bytes());
    [
        atom(b"ftyp", b"isom\0\0\0\0"),
        atom(b"moov", &atom(b"mvhd", &mvhd)),
    ]
    .concat()
}

/// Seconds from 1904-01-01 to 1970-01-01.
pub const EPOCH_1904: u32 = 2_082_844_800;
