//! Speech to text for Скриня: voice messages and the sound of videos become sentences with their times,
//! punctuation and paragraphs, searchable and playable from any sentence.
//!
//! - [`mel`]: the spectrogram Whisper-type models read;
//! - [`tokens`]: the model's tokenizer (token numbers back to text, the special tokens);
//! - [`decode`]: reading a long recording window by window, with Whisper's rules, into segments and
//!   paragraphs;
//! - [`engine`]: what a model must do; [`onnx`] (feature `onnx`) runs Whisper-type ONNX models;
//! - [`job`]: the background job (queue kind `speech`) that keeps the result and adds the text to search.
//!
//! Nothing is downloaded here: the model files come from the explicit setup step, the sound is decoded by
//! the ffmpeg the setup step installs.

pub mod decode;
pub mod engine;
pub mod job;
pub mod mel;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod stand_in;
pub mod tokens;
