//! The core of the dictation window: speak, and the words appear at once; a moment later the accurate
//! text takes their place.
//!
//! The interface (the Tauri shell, later) takes the microphone and sends 16 kHz mono samples here as they
//! come; it never waits on the reading. What comes back are [`Event`]s:
//!
//! - [`Event::Draft`]: the quick reading of what is being said now (a fast model, no second tries), every
//!   second or so while there is speech. Each draft replaces the one before.
//! - [`Event::Final`]: a finished phrase, read again with the accurate model (or the same model with all of
//!   Whisper's second tries) once the speaker pauses, or every [`Options::max_chunk`] seconds of
//!   unbroken speech. A final replaces the draft of the same stretch; the draft of what follows comes
//!   after it.
//!
//! The language is found on the first phrase (or given) and kept, so the text does not switch languages
//! half way. [`Dictation`] does the work step by step and is tested on its own; [`spawn`] runs it on its
//! own thread with channels both ways, so the interface only ever sends samples and reads events.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use crate::decode::{self, transcribe, Segment};
use crate::engine::SpeechEngine;
use crate::mel::RATE;
use crate::tokens::Tokenizer;

/// How dictation listens.
#[derive(Debug, Clone)]
pub struct Options {
    /// A draft at most this often (seconds of new sound).
    pub draft_every: f64,
    /// A pause this long (seconds) ends a phrase.
    pub pause: f64,
    /// Unbroken speech is finished in pieces of about this many seconds.
    pub max_chunk: f64,
    /// Sound louder than this (root mean square, 1 = full scale) is speech.
    pub speech_level: f32,
    /// How the accurate pass reads (the language, second tries, paragraphs).
    pub decode: decode::Options,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            draft_every: 1.0,
            pause: 0.7,
            max_chunk: 20.0,
            speech_level: 0.01,
            decode: decode::Options::default(),
        }
    }
}

/// What dictation tells the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The quick reading of what is being said, from `start` (seconds since dictation began); replaces the
    /// draft before.
    Draft { start: f64, text: String },
    /// A finished phrase (times in seconds since dictation began); replaces the draft of its stretch.
    Final(Segment),
    /// The model failed on a stretch of sound (that stretch is dropped, dictation goes on).
    Error(String),
    /// Dictation ended after [`Msg::Finish`] (or when the interface went away).
    Finished,
}

/// A speech model that can be moved to dictation's thread.
pub type Engine = Box<dyn SpeechEngine + Send>;

/// 30 ms frames for telling speech from silence.
const FRAME: usize = RATE * 30 / 1000;
/// Sound kept before speech and after it (seconds).
const PAD: f64 = 0.2;

fn secs(n: usize) -> f64 {
    n as f64 / RATE as f64
}

fn samples(s: f64) -> usize {
    (s * RATE as f64).round() as usize
}

/// Dictation, step by step.
pub struct Dictation {
    fast: Engine,
    accurate: Option<Engine>,
    tk: Tokenizer,
    opt: Options,
    /// Sound not yet finished; `offset` samples came before it.
    buf: Vec<f32>,
    offset: usize,
    /// How much of `buf` was checked for speech; where speech in it starts and ends.
    checked: usize,
    speech: Option<(usize, usize)>,
    /// New sound since the last draft, and where speech ended at that draft.
    since_draft: usize,
    drafted_to: usize,
    stop: AtomicBool,
}

impl Dictation {
    /// `fast` gives the drafts; `accurate` the final text (the fast model, with second tries, when there
    /// is no other).
    pub fn new(fast: Engine, accurate: Option<Engine>, tk: Tokenizer, opt: Options) -> Self {
        Self {
            fast,
            accurate,
            tk,
            opt,
            buf: Vec::new(),
            offset: 0,
            checked: 0,
            speech: None,
            since_draft: 0,
            drafted_to: 0,
            stop: AtomicBool::new(false),
        }
    }

    /// The language dictation reads in, once it is known.
    pub fn language(&self) -> Option<&str> {
        self.opt.decode.language.as_deref()
    }

