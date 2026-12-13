//! A stand-in model for tests: it says what it is told to, window by window, whatever the sound. With
//! it the reading, the job and search are tested without a real model (those are downloaded only in the
//! setup step).

use std::collections::HashMap;

use crate::engine::SpeechEngine;
use crate::fbank::Fbank;
use crate::speakers::VoiceEngine;
use crate::tokens::byte_decoder;

/// A tiny `tokenizer.json` in Whisper's layout: tokens 0–7 are the words "Привіт", " світ", ".", " Як",
/// " справи", "?", " ", " Добре"; the special tokens start at 50257 (`<|uk|>` is 50260, `<|0.00|>`
/// 50268).
pub fn tokenizer_json() -> String {
    let enc: HashMap<u8, char> = byte_decoder().into_iter().map(|(c, b)| (b, c)).collect();
    let word = |s: &str| s.bytes().map(|b| enc[&b]).collect::<String>();
    let words = ["Привіт", " світ", ".", " Як", " справи", "?", " ", " Добре"];
    let mut vocab = serde_json::Map::new();
    for (i, w) in words.iter().enumerate() {
        vocab.insert(word(w), (i as u64).into());
    }
    let added: Vec<_> = [
        "<|endoftext|>",
        "<|startoftranscript|>",
        "<|en|>",
        "<|uk|>",
        "<|ru|>",
        "<|translate|>",
        "<|transcribe|>",
        "<|startoflm|>",
        "<|startofprev|>",
        "<|nospeech|>",
        "<|notimestamps|>",
    ]
    .iter()
    .enumerate()
    .map(|(i, c)| serde_json::json!({"id": 50257 + i, "content": c, "special": true}))
    .collect();
    serde_json::json!({"model": {"type": "BPE", "vocab": vocab}, "added_tokens": added}).to_string()
}

/// The end token of [`tokenizer_json`].
pub const END: u32 = 50257;
/// `<|en|>` of [`tokenizer_json`].
pub const EN: u32 = 50259;
/// `<|uk|>` of [`tokenizer_json`].
pub const UK: u32 = 50260;
/// `<|ru|>` of [`tokenizer_json`].
pub const RU: u32 = 50261;
/// `<|nospeech|>` of [`tokenizer_json`].
pub const NO_SPEECH: u32 = 50266;
/// `<|0.00|>` of [`tokenizer_json`].
pub const T0: u32 = 50268;
/// Scores over this many tokens (the timestamps up to 30 s).
pub const VOCAB: usize = T0 as usize + 1501;

/// The timestamp token of `seconds` (in steps of 0.02 s).
pub fn ts(seconds: f64) -> u32 {
    T0 + (seconds / 0.02).round() as u32
}

/// What the stand-in says in one window.
#[derive(Debug, Clone, Default)]
pub struct Said {
    /// The tokens after the prompt, the end token left out; one list for each try (a try after a bad one
    /// gets the next list, the last one is repeated).
    pub tries: Vec<Vec<u32>>,
    /// The window is silence: the model says "no speech" and is unsure of what it says.
    pub silent: bool,
}

/// Says [`Said`] for each window in turn (the last one again for any further windows).
#[derive(Debug, Clone)]
pub struct Scripted {
    pub windows: Vec<Said>,
    /// The language it finds.
    pub language: u32,
    /// The language it finds in each window in turn, when it differs from window to window (the last one
    /// again for any further windows); empty: always [`Scripted::language`].
    pub languages: Vec<u32>,
    /// Windows read so far.
    pub encoded: usize,
    seen: Vec<u32>,
    attempt: usize,
}

impl Scripted {
    pub fn new(windows: Vec<Said>) -> Self {
        Self {
            windows,
            language: UK,
            languages: Vec::new(),
            encoded: 0,
            seen: Vec::new(),
            attempt: 0,
        }
    }

    fn row(&self, p: usize) -> Vec<f32> {
        let said = &self.windows[(self.encoded - 1).min(self.windows.len() - 1)];
        let mut row = vec![0f32; VOCAB];
        let sure = if said.silent { 3.0 } else { 15.0 };
        if p == 0 {
            let language = self
                .languages
                .get((self.encoded - 1).min(self.languages.len().saturating_sub(1)))
                .copied()
                .unwrap_or(self.language);
            row[language as usize] = 15.0;
            row[NO_SPEECH as usize] = if said.silent { 20.0 } else { 0.0 };
            return row;
        }
        if p < 2 {
            return row;
        }
        let k = p - 2;
        let tries = &said.tries;
        let script = tries
            .get(self.attempt.min(tries.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_default();
        let next = script.get(k).copied().unwrap_or(END);
        row[next as usize] = sure;
        row
    }
}

impl SpeechEngine for Scripted {
    fn name(&self) -> &str {
        "stand-in"
    }

    fn n_mels(&self) -> usize {
        80
    }

    fn encode(&mut self, mel: &[f32]) -> Result<(), String> {
        if mel.len() != 80 * crate::mel::FRAMES {
            return Err(format!("spectrogram of {} values", mel.len()));
        }
        self.encoded += 1;
        self.seen.clear();
        self.attempt = 0;
        Ok(())
    }

    fn logits(&mut self, tokens: &[u32], from: usize) -> Result<Vec<Vec<f32>>, String> {
        if self.encoded == 0 {
            return Err("nothing encoded".into());
        }
        if from > self.seen.len() || tokens[..from] != self.seen[..from] {
            return Err(format!("asked from {from} after {:?}", self.seen));
        }
        if from < self.seen.len() && from >= 3 {
            self.attempt += 1;
        }
        self.seen = tokens.to_vec();
        Ok((from..tokens.len()).map(|p| self.row(p)).collect())
    }
}

/// A pure tone of `hz` for `seconds` at 16 kHz: a "voice" for the speaker tests.
pub fn tone(hz: f32, seconds: f64) -> Vec<f32> {
    let n = (seconds * crate::mel::RATE as f64).round() as usize;
    (0..n)
        .map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / crate::mel::RATE as f32).sin() * 0.3)
        .collect()
}

/// A stand-in speaker model: the print is the shape of the sound's average filter-bank spectrum, so
/// tones of different pitch are different "voices". Counts its calls.
pub struct Voices {
    fbank: Fbank,
    pub calls: usize,
}

impl Default for Voices {
    fn default() -> Self {
        Self {
            fbank: Fbank::new(24),
            calls: 0,
        }
    }
}

impl VoiceEngine for Voices {
    fn name(&self) -> &str {
        "voices-stand-in"
    }

    fn embed(&mut self, samples: &[f32]) -> Result<Vec<f32>, String> {
        self.calls += 1;
        let f = self.fbank.compute(samples, 32768.0, false);
        let frames = f.len() / self.fbank.bins;
        if frames == 0 {
            return Ok(vec![0.0; self.fbank.bins]);
        }
        let mut avg: Vec<f32> = (0..self.fbank.bins)
            .map(|b| (0..frames).map(|t| f[t * self.fbank.bins + b]).sum::<f32>() / frames as f32)
            .collect();
        let mean = avg.iter().sum::<f32>() / avg.len() as f32;
        avg.iter_mut().for_each(|v| *v -= mean);
        Ok(avg)
    }
}
