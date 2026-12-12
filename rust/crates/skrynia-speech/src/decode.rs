//! From sound to sentences with times: Whisper's way of reading a long recording window by window
//! (greedy decoding with its timestamp rules, the language found on the first window, silence skipped),
//! then paragraphs at long pauses.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::engine::SpeechEngine;
use crate::mel::{Mel, RATE, WINDOW};
use crate::tokens::Tokenizer;

/// How a recording is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The language, or `None` to find it on the first window.
    pub language: Option<String>,
    /// Tokens read in one window at most.
    pub max_tokens: usize,
    /// A window is silence when the model says "no speech" with this probability or more…
    pub no_speech: f32,
    /// …and its text has an average log-probability under this.
    pub logprob: f32,
    /// Temperatures tried in turn when a window reads badly (repeats itself or is unsure): 0 is the
    /// model's best guess, above it a bit of chance helps it out of a loop.
    pub temperatures: Vec<f32>,
    /// Text that compresses more than this (zlib) repeats itself: try again.
    pub compression: f32,
    /// A pause this long (seconds) starts a new paragraph.
    pub paragraph_pause: f64,
    /// A paragraph this long (characters) ends at the next end of a sentence.
    pub paragraph_chars: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            language: None,
            max_tokens: 224,
            no_speech: 0.6,
            logprob: -1.0,
            temperatures: vec![0.0, 0.2, 0.4, 0.6, 0.8, 1.0],
            compression: 2.4,
            paragraph_pause: 2.0,
            paragraph_chars: 400,
        }
    }
}

/// One phrase with its time.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// The average log-probability of its tokens (0 is sure; under −1 is doubtful).
    pub logprob: f32,
    /// Who said it: an index into [`Transcript::speakers`], once voices were told apart.
    pub speaker: Option<usize>,
}

/// What was said in a recording.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub language: Option<String>,
    pub language_probability: f32,
    pub duration: f64,
    pub segments: Vec<Segment>,
    /// Indices into `segments`, one list for each paragraph.
    pub paragraphs: Vec<Vec<usize>>,
    /// The voices told apart ([`crate::speakers`]), in the order they first speak; empty when not done.
    pub speakers: Vec<crate::speakers::Speaker>,
}

/// Why reading stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Stopped,
    /// The model failed (not the recording).
    Engine(String),
}

fn log_softmax(v: &[f32]) -> Vec<f32> {
    let m = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let s: f32 = v.iter().map(|x| (x - m).exp()).sum::<f32>().ln() + m;
    v.iter().map(|x| x - s).collect()
}

fn log_sum_exp(v: &[f32]) -> f32 {
    let m = v.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if m == f32::NEG_INFINITY {
        return m;
    }
    v.iter().map(|x| (x - m).exp()).sum::<f32>().ln() + m
}

fn argmax(v: &[f32]) -> usize {
    let mut best = 0;
    for (i, x) in v.iter().enumerate() {
        if *x > v[best] {
            best = i;
        }
    }
    best
}

/// Whisper's rules on the scores of the next token: no special tokens, no blank start, timestamps in
/// pairs and never going back, the first token a timestamp within the first second.
pub fn apply_rules(logits: &mut [f32], sampled: &[u32], tk: &Tokenizer) {
    let s = &tk.special;
    let n = logits.len();
    let mut kill = |i: u32| {
        if (i as usize) < n {
            logits[i as usize] = f32::NEG_INFINITY;
        }
    };
    for t in [s.no_timestamps, s.start, s.translate, s.transcribe]
        .into_iter()
        .chain(s.start_of_prev)
        .chain(s.start_of_lm)
        .chain(s.no_speech)
        .chain(s.languages.iter().map(|(_, id)| *id))
    {
        kill(t);
    }
    if sampled.is_empty() {
        kill(s.end);
        if let Some(sp) = tk.space {
            kill(sp);
        }
    }
    let tb = s.timestamp_begin as usize;
    let end = s.end as usize;
    let tb = tb.min(n);
    let last_ts = sampled.last().is_some_and(|t| tk.is_timestamp(*t));
    let penult_ts = sampled.len() < 2 || tk.is_timestamp(sampled[sampled.len() - 2]);
    if last_ts {
        if penult_ts {
            logits[tb..].fill(f32::NEG_INFINITY);
        } else {
            logits[..end.min(n)].fill(f32::NEG_INFINITY);
        }
    }
    if let Some(&last) = sampled.iter().rev().find(|t| tk.is_timestamp(**t)) {
        let floor = if last_ts && !penult_ts {
            last
        } else {
            last + 1
        } as usize;
        logits[tb..floor.min(n)].fill(f32::NEG_INFINITY);
    }
    if sampled.is_empty() {
        logits[..tb].fill(f32::NEG_INFINITY);
        // the first timestamp within the first second
        let max = (tb + 50 + 1).min(n);
        logits[max..].fill(f32::NEG_INFINITY);
    }
    let lp = log_softmax(logits);
    let ts = log_sum_exp(&lp[tb..]);
    let text = lp[..tb].iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if ts > text {
        logits[..tb].fill(f32::NEG_INFINITY);
    }
}