    /// Hear more sound; what it changed.
    pub fn push(&mut self, sound: &[f32]) -> Vec<Event> {
        self.buf.extend_from_slice(sound);
        self.since_draft += sound.len();
        let mut out = Vec::new();
        // frame by frame, so a pause inside sound that came all at once still ends its phrase
        while self.checked + FRAME <= self.buf.len() {
            let f = &self.buf[self.checked..self.checked + FRAME];
            let rms = (f.iter().map(|x| x * x).sum::<f32>() / FRAME as f32).sqrt();
            let end = self.checked + FRAME;
            if rms > self.opt.speech_level {
                self.speech = Some(self.speech.map_or((self.checked, end), |(s, _)| (s, end)));
            }
            self.checked = end;
            if let Some((_, said)) = self.speech {
                if end - said >= samples(self.opt.pause) {
                    let cut = (said + samples(PAD)).min(end);
                    self.finish_to(cut, &mut out);
                }
            }
        }
        match self.speech {
            Some(_) if self.buf.len() >= samples(self.opt.max_chunk) => self.finish_part(&mut out),
            Some((_, end))
                if self.since_draft >= samples(self.opt.draft_every) && end > self.drafted_to =>
            {
                self.draft(&mut out)
            }
            Some(_) => {}
            None => {
                // only silence: keep a little of it, for the start of the next word
                if self.buf.len() > samples(2.0) {
                    let drop = self.checked.saturating_sub(samples(PAD));
                    self.drop_front(drop);
                }
            }
        }
        out
    }

    /// The speaker stopped: finish what was said.
    pub fn finish(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        if self.speech.is_some() {
            let len = self.buf.len();
            self.finish_to(len, &mut out);
        }
        out
    }

    fn drop_front(&mut self, n: usize) {
        let n = n.min(self.buf.len());
        self.buf.drain(..n);
        self.offset += n;
        self.checked = self.checked.saturating_sub(n);
        self.speech = self
            .speech
            .and_then(|(s, e)| (e > n).then(|| (s.saturating_sub(n), e - n)));
        self.drafted_to = self.drafted_to.saturating_sub(n);
    }

    fn read(&mut self, upto: usize, accurate: bool) -> Result<decode::Transcript, String> {
        let mut opt = self.opt.decode.clone();
        let engine: &mut dyn SpeechEngine = if accurate {
            match &mut self.accurate {
                Some(e) => e.as_mut(),
                None => self.fast.as_mut(),
            }
        } else {
            opt.temperatures = vec![0.0];
            self.fast.as_mut()
        };
        match transcribe(
            engine,
            &self.tk,
            &self.buf[..upto],
            &opt,
            &self.stop,
            |_| {},
        ) {
            Ok(t) => {
                if self.opt.decode.language.is_none() && accurate {
                    self.opt.decode.language.clone_from(&t.language);
                }
                Ok(t)
            }
            Err(decode::Error::Engine(e)) => Err(e),
            Err(decode::Error::Stopped) => Err("зупинено".into()),
        }
    }

    fn draft(&mut self, out: &mut Vec<Event>) {
        let len = self.buf.len();
        self.since_draft = 0;
        self.drafted_to = self.speech.map_or(0, |s| s.1);
        match self.read(len, false) {
            Ok(t) => out.push(Event::Draft {
                start: secs(self.offset),
                text: t.text().replace("\n\n", " "),
            }),
            Err(e) => out.push(Event::Error(e)),
        }
    }

    fn emit(&self, t: &decode::Transcript, upto: Option<usize>, out: &mut Vec<Event>) {
        let base = secs(self.offset);
        for s in t.segments.iter().take(upto.unwrap_or(usize::MAX)) {
            out.push(Event::Final(Segment {
                start: base + s.start,
                end: base + s.end,
                ..s.clone()
            }));
        }
    }

    /// Finish the sound up to `cut`: read it with the accurate model, the phrases are final.
    fn finish_to(&mut self, cut: usize, out: &mut Vec<Event>) {
        match self.read(cut, true) {
            Ok(t) => self.emit(&t, None, out),
            Err(e) => out.push(Event::Error(e)),
        }
        self.drop_front(cut);
        self.speech = None;
        self.since_draft = 0;
        self.drafted_to = 0;
    }

