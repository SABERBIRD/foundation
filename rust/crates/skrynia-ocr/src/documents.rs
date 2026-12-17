//! Pictures inside documents: the pages of a scanned PDF, and the pictures in PDFs, Word, Excel,
//! PowerPoint and OpenDocument files. The text layer of a document is read by `skrynia-parse`; this module
//! finds what that cannot read, the pictures, and says where each one stands on its page.
//!
//! - **PDF.** Each page's content is walked (with its forms) to find every picture it draws and where it
//!   draws it. A picture is decoded from the file itself (no page rendering, so no extra library): JPEG,
//!   fax (CCITT) and the plain encodings; JPEG 2000 and JBIG2 are counted as not readable yet. A page that
//!   has a text layer keeps it: pictures that cover most of such a page are a scan that already has its
//!   text, or a background, and are not read again; smaller pictures on it (a screenshot, a stamp) are.
//!   A picture is turned the way the reader sees it on the page before it is read, so a scan placed
//!   sideways is read upright, and every box is given in the page as the reader sees it: points from the
//!   top left, with the page's own rotation applied.
//! - **Office and OpenDocument.** The pictures kept in the file (`word/media`, `ppt/media`, `xl/media`,
//!   `Pictures`) are read one by one; their boxes are in the picture's own pixels, with its path in the
//!   file, because these formats lay pictures out only when they are shown.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use skrynia_parse::office::Zip;
use skrynia_parse::pillow::Raster;

use crate::geometry::Pt;

/// File kinds whose pictures are read (the sniffed kinds of `skrynia-import`).
pub use skrynia_parse::parse::DOCUMENT_OCR as KINDS;

/// At most this many PDF pages are looked at (as the text reader).
pub const MAX_PAGES: usize = 300;
/// At most this many pictures are read in one document.
pub const MAX_PICTURES: usize = 400;
/// Smaller pictures hold no readable text.
pub const MIN_SIDE: usize = 24;
/// Larger pictures are not decoded (memory).
pub const MAX_PIXELS: usize = 80_000_000;
/// On a page with a text layer, pictures covering more than this share of the page are not read.
pub const COVER_WITH_TEXT: f64 = 0.5;

/// A PDF matrix `[a b c d e f]`: (x, y) → (a·x + c·y + e, b·x + d·y + f).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self` first, then `next` (PDF's `self × next`).
    pub fn then(self, next: Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [na, nb, nc, nd, ne, nf] = next.0;
        Affine([
            a * na + b * nc,
            a * nb + b * nd,
            c * na + d * nc,
            c * nb + d * nd,
            e * na + f * nc + ne,
            e * nb + f * nd + nf,
        ])
    }

    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }
}

/// A page as the reader sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct PageInfo {
    /// From 1.
    pub number: usize,
    /// In points, rotation applied.
    pub width: f64,
    pub height: f64,
    /// The page's own rotation, clockwise degrees.
    pub rotate: i64,
    /// The page draws text (its text layer is read by the text reader).
    pub has_text: bool,
}

/// A picture as it stands on a page: turned upright, with the way back to the page.
#[derive(Debug, Clone)]
pub struct Placed {
    /// The PDF object, so a picture drawn on many pages is read once.
    pub object: Option<ObjectId>,
    /// The picture turned the way it is seen on the page.
    pub rgb: Raster,
    /// How it was turned (part of the cache key).
    pub turn: Turn,
    /// From a point of the turned picture (pixels) to the page as seen (points from the top left).
    pub to_page: Affine,
}

impl Placed {
    pub fn map(&self, p: Pt) -> Pt {
        let (x, y) = self.to_page.apply(f64::from(p.x), f64::from(p.y));
        Pt {
            x: x as f32,
            y: y as f32,
        }
    }
}

