//! Text in the pictures of documents: a PDF with scanned pages (plain, turned, fax and JPEG pictures, a
//! page with a text layer, a picture drawn twice, an encoding not readable yet) and a Word file with a
//! picture, read by a stand-in engine that "sees" text where a picture is dark.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use rusqlite::Connection;
use serde_json::Value;
use skrynia_import::import::import_folder;
use skrynia_ocr::job::{self, Counts};
use skrynia_ocr::pipeline::{Config, Engine, Tensor};
use skrynia_parse::parse::{self, Options};
use skrynia_store::{Archive, Writer};

/// Grey pixels (one byte each), white, with black bars.
fn grey(w: usize, h: usize, bars: &[(usize, usize, usize, usize)]) -> Vec<u8> {
    let mut px = vec![255u8; w * h];
    for &(x0, y0, x1, y1) in bars {
        for y in y0..y1 {
            px[y * w + x0..y * w + x1].fill(0);
        }
    }
    px
}

/// One recognised text per picture, in the order the pictures are read.
struct StandIn {
    charset: Vec<String>,
    texts: Vec<String>,
    picture: usize,
    pictures_seen: Arc<std::sync::atomic::AtomicUsize>,
    stop_after: Option<(usize, Arc<AtomicBool>)>,
}

impl StandIn {
    fn new(texts: &[&str]) -> Self {
        let mut chars: Vec<String> = texts
            .iter()
            .flat_map(|l| l.chars().filter(|c| *c != ' ').map(|c| c.to_string()))
            .collect();
        chars.sort();
        chars.dedup();
        Self {
            charset: std::iter::once("blank".to_string())
                .chain(chars)
                .chain(std::iter::once(" ".to_string()))
                .collect(),
            texts: texts.iter().map(|s| s.to_string()).collect(),
            picture: 0,
            pictures_seen: Arc::default(),
            stop_after: None,
        }
    }
}

impl Engine for StandIn {
    fn name(&self) -> &str {
        "stand-in"
    }
    fn charset(&self) -> &[String] {
        &self.charset
    }
    fn detect(&mut self, input: &Tensor) -> Result<Tensor, String> {
        let (h, w) = (input.shape[2], input.shape[3]);
        let data = input.data[..w * h]
            .iter()
            .map(|&v| if v < -1.0 { 0.95 } else { 0.0 })
            .collect();
        self.picture = self.pictures_seen.fetch_add(1, Ordering::SeqCst);
        if let Some((n, stop)) = &self.stop_after {
            if self.picture + 1 >= *n {
                stop.store(true, Ordering::SeqCst);
            }
        }
        Ok(Tensor {
            shape: vec![1, 1, h, w],
            data,
        })
    }
    fn recognize(&mut self, input: &Tensor) -> Result<Tensor, String> {
        let steps = input.shape[3] / 8;
        let classes = self.charset.len();
        let text: Vec<char> = self
            .texts
            .get(self.picture)
            .map(|l| l.chars().collect())
            .unwrap_or_default();
        let mut data = vec![0.001; steps * classes];
        for t in 0..steps {
            data[t * classes] = 0.99;
        }
        for (i, c) in text.iter().enumerate() {
            let t = 2 * i;
            if t >= steps {
                break;
            }
            let k = self
                .charset
                .iter()
                .position(|s| *s == c.to_string())
                .unwrap();
            data[t * classes] = 0.001;
            data[t * classes + k] = 0.97;
        }
        Ok(Tensor {
            shape: vec![1, steps, classes],
            data,
        })
    }
}

fn image(
    doc: &mut Document,
    w: usize,
    h: usize,
    extra: lopdf::Dictionary,
    data: Vec<u8>,
    compress: bool,
) -> ObjectId {
    let mut dict = dictionary! {
        "Type" => "XObject",
        "Subtype" => "Image",
        "Width" => w as i64,
        "Height" => h as i64,
    };
    for (k, v) in extra {
        dict.set(k, v);
    }
    let mut s = Stream::new(dict, data);
    if compress {
        s.compress().unwrap();
        assert!(s.dict.get(b"Filter").is_ok());
    }
    doc.add_object(s)
}

fn plain_grey() -> lopdf::Dictionary {
    dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8 }
}

