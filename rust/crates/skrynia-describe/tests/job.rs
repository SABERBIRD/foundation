//! The description job on a real archive, with a stand-in for the model (the real one is installed only
//! by the setup step).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use skrynia_describe::job::{self, Describer};
use skrynia_import::import::import_folder;
use skrynia_parse::parse::{self, Options};
use skrynia_store::{Archive, Writer};

/// A small white 24-bit BMP.
fn bmp(w: usize, h: usize) -> Vec<u8> {
    let row = (w * 3).div_ceil(4) * 4;
    let mut out = Vec::new();
    out.extend(b"BM");
    out.extend(((54 + row * h) as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((h as i32).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(24u16.to_le_bytes());
    out.extend([0; 24]);
    out.extend(vec![255u8; row * h]);
    out
}

struct StandIn {
    seen: usize,
}

impl Describer for StandIn {
    fn name(&self) -> &str {
        "stand-in"
    }
    fn ask(&mut self, _s: &str, _p: &str, jpeg: &[u8]) -> Result<String, String> {
        assert!(jpeg.starts_with(&[0xff, 0xd8]), "the model gets a JPEG");
        self.seen += 1;
        Ok(
            r#"{"title": "Чорний рюкзак", "description": "Чорний шкіряний рюкзак на білому тлі."}"#
                .into(),
        )
    }
}

fn setup(src: &Path) -> (tempfile::TempDir, Writer, Connection, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("дані");
    std::fs::create_dir_all(&data).unwrap();
    let db = data.join("skrynia.sqlite");
    let mut archive = Archive::create(&db).unwrap();
    archive.ensure_defaults(&data.join("Оригінали")).unwrap();
    let writer = Writer::start(archive);
    import_folder(&writer, &data, src, |_| {}).unwrap();
    let reader = Archive::reader(&db).unwrap();
    (dir, writer, reader, db)
}

#[test]
fn photos_are_described_once_and_found_by_the_description() {
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("рюкзак.bmp"), bmp(64, 48)).unwrap();
    std::fs::write(src.path().join("нотатки.txt"), "просто текст").unwrap();
    let (_dir, writer, reader, db) = setup(src.path());
    let stop = AtomicBool::new(false);
    parse::run_queue(
        &writer,
        &reader,
        &Options::for_archive(&db),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();

    // only the photo is queued, and only once
    assert_eq!(job::queue_all(&writer).unwrap(), 1);
    assert_eq!(job::queue_all(&writer).unwrap(), 0);

    let mut model = StandIn { seen: 0 };
    let c = job::run_queue(&writer, &reader, &mut model, None, &stop).unwrap();
    assert_eq!((c.described, c.failed, c.skipped), (1, 0, 0));
    assert_eq!(model.seen, 1);

    let body: String = reader
        .query_row(
            "SELECT s.body FROM search s JOIN origins o ON o.file_id=s.file_id WHERE o.rel LIKE '%рюкзак.bmp'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(body.contains("Чорний шкіряний рюкзак"), "{body}");
    let (step, model_id): (String, String) = reader
        .query_row(
            "SELECT step, model FROM results WHERE step='describe'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((step.as_str(), model_id.as_str()), ("describe", "stand-in"));

    // described photos are not queued again
    assert_eq!(job::queue_all(&writer).unwrap(), 0);
}