/// One of the eight ways to lay a picture on a page: axes swapped, then each axis reversed or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Turn {
    pub swap: bool,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Turn {
    /// The picture as seen, and the affine from its pixels back to the original's pixels.
    pub fn apply(self, r: &Raster) -> (Raster, Affine) {
        let (w, h) = (r.width, r.height);
        let (nw, nh) = if self.swap { (h, w) } else { (w, h) };
        let mut out = vec![0u8; nw * nh * 3];
        for y in 0..nh {
            for x in 0..nw {
                let a = if self.flip_x { nw - 1 - x } else { x };
                let c = if self.flip_y { nh - 1 - y } else { y };
                let (u, v) = if self.swap { (c, a) } else { (a, c) };
                let src = (v * w + u) * 3;
                out[(y * nw + x) * 3..(y * nw + x) * 3 + 3]
                    .copy_from_slice(&r.pixels[src..src + 3]);
            }
        }
        // the same in continuous coordinates: x' → a = (flip_x ? nw − x' : x'), y' → c likewise
        let ax = if self.flip_x {
            Affine([-1.0, 0.0, 0.0, 1.0, nw as f64, 0.0])
        } else {
            Affine::IDENTITY
        };
        let ay = if self.flip_y {
            Affine([1.0, 0.0, 0.0, -1.0, 0.0, nh as f64])
        } else {
            Affine::IDENTITY
        };
        let sw = if self.swap {
            Affine([0.0, 1.0, 1.0, 0.0, 0.0, 0.0])
        } else {
            Affine::IDENTITY
        };
        let back = ax.then(ay).then(sw);
        (
            Raster {
                width: nw,
                height: nh,
                bands: 3,
                pixels: out,
            },
            back,
        )
    }

    /// The turn that shows a picture whose pixel axes land on the page as `du` (x) and `dv` (y).
    pub fn for_axes(du: (f64, f64), dv: (f64, f64)) -> Turn {
        if du.0.abs() >= du.1.abs() {
            Turn {
                swap: false,
                flip_x: du.0 < 0.0,
                flip_y: dv.1 < 0.0,
            }
        } else {
            Turn {
                swap: true,
                flip_x: dv.0 < 0.0,
                flip_y: du.1 < 0.0,
            }
        }
    }
}

/// Why a picture was not read.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    /// An encoding not readable yet (JPEG 2000, JBIG2 …), by its name.
    Unsupported(String),
    /// Broken or too large.
    Broken(String),
}

/// What one page holds.
#[derive(Debug, Default)]
pub struct PageScan {
    pub pictures: Vec<Placed>,
    pub skipped: Vec<Skip>,
    /// Pictures left alone because the page's text layer already covers them.
    pub covered: usize,
}

/// An open PDF.
pub struct Pdf {
    doc: Document,
    pages: Vec<ObjectId>,
}

impl Pdf {
    /// `Ok(None)` for a document locked with a password.
    pub fn open(data: &[u8]) -> Result<Option<Pdf>, String> {
        let mut doc = Document::load_mem(data).map_err(|e| e.to_string())?;
        if doc.is_encrypted() && doc.decrypt("").is_err() {
            return Ok(None);
        }
        let pages = doc
            .get_pages()
            .into_values()
            .take(MAX_PAGES)
            .collect::<Vec<_>>();
        Ok(Some(Pdf { doc, pages }))
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The page `n` (from 1) and its pictures; `None` for a page that cannot be read at all.
    pub fn page(&self, n: usize) -> Option<(PageInfo, PageScan)> {
        let id = *self.pages.get(n.checked_sub(1)?)?;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scan_page(&self.doc, id, n)))
            .ok()
            .flatten()
    }
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|(_, o)| o).unwrap_or(o)
}

fn number(doc: &Document, o: &Object) -> Option<f64> {
    deref(doc, o).as_float().ok().map(f64::from)
}

/// A page attribute, looked up through the page tree (MediaBox, CropBox, Rotate, Resources inherit).
fn inherited<'a>(doc: &'a Document, page: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let mut d = page;
    for _ in 0..32 {
        if let Ok(v) = d.get(key) {
            return Some(deref(doc, v));
        }
        let parent = d.get(b"Parent").ok()?.as_reference().ok()?;
        d = doc.get_dictionary(parent).ok()?;
    }
    None
}

fn rect(doc: &Document, o: Option<&Object>) -> Option<[f64; 4]> {
    let a = o?.as_array().ok()?;
    if a.len() != 4 {
        return None;
    }
    let v: Vec<f64> = a.iter().filter_map(|x| number(doc, x)).collect();
    (v.len() == 4).then(|| {
        [
            v[0].min(v[2]),
            v[1].min(v[3]),
            v[0].max(v[2]),
            v[1].max(v[3]),
        ]
    })
}

fn as_dict<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, o) {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}

