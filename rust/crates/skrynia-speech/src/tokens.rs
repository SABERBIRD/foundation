//! Whisper's tokenizer, read from the model's `tokenizer.json` (byte-level BPE): only what turning token
//! numbers back into text needs, and the numbers of the special tokens (start, languages, task, no speech,
//! no timestamps, the first timestamp).

use std::collections::HashMap;

use serde_json::Value;

/// The special tokens of one model (their numbers differ between model versions).
#[derive(Debug, Clone, PartialEq)]
pub struct Special {
    pub end: u32,
    pub start: u32,
    pub transcribe: u32,
    pub translate: u32,
    pub start_of_prev: Option<u32>,
    pub start_of_lm: Option<u32>,
    pub no_speech: Option<u32>,
    pub no_timestamps: u32,
    /// `<|0.00|>`; each next number is 0.02 s later.
    pub timestamp_begin: u32,
    /// Language codes ("uk", "en" …) and their tokens.
    pub languages: Vec<(String, u32)>,
}

/// Token numbers to text.
#[derive(Debug, Clone)]
pub struct Tokenizer {
    bytes: HashMap<u32, Vec<u8>>,
    pub special: Special,
    /// Numbers of the tokens that are only a space or punctuation that starts nothing.
    pub space: Option<u32>,
}

/// GPT-2's map from the printable characters of the vocabulary back to bytes.
pub(crate) fn byte_decoder() -> HashMap<char, u8> {
    let mut bs: Vec<u32> = (b'!' as u32..=b'~' as u32)
        .chain(0xA1..=0xAC)
        .chain(0xAE..=0xFF)
        .collect();
    let mut cs = bs.clone();
    let mut n = 0;
    for b in 0..256u32 {
        if !bs.contains(&b) {
            bs.push(b);
            cs.push(256 + n);
            n += 1;
        }
    }
    bs.into_iter()
        .zip(cs)
        .map(|(b, c)| (char::from_u32(c).expect("valid"), b as u8))
        .collect()
}

impl Tokenizer {
    /// Read `tokenizer.json`.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("tokenizer.json: {e}"))?;
        let dec = byte_decoder();
        let mut bytes = HashMap::new();
        let vocab = v["model"]["vocab"]
            .as_object()
            .ok_or("tokenizer.json без словника (model.vocab)")?;
        for (tok, id) in vocab {
            let Some(id) = id.as_u64() else { continue };
            let b: Option<Vec<u8>> = tok.chars().map(|c| dec.get(&c).copied()).collect();
            if let Some(b) = b {
                bytes.insert(id as u32, b);
            }
        }
        let mut added: HashMap<String, u32> = HashMap::new();
        for t in v["added_tokens"].as_array().into_iter().flatten() {
            if let (Some(c), Some(id)) = (t["content"].as_str(), t["id"].as_u64()) {
                added.insert(c.to_string(), id as u32);
                bytes.remove(&(id as u32));
            }
        }
        let get = |k: &str| added.get(k).copied();
        let need = |k: &str| get(k).ok_or_else(|| format!("у tokenizer.json немає {k}"));
        let start = need("<|startoftranscript|>")?;
        let translate = need("<|translate|>")?;
        let no_timestamps = need("<|notimestamps|>")?;
        let mut languages: Vec<(String, u32)> = added
            .iter()
            .filter(|(_, &id)| id > start && id < translate)
            .filter_map(|(c, &id)| {
                c.strip_prefix("<|")
                    .and_then(|r| r.strip_suffix("|>"))
                    .map(|code| (code.to_string(), id))
            })
            .collect();
        languages.sort_by_key(|(_, id)| *id);
        let special = Special {
            end: need("<|endoftext|>")?,
            start,
            transcribe: need("<|transcribe|>")?,
            translate,
            start_of_prev: get("<|startofprev|>"),
            start_of_lm: get("<|startoflm|>"),
            no_speech: get("<|nospeech|>").or_else(|| get("<|nocaptions|>")),
            no_timestamps,
            timestamp_begin: no_timestamps + 1,
            languages,
        };
        let space = vocab.get("Ġ").and_then(Value::as_u64).map(|i| i as u32);
        Ok(Self {
            bytes,
            special,
            space,
        })
    }

    /// The token of a language code.
    pub fn language(&self, code: &str) -> Option<u32> {
        self.special
            .languages
            .iter()
            .find(|(c, _)| c == code)
            .map(|(_, id)| *id)
    }

    /// The language code of a token.
    pub fn language_code(&self, id: u32) -> Option<&str> {
        self.special
            .languages
            .iter()
            .find(|(_, t)| *t == id)
            .map(|(c, _)| c.as_str())
    }

    pub fn is_timestamp(&self, id: u32) -> bool {
        id >= self.special.timestamp_begin
    }

    /// Seconds of a timestamp token.
    pub fn seconds(&self, id: u32) -> f64 {
        f64::from(id - self.special.timestamp_begin) * 0.02
    }

    /// The text of ordinary tokens (special and timestamp tokens are left out).
    pub fn decode(&self, ids: &[u32]) -> String {
        let mut out = Vec::new();
        for id in ids {
            if *id >= self.special.end {
                continue;
            }
            if let Some(b) = self.bytes.get(id) {
                out.extend_from_slice(b);
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> String {
        crate::stand_in::tokenizer_json()
    }

    #[test]
    fn specials_languages_and_text() {
        let t = Tokenizer::from_json(&sample()).unwrap();
        assert_eq!(t.special.start, 50258);
        assert_eq!(t.language("uk"), Some(50260));
        assert_eq!(t.language_code(50261), Some("ru"));
        assert_eq!(t.special.no_timestamps, 50267);
        assert_eq!(t.special.timestamp_begin, 50268);
        assert_eq!(t.special.no_speech, Some(50266));
        assert!((t.seconds(50268 + 150) - 3.0).abs() < 1e-9);
        assert_eq!(
            t.decode(&[50258, 0, 1, 2, 50268, 3, 4, 5]),
            "Привіт світ. Як справи?"
        );
        assert_eq!(t.space, Some(6));
    }
}
