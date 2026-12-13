//! Text on photos and scans.
//!
//! The user's wish of 2026-12-12: like Google Lens, open a photo or a scan and every piece of text on it is
//! highlighted, so it can be selected and copied, and the archive finds the photo by the words on it.
//!
//! The work is the usual two-model pipeline (PP-OCR style), run on the device:
//!
//! 1. a text detector gives, for every pixel, how likely it is to be text ([`det`] turns that map into
//!    the boxes of the lines, which may be tilted);
//! 2. each line is cut out, straightened and read by a recogniser that gives, for each step along the
//!    line, how likely each character is ([`rec`] turns that into the text, its confidence and, from the
//!    positions of the characters, the box of every word on the original image).
//!
//! [`pipeline::recognize`] runs both on a picture through any [`pipeline::Engine`]; [`onnx`] (feature
//! `onnx`) is the engine for ONNX models, on the graphics card where ONNX Runtime can use it. The models
//! and the runtime are never downloaded here: the explicit setup step places them in the data folder
//! ([`onnx::Models::locate`]).
//!
//! Where the models run is [`place`]: by default the graphics card where it can, or exactly where the
//! user confirmed after the device check.
//!
//! [`job`] is the background job: queue kind `ocr`, one picture at a time through the single writer, with
//! the result in `results` (step `ocr`), the text added to search and checked for secrets, so a screenshot
//! of a password or a 2FA code becomes «Чутливе» like a text file would. The same job reads the pictures inside
//! documents ([`documents`]): scanned PDF pages, with every box on its page, and the pictures kept in Office
//! and OpenDocument files.

pub mod det;
pub mod documents;
pub mod geometry;
pub mod job;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod pipeline;
pub mod place;
pub mod rec;