/// Remove inline pictures (`BI … ID … EI`), which the content parser does not take; they are small.
fn without_inline_images(data: &[u8]) -> Vec<u8> {
    let white = |c: u8| matches!(c, b' ' | b'\n' | b'\r' | b'\t' | b'\x0c' | b'\0');
    let token = |i: usize, t: &[u8]| {
        data.get(i..i + 2) == Some(t)
            && (i == 0 || white(data[i - 1]))
            && data.get(i + 2).is_none_or(|&c| white(c))
    };
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if token(i, b"BI") {
            let mut j = i + 2;
            while j < data.len() && !token(j, b"ID") {
                j += 1;
            }
            j += 3;
            while j < data.len() && !token(j, b"EI") {
                j += 1;
            }
            i = (j + 2).min(data.len());
            out.push(b' ');
            continue;
        }
        out.push(data[i]);
        i += 1;
    }
    out
}

fn content_of(doc: &Document, bytes: &[u8]) -> Vec<lopdf::content::Operation> {
    lopdf::content::Content::decode(bytes)
        .or_else(|_| lopdf::content::Content::decode(&without_inline_images(bytes)))
        .map(|c| c.operations)
        .unwrap_or_default()
        .into_iter()
        .map(|mut op| {
            for o in &mut op.operands {
                if let Object::Reference(_) = o {
                    *o = deref(doc, o).clone();
                }
            }
            op
        })
        .collect()
}

struct Walk<'a> {
    doc: &'a Document,
    /// From user space to the page as seen.
    view: Affine,
    page_area: f64,
    view_w: f64,
    view_h: f64,
    has_text: bool,
    found: Vec<(Option<ObjectId>, &'a Stream, Affine)>,
    forms: HashSet<ObjectId>,
}