/// A fax (CCITT group 4) picture: rows of black and white.
fn fax_g4(w: usize, h: usize, bars: &[(usize, usize, usize, usize)]) -> Vec<u8> {
    let px = grey(w, h, bars);
    let mut enc = fax::encoder::Encoder::new(fax::VecWriter::new());
    for y in 0..h {
        let row = px[y * w..(y + 1) * w].iter().map(|&v| {
            if v == 0 {
                fax::Color::Black
            } else {
                fax::Color::White
            }
        });
        enc.encode_line(row, w as u16).unwrap();
    }
    enc.finish().unwrap().finish()
}

fn jpeg(w: usize, h: usize, bars: &[(usize, usize, usize, usize)]) -> Vec<u8> {
    let px: Vec<u8> = grey(w, h, bars)
        .into_iter()
        .flat_map(|v| [v, v, v])
        .collect();
    let mut c = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_RGB);
    c.set_size(w, h);
    c.set_quality(95.0);
    let mut started = c.start_compress(Vec::new()).unwrap();
    started.write_scanlines(&px).unwrap();
    started.finish().unwrap()
}

/// A page: its content, media box, rotation and pictures by name.
type TestPage<'a> = (&'a str, [i64; 4], i64, Vec<(&'a str, ObjectId)>);

/// The test PDF:
///
/// 1. a scan (200 × 100 pt, picture "Скан" with a bar at 20…120 × 40…60);
/// 2. a scan stored sideways and shown turned a quarter (`/Rotate 90`);
/// 3. a page with a text layer: the full-page picture is not read again, a small stamp is;
/// 4. the picture of page 1 again (read once, its text on both pages);
/// 5. a fax picture; 6. a JPEG picture; 7. a JBIG2 picture (not readable yet).
fn scanned_pdf() -> Vec<u8> {
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let scan = image(
        &mut doc,
        200,
        100,
        plain_grey(),
        grey(200, 100, &[(20, 40, 120, 60)]),
        true,
    );
    let sideways = image(
        &mut doc,
        100,
        200,
        plain_grey(),
        grey(100, 200, &[(40, 20, 60, 120)]),
        true,
    );
    let stamp = image(
        &mut doc,
        60,
        30,
        plain_grey(),
        grey(60, 30, &[(5, 10, 55, 20)]),
        false,
    );
    let fax_pic = image(
        &mut doc,
        64,
        32,
        dictionary! {
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 1,
            "Filter" => "CCITTFaxDecode",
            "DecodeParms" => dictionary! { "K" => -1, "Columns" => 64, "Rows" => 32 },
        },
        fax_g4(64, 32, &[(8, 12, 56, 20)]),
        false,
    );
    let jpeg_pic = image(
        &mut doc,
        64,
        32,
        dictionary! { "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode" },
        jpeg(64, 32, &[(8, 12, 56, 20)]),
        false,
    );
    let jbig2 = image(
        &mut doc,
        64,
        32,
        dictionary! { "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1, "Filter" => "JBIG2Decode" },
        vec![0; 16],
        false,
    );
    let pages: Vec<TestPage> = vec![
        ("q 200 0 0 100 0 0 cm /Im0 Do Q", [0, 0, 200, 100], 0, vec![("Im0", scan)]),
        ("q 100 0 0 200 0 0 cm /Im0 Do Q", [0, 0, 100, 200], 90, vec![("Im0", sideways)]),
        (
            "q 200 0 0 100 0 0 cm /Im0 Do Q q 60 0 0 30 100 10 cm /Im1 Do Q BT /F1 12 Tf 10 80 Td (Hello) Tj ET",
            [0, 0, 200, 100],
            0,
            vec![("Im0", scan), ("Im1", stamp)],
        ),
        ("q 200 0 0 100 0 0 cm /Im0 Do Q", [0, 0, 200, 100], 0, vec![("Im0", scan)]),
        ("q 64 0 0 32 0 0 cm /Im0 Do Q", [0, 0, 64, 32], 0, vec![("Im0", fax_pic)]),
        ("q 64 0 0 32 0 0 cm /Im0 Do Q", [0, 0, 64, 32], 0, vec![("Im0", jpeg_pic)]),
        ("q 64 0 0 32 0 0 cm /Im0 Do Q", [0, 0, 64, 32], 0, vec![("Im0", jbig2)]),
    ];
    let mut kids = Vec::new();
    for (content, media, rotate, xobjects) in pages {
        let contents = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
        let mut xo = lopdf::Dictionary::new();
        for (name, id) in xobjects {
            xo.set(name, Object::Reference(id));
        }
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => media.iter().map(|&v| Object::Integer(v)).collect::<Vec<_>>(),
            "Rotate" => rotate,
            "Contents" => contents,
            "Resources" => dictionary! { "XObject" => xo, "Font" => dictionary! { "F1" => font } },
        });
        kids.push(Object::Reference(page));
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn png(w: usize, h: usize, bars: &[(usize, usize, usize, usize)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::Eight);
    e.write_header()
        .unwrap()
        .write_image_data(&grey(w, h, bars))
        .unwrap();
    out
}

fn docx() -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    let opt = zip::write::SimpleFileOptions::default();
    let files: Vec<(&str, Vec<u8>)> = vec![
        (
            "[Content_Types].xml",
            br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#.to_vec(),
        ),
        (
            "word/document.xml",
            r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Звіт за рік</w:t></w:r></w:p></w:body></w:document>"#.as_bytes().to_vec(),
        ),
        ("word/media/image1.png", png(80, 40, &[(10, 15, 70, 25)])),
        ("word/media/image2.emf", b"\x01\0\0\0 not a picture with pixels".to_vec()),
    ];
    for (name, data) in files {
        z.start_file(name, opt).unwrap();
        z.write_all(&data).unwrap();
    }
    z.finish().unwrap();
    out.into_inner()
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

fn fid(con: &Connection, name: &str) -> String {
    con.query_row(
        "SELECT file_id FROM origins WHERE rel LIKE ?",
        [format!("%{name}")],
        |r| r.get(0),
    )
    .unwrap()
}

fn result(con: &Connection, fid: &str) -> Value {
    let s: String = con
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step='ocr'",
            [fid],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&s).unwrap()
}

/// The centre of a box and its size.
fn centre(b: &Value) -> (f64, f64, f64, f64) {
    let pts: Vec<(f64, f64)> = b
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p[0].as_f64().unwrap(), p[1].as_f64().unwrap()))
        .collect();
    let (minx, maxx) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let (miny, maxy) = pts
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
    (
        (minx + maxx) / 2.0,
        (miny + maxy) / 2.0,
        maxx - minx,
        maxy - miny,
    )
}