/// What one window gave.
struct Window {
    tokens: Vec<u32>,
    logprobs: Vec<f32>,
    no_speech: f32,
}

/// A small fixed-seed random source, so that the same recording reads the same way every time.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// How much the text compresses: Whisper's sign of a window stuck repeating itself.
pub fn compression_ratio(text: &str) -> f32 {
    use std::io::Write;
    if text.is_empty() {
        return 0.0;
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let packed = z
        .write_all(text.as_bytes())
        .and_then(|()| z.finish())
        .map_or(1, |v| v.len());
    text.len() as f32 / packed.max(1) as f32
}

fn pick(row: &[f32], temperature: f32, rng: &mut Rng) -> usize {
    if temperature <= 0.0 {
        return argmax(row);
    }
    let scaled: Vec<f32> = row.iter().map(|x| x / temperature).collect();
    let lp = log_softmax(&scaled);
    let mut r = rng.next();
    for (i, v) in lp.iter().enumerate() {
        r -= v.exp();
        if r <= 0.0 {
            return i;
        }
    }
    argmax(row)
}

/// One pass over a window at one temperature, starting from the scores after the prompt.
#[allow(clippy::too_many_arguments)]
fn sample(
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    prompt: &[u32],
    first: Vec<f32>,
    temperature: f32,
    rng: &mut Rng,
    opt: &Options,
    stop: &AtomicBool,
) -> Result<(Vec<u32>, Vec<f32>), Error> {
    let end = tk.special.end;
    let mut tokens = prompt.to_vec();
    let (mut sampled, mut logprobs) = (Vec::new(), Vec::new());
    let mut row = first;
    for _ in 0..opt.max_tokens {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        apply_rules(&mut row, &sampled, tk);
        let lp = log_softmax(&row);
        let next = pick(&row, temperature, rng) as u32;
        logprobs.push(lp[next as usize]);
        if next == end {
            break;
        }
        sampled.push(next);
        tokens.push(next);
        row = engine
            .logits(&tokens, tokens.len() - 1)
            .map_err(Error::Engine)?
            .pop()
            .ok_or_else(|| Error::Engine("модель не дала оцінок".into()))?;
    }
    Ok((sampled, logprobs))
}

#[allow(clippy::too_many_arguments)]
fn decode_window(
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    prompt: &[u32],
    first_rows: Vec<Vec<f32>>,
    opt: &Options,
    seed: u64,
    stop: &AtomicBool,
) -> Result<Window, Error> {
    let mut rows = first_rows;
    let done = rows.len();
    rows.extend(engine.logits(prompt, done).map_err(Error::Engine)?);
    let no_speech = tk
        .special
        .no_speech
        .and_then(|ns| rows.first().map(|r| log_softmax(r)[ns as usize].exp()))
        .unwrap_or(0.0);
    let first = rows
        .pop()
        .ok_or_else(|| Error::Engine("модель не дала оцінок".into()))?;
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
    let temperatures = if opt.temperatures.is_empty() {
        &[0.0][..]
    } else {
        &opt.temperatures[..]
    };
    let mut best = None;
    for &t in temperatures {
        let (tokens, logprobs) = sample(engine, tk, prompt, first.clone(), t, &mut rng, opt, stop)?;
        let text = tk.decode(&tokens);
        let repeats = compression_ratio(&text) > opt.compression;
        let unsure = avg(&logprobs) < opt.logprob;
        let silent = no_speech > opt.no_speech;
        best = Some(Window {
            tokens,
            logprobs,
            no_speech,
        });
        if silent || !(repeats || unsure) {
            break;
        }
    }
    Ok(best.expect("at least one temperature"))
}

fn avg(v: &[f32]) -> f32 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<f32>() / v.len() as f32
    }
}