impl<'a> Walk<'a> {
    fn run(
        &mut self,
        ops: &[lopdf::content::Operation],
        resources: &[&'a Dictionary],
        ctm: Affine,
        depth: usize,
    ) {
        let mut stack = Vec::new();
        let mut ctm = ctm;
        for op in ops {
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(ctm),
                "cm" if op.operands.len() == 6 => {
                    let v: Vec<f64> = op
                        .operands
                        .iter()
                        .filter_map(|o| o.as_float().ok().map(f64::from))
                        .collect();
                    if v.len() == 6 {
                        ctm = Affine([v[0], v[1], v[2], v[3], v[4], v[5]]).then(ctm);
                    }
                }
                "Tj" | "'" | "\"" => {
                    if op
                        .operands
                        .last()
                        .and_then(|o| o.as_str().ok())
                        .is_some_and(|s| !s.is_empty())
                    {
                        self.has_text = true;
                    }
                }
                "TJ" => {
                    if op
                        .operands
                        .first()
                        .and_then(|o| o.as_array().ok())
                        .is_some_and(|a| a.iter().any(|o| o.as_str().is_ok_and(|s| !s.is_empty())))
                    {
                        self.has_text = true;
                    }
                }
                "Do" => {
                    let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else {
                        continue;
                    };
                    let Some((id, stream)) = self.xobject(resources, name) else {
                        continue;
                    };
                    match stream.dict.get(b"Subtype").and_then(Object::as_name).ok() {
                        Some(b"Image") => self.found.push((id, stream, ctm)),
                        Some(b"Form") if depth < 8 => {
                            if let Some(id) = id {
                                if !self.forms.insert(id) {
                                    continue;
                                }
                            }
                            let m = stream
                                .dict
                                .get(b"Matrix")
                                .ok()
                                .and_then(|o| o.as_array().ok())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|x| number(self.doc, x))
                                        .collect::<Vec<_>>()
                                })
                                .filter(|v| v.len() == 6)
                                .map(|v| Affine([v[0], v[1], v[2], v[3], v[4], v[5]]))
                                .unwrap_or(Affine::IDENTITY);
                            let mut res = resources.to_vec();
                            if let Some(own) = stream
                                .dict
                                .get(b"Resources")
                                .ok()
                                .and_then(|o| as_dict(self.doc, o))
                            {
                                res.insert(0, own);
                            }
                            let body = stream
                                .decompressed_content()
                                .unwrap_or_else(|_| stream.content.clone());
                            let ops = content_of(self.doc, &body);
                            self.run(&ops, &res, m.then(ctm), depth + 1);
                            if let Some(id) = id {
                                self.forms.remove(&id);
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    fn xobject(
        &self,
        resources: &[&'a Dictionary],
        name: &[u8],
    ) -> Option<(Option<ObjectId>, &'a Stream)> {
        for res in resources {
            let Some(xo) = res.get(b"XObject").ok().and_then(|o| as_dict(self.doc, o)) else {
                continue;
            };
            let Ok(entry) = xo.get(name) else {
                continue;
            };
            let id = entry.as_reference().ok();
            if let Ok(s) = deref(self.doc, entry).as_stream() {
                return Some((id, s));
            }
        }
        None
    }
}

fn scan_page(doc: &Document, id: ObjectId, n: usize) -> Option<(PageInfo, PageScan)> {
    let page = doc.get_dictionary(id).ok()?;
    let media = rect(doc, inherited(doc, page, b"MediaBox")).unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop = rect(doc, inherited(doc, page, b"CropBox")).unwrap_or(media);
    let [x0, y0, x1, y1] = crop;
    let (w, h) = (x1 - x0, y1 - y0);
    let rotate = inherited(doc, page, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360)
        / 90
        * 90;
    // user space → page from the top left → turned as the page is shown
    let base = Affine([1.0, 0.0, 0.0, -1.0, -x0, y1]);
    let (view, view_w, view_h) = match rotate {
        90 => (base.then(Affine([0.0, 1.0, -1.0, 0.0, h, 0.0])), h, w),
        180 => (base.then(Affine([-1.0, 0.0, 0.0, -1.0, w, h])), w, h),
        270 => (base.then(Affine([0.0, -1.0, 1.0, 0.0, 0.0, w])), h, w),
        _ => (base, w, h),
    };
    let mut resources: Vec<&Dictionary> = Vec::new();
    if let Some(r) = inherited(doc, page, b"Resources").and_then(|o| as_dict(doc, o)) {
        resources.push(r);
    }
    let body = doc.get_page_content(id).unwrap_or_default();
    let ops = content_of(doc, &body);
    let mut walk = Walk {
        doc,
        view,
        page_area: (w * h).abs().max(1.0),
        view_w,
        view_h,
        has_text: false,
        found: Vec::new(),
        forms: HashSet::new(),
    };
    walk.run(&ops, &resources, Affine::IDENTITY, 0);
    let info = PageInfo {
        number: n,
        width: view_w,
        height: view_h,
        rotate,
        has_text: walk.has_text,
    };
    let mut scan = PageScan::default();
    let mut seen = HashSet::new();
    for (oid, stream, ctm) in std::mem::take(&mut walk.found) {
        let to_view = ctm.then(walk.view);
        // the drawn size and where it falls on the page
        let corners =
            [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].map(|(x, y)| to_view.apply(x, y));
        let (minx, maxx) = corners
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
        let (miny, maxy) = corners
            .iter()
            .fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let vis_w = maxx.min(walk.view_w) - minx.max(0.0);
        let vis_h = maxy.min(walk.view_h) - miny.max(0.0);
        if vis_w <= 1.0 || vis_h <= 1.0 {
            continue; // off the page
        }
        if walk.has_text && vis_w * vis_h > COVER_WITH_TEXT * walk.page_area {
            scan.covered += 1;
            continue;
        }
        if let Some(oid) = oid {
            if !seen.insert((
                oid,
                corners.map(|p| (p.0.round() as i64, p.1.round() as i64)),
            )) {
                continue; // the same picture drawn twice in one place
            }
        }
        let rgb = match picture(doc, stream) {
            Ok(r) => r,
            Err(s) => {
                scan.skipped.push(s);
                continue;
            }
        };
        if rgb.width < MIN_SIDE || rgb.height < MIN_SIDE {
            continue;
        }
        // pixel (u, v), rows from the top → image space (u / w, 1 − v / h) → the page as seen
        let pix = Affine([
            1.0 / rgb.width as f64,
            0.0,
            0.0,
            -1.0 / rgb.height as f64,
            0.0,
            1.0,
        ])
        .then(to_view);
        let turn = Turn::for_axes((pix.0[0], pix.0[1]), (pix.0[2], pix.0[3]));
        let (seen_rgb, back) = turn.apply(&rgb);
        scan.pictures.push(Placed {
            object: oid,
            rgb: seen_rgb,
            turn,
            to_page: back.then(pix),
        });
    }
    Some((info, scan))
}

// --- decoding a picture object ------------------------------------------------------------------

fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().map(|o| deref(doc, o))
}

fn int(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<i64> {
    get(doc, d, key).and_then(|o| o.as_i64().ok())
}

/// The filters in decoding order, with their parameters.
fn filters<'a>(doc: &'a Document, d: &'a Dictionary) -> Vec<(String, Option<&'a Dictionary>)> {
    let names: Vec<String> = match get(doc, d, b"Filter") {
        Some(Object::Name(n)) => vec![String::from_utf8_lossy(n).into_owned()],
        Some(Object::Array(a)) => a
            .iter()
            .filter_map(|o| deref(doc, o).as_name().ok())
            .map(|n| String::from_utf8_lossy(n).into_owned())
            .collect(),
        _ => Vec::new(),
    };
    let params: Vec<Option<&Dictionary>> = match get(doc, d, b"DecodeParms") {
        Some(Object::Array(a)) => a.iter().map(|o| as_dict(doc, o)).collect(),
        Some(o) => vec![as_dict(doc, o)],
        None => Vec::new(),
    };
    names
        .into_iter()
        .enumerate()
        .map(|(i, n)| {
            let n = match n.as_str() {
                "Fl" => "FlateDecode".into(),
                "LZW" => "LZWDecode".into(),
                "A85" => "ASCII85Decode".into(),
                "AHx" => "ASCIIHexDecode".into(),
                "RL" => "RunLengthDecode".into(),
                "DCT" => "DCTDecode".into(),
                "CCF" => "CCITTFaxDecode".into(),
                _ => n,
            };
            (n, params.get(i).copied().flatten())
        })
        .collect()
}

fn general_filter(data: &[u8], name: &str, params: Option<&Dictionary>) -> Result<Vec<u8>, Skip> {
    match name {
        "FlateDecode" | "LZWDecode" | "ASCII85Decode" => {
            let mut dict = Dictionary::new();
            dict.set("Filter", Object::Name(name.as_bytes().to_vec()));
            if let Some(p) = params {
                dict.set("DecodeParms", Object::Dictionary(p.clone()));
            }
            Stream::new(dict, data.to_vec())
                .decompressed_content()
                .map_err(|e| Skip::Broken(format!("{name}: {e}")))
        }
        "ASCIIHexDecode" => {
            let digits: Vec<u8> = data
                .iter()
                .take_while(|&&c| c != b'>')
                .filter_map(|&c| (c as char).to_digit(16).map(|d| d as u8))
                .collect();
            Ok(digits
                .chunks(2)
                .map(|p| p[0] << 4 | p.get(1).copied().unwrap_or(0))
                .collect())
        }
        "RunLengthDecode" => {
            let mut out = Vec::new();
            let mut i = 0;
            while i < data.len() {
                let n = data[i];
                i += 1;
                match n {
                    128 => break,
                    0..=127 => {
                        let end = (i + n as usize + 1).min(data.len());
                        out.extend_from_slice(&data[i..end]);
                        i = end;
                    }
                    _ => {
                        if let Some(&b) = data.get(i) {
                            out.extend(std::iter::repeat_n(b, 257 - n as usize));
                        }
                        i += 1;
                    }
                }
            }
            Ok(out)
        }
        other => Err(Skip::Unsupported(other.into())),
    }
}

/// A colour space, as far as reading text needs it.
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// Separation or DeviceN: ink amounts, more ink is darker.
    Ink(usize),
    Indexed {
        base: Box<Space>,
        hival: usize,
        table: Vec<u8>,
    },
}

impl Space {
    fn components(&self) -> usize {
        match self {
            Space::Gray => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
            Space::Ink(n) => *n,
            Space::Indexed { .. } => 1,
        }
    }

    /// Components in 0 … 1 to RGB.
    fn rgb(&self, c: &[f64]) -> [u8; 3] {
        let b = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        match self {
            Space::Gray => [b(c[0]); 3],
            Space::Rgb => [b(c[0]), b(c[1]), b(c[2])],
            Space::Cmyk => {
                let k = 1.0 - c[3];
                [
                    b((1.0 - c[0]) * k),
                    b((1.0 - c[1]) * k),
                    b((1.0 - c[2]) * k),
                ]
            }
            Space::Ink(_) => {
                let ink = c.iter().copied().fold(0.0, f64::max);
                [b(1.0 - ink); 3]
            }
            Space::Indexed { base, hival, table } => {
                let i = (c[0].round().max(0.0) as usize).min(*hival);
                let n = base.components();
                let entry: Vec<f64> = (0..n)
                    .map(|k| f64::from(table.get(i * n + k).copied().unwrap_or(0)) / 255.0)
                    .collect();
                base.rgb(&entry)
            }
        }
    }
}

fn space(doc: &Document, o: Option<&Object>, depth: usize) -> Result<Space, Skip> {
    let Some(o) = o else {
        return Ok(Space::Gray);
    };
    let unsupported = |s: &str| Err(Skip::Unsupported(format!("колірний простір {s}")));
    match deref(doc, o) {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" | b"G" => Ok(Space::Gray),
            b"DeviceRGB" | b"CalRGB" | b"RGB" => Ok(Space::Rgb),
            b"DeviceCMYK" | b"CMYK" => Ok(Space::Cmyk),
            other => unsupported(&String::from_utf8_lossy(other)),
        },
        Object::Array(a) if depth < 4 => {
            let kind = a
                .first()
                .and_then(|o| deref(doc, o).as_name().ok())
                .unwrap_or(b"");
            match kind {
                b"CalGray" => Ok(Space::Gray),
                b"CalRGB" => Ok(Space::Rgb),
                b"ICCBased" => {
                    let n = a
                        .get(1)
                        .and_then(|o| deref(doc, o).as_stream().ok())
                        .and_then(|s| int(doc, &s.dict, b"N"))
                        .unwrap_or(3);
                    Ok(match n {
                        1 => Space::Gray,
                        4 => Space::Cmyk,
                        _ => Space::Rgb,
                    })
                }
                b"Indexed" | b"I" => {
                    let base = space(doc, a.get(1), depth + 1)?;
                    let hival = a
                        .get(2)
                        .and_then(|o| deref(doc, o).as_i64().ok())
                        .unwrap_or(255)
                        .clamp(0, 255) as usize;
                    let table = match a.get(3).map(|o| deref(doc, o)) {
                        Some(Object::String(s, _)) => s.clone(),
                        Some(Object::Stream(s)) => s
                            .decompressed_content()
                            .unwrap_or_else(|_| s.content.clone()),
                        _ => Vec::new(),
                    };
                    Ok(Space::Indexed {
                        base: Box::new(base),
                        hival,
                        table,
                    })
                }
                b"Separation" => Ok(Space::Ink(1)),
                b"DeviceN" => Ok(Space::Ink(
                    a.get(1)
                        .and_then(|o| deref(doc, o).as_array().ok())
                        .map_or(1, |v| v.len().max(1)),
                )),
                other => unsupported(&String::from_utf8_lossy(other)),
            }
        }
        _ => unsupported("?"),
    }
}

/// The samples of a fax picture as 1-bit rows (the filter's output, `BlackIs1` honoured).
fn fax(
    data: &[u8],
    params: Option<&Dictionary>,
    doc: &Document,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, Skip> {
    let p = |k: &[u8]| params.and_then(|d| int(doc, d, k));
    let k = p(b"K").unwrap_or(0);
    let columns = p(b"Columns")
        .unwrap_or(width as i64)
        .clamp(1, i64::from(u16::MAX)) as u16;
    let rows = p(b"Rows")
        .unwrap_or(height as i64)
        .clamp(0, i64::from(u16::MAX)) as u16;
    let black_is_1 = params
        .and_then(|d| get(doc, d, b"BlackIs1"))
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false);
    let row_bytes = (columns as usize).div_ceil(8);
    let mut out = Vec::with_capacity(row_bytes * rows as usize);
    let mut line = |transitions: &[u16]| {
        let mut bytes = vec![0u8; row_bytes];
        for (x, c) in fax::decoder::pels(transitions, columns).enumerate() {
            let one = (c == fax::Color::Black) == black_is_1;
            if one {
                bytes[x / 8] |= 0x80 >> (x % 8);
            }
        }
        out.extend(bytes);
    };
    let ok = if k < 0 {
        fax::decoder::decode_g4(
            data.iter().copied(),
            columns,
            (rows > 0).then_some(rows),
            &mut line,
        )
    } else {
        fax::decoder::decode_g3(data.iter().copied(), &mut line)
    };
    if ok.is_none() && out.is_empty() {
        return Err(Skip::Broken("CCITT".into()));
    }
    Ok(out)
}

/// Decode a picture object to RGB, transparent parts (a soft mask of the same size) on white.
fn picture(doc: &Document, s: &Stream) -> Result<Raster, Skip> {
    let d = &s.dict;
    let width = int(doc, d, b"Width")
        .or_else(|| int(doc, d, b"W"))
        .unwrap_or(0)
        .max(0) as usize;
    let height = int(doc, d, b"Height")
        .or_else(|| int(doc, d, b"H"))
        .unwrap_or(0)
        .max(0) as usize;
    if width == 0 || height == 0 {
        return Err(Skip::Broken("розмір".into()));
    }
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(Skip::Broken("завеликий".into()));
    }
    let mask = get(doc, d, b"ImageMask")
        .and_then(|o| o.as_bool().ok())
        .unwrap_or(false);
    let chain = filters(doc, d);
    let mut data = s.content.clone();
    let mut last = None;
    for (i, (name, params)) in chain.iter().enumerate() {
        if i + 1 == chain.len()
            && matches!(
                name.as_str(),
                "DCTDecode" | "CCITTFaxDecode" | "JPXDecode" | "JBIG2Decode"
            )
        {
            last = Some((name.as_str(), *params));
            break;
        }
        data = general_filter(&data, name, *params)?;
    }
    let mut rgb = match last {
        Some(("DCTDecode", _)) => {
            let p = skrynia_parse::decode::open(&data)
                .map_err(|e| Skip::Broken(format!("JPEG: {e}")))?;
            let mut r = p.rgb;
            // CMYK JPEGs from Adobe are stored inverted
            if p.mode == "CMYK" {
                for v in &mut r.pixels {
                    *v = 255 - *v;
                }
            }
            r
        }
        Some(("CCITTFaxDecode", params)) => {
            let bits = fax(&data, params, doc, width, height)?;
            samples(doc, d, &bits, width, height, 1, mask)?
        }
        Some((other, _)) => return Err(Skip::Unsupported(other.into())),
        None => {
            let bpc = if mask {
                1
            } else {
                int(doc, d, b"BitsPerComponent")
                    .or_else(|| int(doc, d, b"BPC"))
                    .unwrap_or(8)
            };
            samples(doc, d, &data, width, height, bpc as usize, mask)?
        }
    };
    if let Some(smask) = get(doc, d, b"SMask").and_then(|o| o.as_stream().ok()) {
        if let Ok(alpha) = picture(doc, smask) {
            if alpha.width == rgb.width && alpha.height == rgb.height {
                for (px, a) in rgb
                    .pixels
                    .chunks_exact_mut(3)
                    .zip(alpha.pixels.chunks_exact(3))
                {
                    let a = u32::from(a[0]);
                    for c in px.iter_mut() {
                        *c = ((u32::from(*c) * a + 255 * (255 - a) + 127) / 255) as u8;
                    }
                }
            }
        }
    }
    Ok(rgb)
}

/// Unpacked samples to RGB, by the picture's colour space and `Decode` array.
fn samples(
    doc: &Document,
    d: &Dictionary,
    data: &[u8],
    width: usize,
    height: usize,
    bpc: usize,
    mask: bool,
) -> Result<Raster, Skip> {
    if !matches!(bpc, 1 | 2 | 4 | 8 | 16) {
        return Err(Skip::Broken(format!("{bpc} біт")));
    }
    let sp = if mask {
        Space::Gray
    } else {
        space(
            doc,
            get(doc, d, b"ColorSpace").or_else(|| get(doc, d, b"CS")),
            0,
        )?
    };
    let n = sp.components();
    let max = ((1u32 << bpc) - 1) as f64;
    let indexed = matches!(sp, Space::Indexed { .. });
    let decode: Vec<f64> = get(doc, d, b"Decode")
        .and_then(|o| o.as_array().ok())
        .map(|a| a.iter().filter_map(|x| number(doc, x)).collect::<Vec<_>>())
        .filter(|v| v.len() >= 2 * n)
        .unwrap_or_else(|| {
            if mask {
                // a stencil: 0 paints (black), 1 leaves the page (white)
                vec![0.0, 1.0]
            } else if indexed {
                vec![0.0, max]
            } else {
                (0..n).flat_map(|_| [0.0, 1.0]).collect()
            }
        });
    let row_bits = width * n * bpc;
    let row_bytes = row_bits.div_ceil(8);
    if data.len() < row_bytes * height {
        // tolerate a short last strip: missing rows stay white
    }
    let mut out = vec![255u8; width * height * 3];
    let mut comps = vec![0.0; n];
    for y in 0..height {
        let Some(row) = data.get(y * row_bytes..(y + 1) * row_bytes) else {
            break;
        };
        for x in 0..width {
            for (k, c) in comps.iter_mut().enumerate() {
                let bit = (x * n + k) * bpc;
                let s = match bpc {
                    8 => u32::from(row[bit / 8]),
                    16 => u32::from(row[bit / 8]) << 8 | u32::from(row[bit / 8 + 1]),
                    _ => (u32::from(row[bit / 8]) >> (8 - bpc - bit % 8)) & ((1 << bpc) - 1),
                };
                let (lo, hi) = (decode[2 * k], decode[2 * k + 1]);
                *c = lo + f64::from(s) * (hi - lo) / max;
            }
            out[(y * width + x) * 3..(y * width + x) * 3 + 3].copy_from_slice(&sp.rgb(&comps));
        }
    }
    Ok(Raster {
        width,
        height,
        bands: 3,
        pixels: out,
    })
}

// --- office and OpenDocument files --------------------------------------------------------------

/// The folders the formats keep their pictures in.
const MEDIA: [&str; 4] = ["word/media/", "ppt/media/", "xl/media/", "Pictures/"];

/// The pictures kept in an Office or OpenDocument file, by their path in it, in the file's order.
pub fn office_pictures(data: Vec<u8>) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut zip = Zip::new(data).map_err(|e| e.0)?;
    let mut out = Vec::new();
    for name in zip.names() {
        if !MEDIA.iter().any(|m| name.starts_with(m)) || name.ends_with('/') {
            continue;
        }
        if out.len() >= MAX_PICTURES {
            break;
        }
        if let Ok(Some(bytes)) = zip.read(&name) {
            out.push((name, bytes));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_order() {
        let scale = Affine([2.0, 0.0, 0.0, 3.0, 0.0, 0.0]);
        let shift = Affine([1.0, 0.0, 0.0, 1.0, 10.0, 20.0]);
        assert_eq!(scale.then(shift).apply(1.0, 1.0), (12.0, 23.0));
        assert_eq!(shift.then(scale).apply(1.0, 1.0), (22.0, 63.0));
    }

    #[test]
    fn turns_round_trip() {
        // 3 × 2 picture, distinct pixels
        let r = Raster {
            width: 3,
            height: 2,
            bands: 3,
            pixels: (0..18).collect(),
        };
        for swap in [false, true] {
            for flip_x in [false, true] {
                for flip_y in [false, true] {
                    let t = Turn {
                        swap,
                        flip_x,
                        flip_y,
                    };
                    let (seen, back) = t.apply(&r);
                    for y in 0..seen.height {
                        for x in 0..seen.width {
                            // the centre of a pixel maps to the centre of the same pixel in the original
                            let (u, v) = back.apply(x as f64 + 0.5, y as f64 + 0.5);
                            let (u, v) = (u.floor() as usize, v.floor() as usize);
                            assert_eq!(
                                &seen.pixels[(y * seen.width + x) * 3..][..3],
                                &r.pixels[(v * 3 + u) * 3..][..3],
                                "{t:?} at {x},{y}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn upright_turn() {
        assert_eq!(Turn::for_axes((1.0, 0.0), (0.0, 1.0)), Turn::default());
        // turned a quarter clockwise on the page: picture x runs down, picture y runs left
        let t = Turn::for_axes((0.0, 1.0), (-1.0, 0.0));
        assert!(t.swap && t.flip_x && !t.flip_y);
    }

    #[test]
    fn inline_images_removed() {
        let s = b"q 10 0 0 10 0 0 cm BI /W 2 /H 1 /BPC 8 /CS /G ID \x00\xff EI Q BT (x) Tj ET";
        let out = without_inline_images(s);
        assert_eq!(
            String::from_utf8_lossy(&out),
            "q 10 0 0 10 0 0 cm   Q BT (x) Tj ET"
        );
    }
}