#[test]
fn scanned_pages_and_pictures_in_documents_are_read_with_boxes_on_the_page() {
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("документи");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("скан.pdf"), scanned_pdf()).unwrap();
    std::fs::write(folder.join("звіт.docx"), docx()).unwrap();
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);

    // reading the files queues both documents for their pictures
    let mut opt = Options::for_archive(&db);
    opt.enqueue_ocr = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let queued: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='ocr' AND state='queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 2);
    // the PDF's text layer ("Hello" on page 3) was read by the text reader
    let pdf = fid(&reader, "скан.pdf");
    let body: String = reader
        .query_row("SELECT body FROM search WHERE file_id=?", [&pdf], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(body.contains("Hello"), "{body}");

    // stopped after the first picture: nothing is kept, the document goes back to the queue
    let stop_flag = Arc::new(AtomicBool::new(false));
    let mut engine = StandIn::new(&["Скан"]);
    engine.stop_after = Some((1, stop_flag.clone()));
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop_flag,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(c, Counts::default());
    let left: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='ocr' AND state='queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 2);
    let kept: i64 = reader
        .query_row("SELECT COUNT(*) FROM results WHERE step='ocr'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(kept, 0);

    // documents are read in the order they were queued: the PDF's pictures, then the Word file's
    let mut engine = StandIn::new(&["Скан", "Поворот", "Печатка", "Факс", "Джейпег", "Картинка"]);
    let seen = engine.pictures_seen.clone();
    let order: Vec<String> = queued_files(&reader);
    if order[0] != pdf {
        // the Word file first: its picture takes the first text
        engine.texts.rotate_right(1);
    }
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(
        c,
        Counts {
            text: 2,
            empty: 0,
            failed: 0,
            engine_error: None,
            waiting: 0
        }
    );
    // the picture drawn on pages 1 and 4 was read once; the full-page picture under the text layer not at all
    assert_eq!(seen.load(Ordering::SeqCst), 6);

    let r = result(&reader, &pdf);
    assert_eq!(r["kind"], "pdf");
    assert_eq!(r["pictures_read"], 5);
    assert_eq!(r["covered_by_text"], 1);
    assert_eq!(r["skipped"]["JBIG2Decode"], 1);
    let pages = r["pages"].as_array().unwrap();
    let numbers: Vec<i64> = pages
        .iter()
        .map(|p| p["number"].as_i64().unwrap())
        .collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6]);
    let text_of = |i: usize| pages[i]["lines"][0]["text"].as_str().unwrap().to_string();
    assert_eq!(
        (0..6).map(text_of).collect::<Vec<_>>(),
        ["Скан", "Поворот", "Печатка", "Скан", "Факс", "Джейпег"]
    );

    // page 1: the bar at 20…120 × 40…60 pixels is at the same points on the page (1 px = 1 pt)
    let (cx, cy, w, h) = centre(&pages[0]["lines"][0]["box"]);
    assert!(
        (cx - 70.0).abs() < 4.0 && (cy - 50.0).abs() < 4.0,
        "{cx} {cy}"
    );
    assert!(
        (100.0..140.0).contains(&w) && (20.0..45.0).contains(&h),
        "{w} {h}"
    );
    assert_eq!(
        (pages[0]["width"].as_f64(), pages[0]["height"].as_f64()),
        (Some(200.0), Some(100.0))
    );

    // page 2 is shown turned a quarter: 200 × 100 as seen, the stored vertical bar reads as a line
    // across, at 80…180 × 40…60 of the page as seen
    assert_eq!(pages[1]["rotate"], 90);
    assert_eq!(
        (pages[1]["width"].as_f64(), pages[1]["height"].as_f64()),
        (Some(200.0), Some(100.0))
    );
    let (cx, cy, w, h) = centre(&pages[1]["lines"][0]["box"]);
    assert!(
        (cx - 130.0).abs() < 4.0 && (cy - 50.0).abs() < 4.0,
        "{cx} {cy} {}",
        pages[1]
    );
    assert!(w > h, "read across: {w} × {h}");

    // page 3: the stamp at 100…160 pt across, its bar 10…20 px down from its top (top at 100 − 40 = 60 pt)
    assert_eq!(pages[2]["text_layer"], true);
    let (cx, cy, _, _) = centre(&pages[2]["lines"][0]["box"]);
    assert!(
        (cx - 130.0).abs() < 4.0 && (cy - 75.0).abs() < 4.0,
        "{cx} {cy}"
    );

    // fax and JPEG pictures: their bars at 8…56 × 12…20
    for p in [4, 5] {
        let (cx, cy, _, _) = centre(&pages[p]["lines"][0]["box"]);
        assert!(
            (cx - 32.0).abs() < 4.0 && (cy - 16.0).abs() < 4.0,
            "page {}: {cx} {cy}",
            p + 1
        );
    }
    assert_eq!(
        r["text"],
        "Скан\n\nПоворот\n\nПечатка\n\nСкан\n\nФакс\n\nДжейпег"
    );

    // the words of a scanned page are found by search, with the text layer kept
    let hit: String = reader
        .query_row(
            "SELECT file_id FROM search WHERE search MATCH 'Факс'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hit, pdf);
    let body: String = reader
        .query_row("SELECT body FROM search WHERE file_id=?", [&pdf], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(body.contains("Hello") && body.contains("Поворот"), "{body}");

    // the Word file: its PNG is read, the EMF drawing is not a picture with pixels
    let doc = fid(&reader, "звіт.docx");
    let r = result(&reader, &doc);
    assert_eq!(r["kind"], "document");
    assert_eq!(r["skipped"], 1);
    let parts = r["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0]["path"], "word/media/image1.png");
    assert_eq!(parts[0]["lines"][0]["text"], "Картинка");
    let (cx, cy, _, _) = centre(&parts[0]["lines"][0]["box"]);
    assert!(
        (cx - 40.0).abs() < 4.0 && (cy - 20.0).abs() < 4.0,
        "{cx} {cy}"
    );
    let body: String = reader
        .query_row("SELECT body FROM search WHERE file_id=?", [&doc], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        body.contains("Звіт за рік") && body.contains("Картинка"),
        "{body}"
    );

    // reading the files again keeps the recognised text, and nothing is queued twice
    assert_eq!(job::queue_all(&writer).unwrap(), 0);
}

fn queued_files(con: &Connection) -> Vec<String> {
    skrynia_store::queue::queued(con, "ocr")
        .unwrap()
        .into_iter()
        .map(|t| t.file_id)
        .collect()
}