/// Read a whole recording (16 kHz mono samples).
pub fn transcribe(
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    samples: &[f32],
    opt: &Options,
    stop: &AtomicBool,
    mut progress: impl FnMut(f64),
) -> Result<Transcript, Error> {
    let mel = Mel::new(engine.n_mels());
    let s = &tk.special;
    let total = samples.len();
    let duration = total as f64 / RATE as f64;
    let mut language = opt.language.clone();
    let mut language_probability = if language.is_some() { 1.0 } else { 0.0 };
    let mut segments: Vec<Segment> = Vec::new();
    let mut seek = 0usize;
    while seek < total {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        let size = (total - seek).min(WINDOW);
        // under a fifth of a second left: nothing to read
        if size < RATE / 5 {
            break;
        }
        let spec = mel.spectrogram(&samples[seek..seek + size]);
        engine.encode(&spec).map_err(Error::Engine)?;
        let mut first_rows = Vec::new();
        if language.is_none() && !s.languages.is_empty() {
            let rows = engine.logits(&[s.start], 0).map_err(Error::Engine)?;
            let lp = log_softmax(&rows[0]);
            let ids: Vec<u32> = s.languages.iter().map(|(_, id)| *id).collect();
            let scores: Vec<f32> = ids.iter().map(|id| lp[*id as usize]).collect();
            let best = argmax(&scores);
            let total = log_sum_exp(&scores);
            language_probability = (scores[best] - total).exp();
            language = tk.language_code(ids[best]).map(str::to_string);
            first_rows = rows;
        }
        let lang = language
            .as_deref()
            .and_then(|c| tk.language(c))
            .unwrap_or(s.languages.first().map_or(s.start + 1, |l| l.1));
        let prompt = [s.start, lang, s.transcribe];
        let w = decode_window(engine, tk, &prompt, first_rows, opt, seek as u64, stop)?;
        let offset = seek as f64 / RATE as f64;
        let window_seconds = size as f64 / RATE as f64;
        if w.no_speech >= opt.no_speech && avg(&w.logprobs) < opt.logprob {
            seek += size;
            progress((seek as f64 / RATE as f64).min(duration));
            continue;
        }
        let toks = &w.tokens;
        let is_ts: Vec<bool> = toks.iter().map(|t| tk.is_timestamp(*t)).collect();
        let single_end = toks.len() >= 2 && !is_ts[toks.len() - 2] && is_ts[toks.len() - 1];
        let mut cuts: Vec<usize> = (1..toks.len())
            .filter(|&i| is_ts[i - 1] && is_ts[i])
            .collect();
        let mut push = |start: f64, end: f64, ids: &[u32], lps: &[f32]| {
            let text = tk.decode(ids).trim().to_string();
            if !text.is_empty() {
                segments.push(Segment {
                    start: (offset + start).min(duration),
                    end: (offset + end).min(duration).max(offset + start),
                    text,
                    logprob: avg(lps),
                    speaker: None,
                });
            }
        };
        let before = seek;
        if !cuts.is_empty() {
            if single_end {
                cuts.push(toks.len());
            }
            let mut last = 0;
            for &cut in &cuts {
                let part = &toks[last..cut];
                push(
                    tk.seconds(part[0]),
                    tk.seconds(part[part.len() - 1]),
                    part,
                    &w.logprobs[last..cut],
                );
                last = cut;
            }
            if single_end {
                seek += size;
            } else {
                let pos = (toks[last - 1] - s.timestamp_begin) as usize;
                seek += pos * 2 * crate::mel::HOP;
            }
        } else {
            let end = toks
                .iter()
                .rev()
                .find(|t| tk.is_timestamp(**t))
                .filter(|t| **t != s.timestamp_begin)
                .map_or(window_seconds, |t| tk.seconds(*t));
            // one phrase; unlike Whisper, it starts at its own first time, not at the window's start
            let start = toks
                .first()
                .filter(|t| tk.is_timestamp(**t))
                .map_or(0.0, |t| tk.seconds(*t));
            push(start, end, toks, &w.logprobs);
            seek += size;
        }
        if seek <= before {
            seek = before + size;
        }
        progress((seek as f64 / RATE as f64).min(duration));
    }
    let paragraphs = paragraphs(&segments, opt);
    Ok(Transcript {
        language,
        language_probability,
        duration,
        segments,
        paragraphs,
        speakers: Vec::new(),
    })
}