    /// Long unbroken speech: every phrase but the last is final; the last is read again with what follows.
    fn finish_part(&mut self, out: &mut Vec<Event>) {
        let len = self.buf.len();
        match self.read(len, true) {
            Ok(t) if t.segments.len() >= 2 => {
                let last = t.segments.last().expect("two");
                let keep = samples(last.start).min(len);
                self.emit(&t, Some(t.segments.len() - 1), out);
                self.drop_front(keep);
                // what is left gets a fresh draft
                self.since_draft = samples(self.opt.draft_every);
                self.drafted_to = 0;
            }
            Ok(t) => {
                self.emit(&t, None, out);
                self.drop_front(len);
                self.speech = None;
                self.since_draft = 0;
                self.drafted_to = 0;
            }
            Err(e) => {
                out.push(Event::Error(e));
                self.drop_front(len);
                self.speech = None;
            }
        }
    }
}

/// What the interface sends to dictation's thread.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// 16 kHz mono samples, as they come from the microphone.
    Sound(Vec<f32>),
    /// The speaker stopped dictating: finish and end.
    Finish,
}

/// Run dictation on its own thread. Sending never waits; sound that arrives while a reading runs is taken
/// together afterwards, so dictation never falls behind by more than one reading.
pub fn spawn(mut d: Dictation) -> (Sender<Msg>, Receiver<Event>, JoinHandle<()>) {
    let (to_core, inbox) = mpsc::channel::<Msg>();
    let (outbox, to_ui) = mpsc::channel::<Event>();
    let handle = std::thread::spawn(move || {
        let send = |events: Vec<Event>| events.into_iter().all(|e| outbox.send(e).is_ok());
        while let Ok(first) = inbox.recv() {
            let mut sound = Vec::new();
            let mut finish = false;
            for m in std::iter::once(first).chain(inbox.try_iter()) {
                match m {
                    Msg::Sound(s) => sound.extend(s),
                    Msg::Finish => finish = true,
                }
            }
            // the interface went away, or the speaker stopped
            if (!sound.is_empty() && !send(d.push(&sound))) || finish {
                break;
            }
        }
        let _ = send(d.finish());
        let _ = outbox.send(Event::Finished);
    });
    (to_core, to_ui, handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand_in::{tokenizer_json, tone, ts, Said, Scripted};

    fn says(tokens: &[u32]) -> Said {
        Said {
            tries: vec![tokens.to_vec()],
            silent: false,
        }
    }

    fn tk() -> Tokenizer {
        Tokenizer::from_json(&tokenizer_json()).unwrap()
    }

    fn engines() -> (Engine, Engine) {
        // drafts: «Привіт», «Привіт світ» (twice: the second hears the last words), then «Як»; finals:
        // «Привіт світ.», then «Як справи?»
        let fast = Scripted::new(vec![
            says(&[ts(0.0), 0, ts(1.0)]),
            says(&[ts(0.0), 0, 1, ts(2.0)]),
            says(&[ts(0.0), 0, 1, ts(2.4)]),
            says(&[ts(0.8), 3, ts(1.5)]),
        ]);
        let accurate = Scripted::new(vec![
            says(&[ts(0.0), 0, 1, 2, ts(2.4)]),
            says(&[ts(0.8), 3, 4, 5, ts(1.8)]),
        ]);
        (Box::new(fast), Box::new(accurate))
    }

    fn sound() -> Vec<Vec<f32>> {
        // 2.5 s of speech, 1 s of silence, 1 s of speech; in half seconds
        let mut all = tone(300.0, 2.5);
        all.extend(vec![0.0; RATE]);
        all.extend(tone(300.0, 1.0));
        all.chunks(RATE / 2).map(<[f32]>::to_vec).collect()
    }

    fn expected() -> Vec<Event> {
        let cut = secs(40_320 + samples(PAD));
        vec![
            Event::Draft {
                start: 0.0,
                text: "Привіт".into(),
            },
            Event::Draft {
                start: 0.0,
                text: "Привіт світ".into(),
            },
            Event::Draft {
                start: 0.0,
                text: "Привіт світ".into(),
            },
            Event::Final(Segment {
                start: 0.0,
                end: 2.4,
                text: "Привіт світ.".into(),
                logprob: 0.0,
                speaker: None,
            }),
            Event::Draft {
                start: cut,
                text: "Як".into(),
            },
            Event::Final(Segment {
                start: cut + 0.8,
                // a time past the end of the sound is the end
                end: 4.5,
                text: "Як справи?".into(),
                logprob: 0.0,
                speaker: None,
            }),
        ]
    }

    fn close(a: &[Event], b: &[Event]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(x, y)| match (x, y) {
                (Event::Final(p), Event::Final(q)) => {
                    p.text == q.text
                        && (p.start - q.start).abs() < 1e-6
                        && (p.end - q.end).abs() < 1e-6
                }
                (Event::Draft { start: s, text: t }, Event::Draft { start: u, text: v }) => {
                    t == v && (s - u).abs() < 1e-6
                }
                _ => x == y,
            })
    }

    #[test]
    fn drafts_while_speaking_finals_after_a_pause() {
        let (fast, accurate) = engines();
        let mut d = Dictation::new(fast, Some(accurate), tk(), Options::default());
        let mut got = Vec::new();
        for (i, chunk) in sound().iter().enumerate() {
            let ev = d.push(chunk);
            if i == 6 {
                // 3.5 s: 1 s after speech stopped, the first phrase is final
                assert!(matches!(ev.as_slice(), [Event::Final(_)]), "{ev:?}");
            }
            got.extend(ev);
        }
        got.extend(d.finish());
        assert!(close(&got, &expected()), "{got:#?}");
        // the language of the first phrase is kept for the rest
        assert_eq!(d.language(), Some("uk"));
    }

    #[test]
    fn silence_alone_says_nothing_and_is_not_kept() {
        let (fast, accurate) = engines();
        let mut d = Dictation::new(fast, Some(accurate), tk(), Options::default());
        for _ in 0..20 {
            assert!(d.push(&vec![0.0; RATE / 2]).is_empty());
        }
        assert!(d.buf.len() < samples(2.5));
        assert_eq!(secs(d.offset + d.buf.len()), 10.0);
        assert!(d.finish().is_empty());
    }

    #[test]
    fn long_speech_is_finished_in_pieces() {
        let fast = Scripted::new(vec![says(&[ts(0.0), 0, ts(1.0)])]);
        // the reading of 20 s: two phrases; the last is read again with what follows
        let accurate = Scripted::new(vec![
            says(&[ts(0.0), 0, 1, 2, ts(12.0), ts(12.0), 3, 4, ts(20.0)]),
            says(&[ts(0.0), 3, 4, 5, ts(9.0)]),
        ]);
        let opt = Options {
            draft_every: 100.0,
            ..Options::default()
        };
        let mut d = Dictation::new(Box::new(fast), Some(Box::new(accurate)), tk(), opt);
        let mut got = Vec::new();
        for chunk in tone(300.0, 21.0).chunks(RATE) {
            got.extend(d.push(chunk));
        }
        got.extend(d.finish());
        let finals: Vec<(f64, &str)> = got
            .iter()
            .filter_map(|e| match e {
                Event::Final(s) => Some((s.start, s.text.as_str())),
                _ => None,
            })
            .collect();
        assert_eq!(finals, [(0.0, "Привіт світ."), (12.0, "Як справи?")]);
    }

    #[test]
    fn on_its_own_thread() {
        let (fast, accurate) = engines();
        let (tx, rx, handle) = spawn(Dictation::new(
            fast,
            Some(accurate),
            tk(),
            Options::default(),
        ));
        for chunk in sound() {
            tx.send(Msg::Sound(chunk)).unwrap();
        }
        tx.send(Msg::Finish).unwrap();
        let got: Vec<Event> = rx.iter().collect();
        handle.join().unwrap();
        assert_eq!(got.last(), Some(&Event::Finished));
        // sound sent at once is read together: fewer drafts, the same final text
        let finals: Vec<&str> = got
            .iter()
            .filter_map(|e| match e {
                Event::Final(s) => Some(s.text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(finals.join(" "), "Привіт світ. Як справи?");
    }
}
