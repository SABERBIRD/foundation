//! Speech to text for Скриня: voice messages and the sound of videos become sentences with their times,
//! punctuation and paragraphs, searchable and playable from any sentence.
//!
//! - [`mel`]: the spectrogram Whisper-type models read;
//! - [`tokens`]: the model's tokenizer (token numbers back to text, the special tokens);
//! - [`decode`]: reading a long recording window by window, with Whisper's rules, into segments and
//!   paragraphs;
//! - [`engine`]: what a model must do; [`onnx`] (feature `onnx`) runs Whisper-type ONNX models;
//! - [`fbank`], [`speakers`]: telling the voices of a recording apart («Мовець 1», «Мовець 2»);
//!   [`voices`] (feature `onnx`) runs speaker models;
//! - [`dictation`]: the dictation window's core (quick drafts while speaking, the accurate text after a
//!   pause);
//! - [`job`]: the background job (queue kind `speech`) that keeps the result and adds the text to search.
//!
//! Nothing is downloaded here: the model files come from the explicit setup step, the sound is decoded by
//! the ffmpeg the setup step installs.

pub mod decode;
pub mod dictation;
pub mod engine;
pub mod fbank;
pub mod job;
pub mod mel;
#[cfg(feature = "onnx")]
pub mod onnx;
pub mod speakers;
pub mod stand_in;
pub mod tokens;
#[cfg(feature = "onnx")]
pub mod voices;
