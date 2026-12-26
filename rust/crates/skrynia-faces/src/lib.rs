//! Faces for Скриня.
//!
//! - [`detect`]: a YuNet-type detector's input and output (OpenCV Zoo, MIT licence): each face's box, its five
//!   points (eyes, nose, mouth corners) and score.
//! - [`align`]: the face turned and scaled onto the standard 112 × 112 square the embedding model expects.
//! - [`engine`]: what runs the two models: ONNX Runtime ([`onnx`], feature `onnx`), a stand-in in tests.
//! - [`job`]: the background job `faces`, one picture at a time through the single writer.
//! - [`people`]: the same-person question between faces, the groups proposed from it, and the user's own
//!   statements (naming a group, "this is not her", "these are two people"). Nothing is named or merged
//!   without him: the user is smarter than the algorithm.

pub mod align;
pub mod detect;
pub mod engine;
pub mod job;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod people;