/// Paragraphs: a new one when another voice speaks, after a long pause, or at the end of a sentence once
/// the paragraph is long.
pub fn paragraphs(segments: &[Segment], opt: &Options) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut chars = 0;
    for (i, seg) in segments.iter().enumerate() {
        let new = match i.checked_sub(1).map(|p| &segments[p]) {
            None => true,
            Some(prev) => {
                (seg.speaker.is_some() && prev.speaker.is_some() && seg.speaker != prev.speaker)
                    || seg.start - prev.end >= opt.paragraph_pause
                    || (chars >= opt.paragraph_chars && prev.text.ends_with(['.', '!', '?', '…']))
            }
        };
        if new {
            out.push(Vec::new());
            chars = 0;
        }
        chars += seg.text.chars().count();
        out.last_mut().expect("pushed").push(i);
    }
    out
}

fn round(v: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (v * k).round() / k
}

impl Transcript {
    /// The text: phrases of a paragraph joined by spaces, paragraphs by an empty line.
    pub fn text(&self) -> String {
        self.paragraphs
            .iter()
            .map(|p| {
                p.iter()
                    .map(|i| self.segments[*i].text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The form kept in `results.data` (step `speech`).
    pub fn to_json(&self) -> Value {
        json!({
            "language": self.language,
            "language_probability": round(f64::from(self.language_probability), 3),
            "duration": round(self.duration, 2),
            "segments": self.segments.iter().map(|s| json!({
                "start": round(s.start, 2),
                "end": round(s.end, 2),
                "text": s.text,
                "logprob": round(f64::from(s.logprob), 3),
                "speaker": s.speaker,
            })).collect::<Vec<_>>(),
            "paragraphs": self.paragraphs,
            "speakers": self.speakers.iter().map(|v| v.to_json()).collect::<Vec<_>>(),
            "text": self.text(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand_in::{ts, Said, Scripted};

    fn tk() -> Tokenizer {
        Tokenizer::from_json(&crate::stand_in::tokenizer_json()).unwrap()
    }

    fn said(tokens: &[u32]) -> Said {
        Said {
            tries: vec![tokens.to_vec()],
            silent: false,
        }
    }

    fn run(engine: &mut Scripted, seconds: f64, opt: &Options) -> Transcript {
        let samples = vec![0f32; (seconds * RATE as f64) as usize];
        transcribe(
            engine,
            &tk(),
            &samples,
            opt,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap()
    }

    fn spans(t: &Transcript) -> Vec<(f64, f64, &str)> {
        t.segments
            .iter()
            .map(|s| {
                (
                    (s.start * 100.0).round() / 100.0,
                    (s.end * 100.0).round() / 100.0,
                    s.text.as_str(),
                )
            })
            .collect()
    }

    #[test]
    fn phrases_get_times_and_a_long_pause_starts_a_paragraph() {
        let mut e = Scripted::new(vec![
            // ends on a single timestamp: the whole window is read
            said(&[ts(0.0), 0, 1, 2, ts(2.4), ts(3.0), 3, 4, 5, ts(7.0)]),
            said(&[ts(0.0), 7, ts(1.0)]),
        ]);
        let t = run(&mut e, 40.0, &Options::default());
        assert_eq!(e.encoded, 2);
        assert_eq!(t.language.as_deref(), Some("uk"));
        assert!(t.language_probability > 0.99);
        assert_eq!(
            spans(&t),
            [
                (0.0, 2.4, "Привіт світ."),
                (3.0, 7.0, "Як справи?"),
                (30.0, 31.0, "Добре")
            ]
        );
        assert_eq!(t.paragraphs, [vec![0, 1], vec![2]]);
        assert_eq!(t.text(), "Привіт світ. Як справи?\n\nДобре");
        let j = t.to_json();
        assert_eq!(j["segments"][1]["start"], 3.0);
        assert_eq!(j["text"], t.text());
    }

    #[test]
    fn an_unfinished_phrase_is_read_again_from_its_start() {
        let mut e = Scripted::new(vec![
            // "Як справи" has no closing time: the next window starts at 2.4 s
            said(&[ts(0.0), 0, 1, 2, ts(2.4), ts(2.6), 3, 4]),
            said(&[ts(0.0), 3, 4, 5, ts(2.0)]),
        ]);
        let t = run(&mut e, 10.0, &Options::default());
        assert_eq!(
            spans(&t),
            [(0.0, 2.4, "Привіт світ."), (2.4, 4.4, "Як справи?")]
        );
        assert_eq!(t.paragraphs, [vec![0, 1]]);
    }

    #[test]
    fn silence_is_skipped_and_a_given_language_is_not_looked_for() {
        let silent = Said {
            tries: vec![vec![ts(0.0)]],
            silent: true,
        };
        let mut e = Scripted::new(vec![silent, said(&[ts(1.0), 7, ts(3.0)])]);
        e.language = 50259; // the model would say English
        let opt = Options {
            language: Some("uk".into()),
            ..Options::default()
        };
        let t = run(&mut e, 45.0, &opt);
        assert_eq!(t.language.as_deref(), Some("uk"));
        assert_eq!(spans(&t), [(31.0, 33.0, "Добре")]);
    }

    #[test]
    fn a_window_stuck_repeating_is_read_again_with_a_little_chance() {
        let stuck: Vec<u32> = std::iter::once(ts(0.0))
            .chain([0, 1].iter().copied().cycle().take(300))
            .collect();
        let mut e = Scripted::new(vec![Said {
            tries: vec![stuck, vec![ts(0.0), 0, 1, 2, ts(1.5)]],
            silent: false,
        }]);
        let t = run(&mut e, 5.0, &Options::default());
        assert_eq!(spans(&t), [(0.0, 1.5, "Привіт світ.")]);
        assert!(compression_ratio(&"Привіт світ".repeat(50)) > 2.4);
        assert!(compression_ratio("Привіт світ. Як справи?") < 2.4);
    }

    #[test]
    fn whispers_timestamp_rules() {
        let tk = tk();
        let n = crate::stand_in::VOCAB;
        // the first token is a timestamp within the first second
        let mut row = vec![0f32; n];
        row[0] = 50.0;
        apply_rules(&mut row, &[], &tk);
        let ok: Vec<usize> = (0..n).filter(|i| row[*i].is_finite()).collect();
        assert_eq!(
            ok,
            (ts(0.0) as usize..=ts(1.0) as usize).collect::<Vec<_>>()
        );
        // after text and a timestamp: another timestamp, not earlier, or the end
        let mut row = vec![0f32; n];
        row[crate::stand_in::END as usize] = 50.0;
        apply_rules(&mut row, &[ts(0.0), 0, ts(1.0)], &tk);
        assert!(row[0].is_infinite() && row[crate::stand_in::END as usize].is_finite());
        assert!(row[ts(0.5) as usize].is_infinite() && row[ts(1.0) as usize].is_finite());
        // after two timestamps: text (or the end)
        let mut row = vec![0f32; n];
        row[1] = 20.0;
        apply_rules(&mut row, &[ts(0.0), 0, ts(1.0), ts(1.2)], &tk);
        assert!(row[ts(2.0) as usize].is_infinite() && row[1].is_finite());
        // timestamps together likelier than any word: a timestamp it is
        let mut row = vec![0f32; n];
        row[0] = 5.0;
        apply_rules(&mut row, &[ts(0.0), 0], &tk);
        assert!(row[0].is_infinite());
    }

    #[test]
    fn paragraphs_also_end_after_a_long_one_at_a_sentence() {
        let seg = |start: f64, text: &str| Segment {
            start,
            end: start + 1.0,
            text: text.into(),
            logprob: 0.0,
            speaker: None,
        };
        let opt = Options {
            paragraph_chars: 10,
            ..Options::default()
        };
        let segs = [
            seg(0.0, "Довге речення тут."),
            seg(1.0, "Ще одне,"),
            seg(2.0, "і кінець."),
            seg(10.0, "Після паузи."),
        ];
        assert_eq!(paragraphs(&segs, &opt), [vec![0], vec![1, 2], vec![3]]);
    }
}
