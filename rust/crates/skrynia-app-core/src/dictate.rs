//! The dictation window's sound and session. The microphone is read on its own thread and turned into
//! 16 kHz mono (as the speech models hear); the dictation core (`skrynia_speech::dictation`) runs on
//! another, sending drafts while the user speaks and the accurate text after each pause. Stopping saves
//! the recording and its text into `<data>/Диктування`, so nothing said is lost.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{json, Value};
use skrynia_speech::decode::Segment;
use skrynia_speech::dictation::{self, Dictation, Engine, Event, Msg, Options};
use skrynia_speech::tokens::Tokenizer;
use skrynia_slices::both;
use skrynia_store::hints;

use crate::{err, Res};

/// The rate the speech models hear.
pub const RATE: u32 = 16_000;
/// The folder recordings and their text are saved in.
pub const FOLDER: &str = "Диктування";
/// The longest session kept in memory (an hour): past it the session stops by itself.
pub const MAX_SECONDS: usize = 3600;

/// Several channels to one: their average.
pub fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
        .collect()
}

/// Any rate to 16 kHz, a piece at a time: each output sample is the average of the input samples of its
/// span (which also keeps out what is too high to hear at 16 kHz); a slower input repeats its samples.
#[derive(Debug, Clone)]
pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    /// Where the next output sample ends, in input samples from the current piece's start.
    edge: f64,
    sum: f64,
    count: usize,
}

impl Resampler {
    pub fn new(from: u32) -> Self {
        let step = f64::from(from.max(1)) / f64::from(RATE);
        Resampler {
            step,
            edge: step,
            sum: 0.0,
            count: 0,
        }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 1);
        for (k, &x) in input.iter().enumerate() {
            self.sum += f64::from(x);
            self.count += 1;
            let mut first = true;
            while (k + 1) as f64 >= self.edge - 1e-9 {
                out.push(if first {
                    (self.sum / self.count as f64) as f32
                } else {
                    x
                });
                first = false;
                self.edge += self.step;
            }
            if !first {
                self.sum = 0.0;
                self.count = 0;
            }
        }
        self.edge -= input.len() as f64;
        out
    }
}

/// 16-bit mono WAV.
pub fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let data = samples.len() * 2;
    let mut b = Vec::with_capacity(44 + data);
    b.extend(b"RIFF");
    b.extend(((36 + data) as u32).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend(1u16.to_le_bytes()); // PCM
    b.extend(1u16.to_le_bytes()); // mono
    b.extend(rate.to_le_bytes());
    b.extend((rate * 2).to_le_bytes());
    b.extend(2u16.to_le_bytes());
    b.extend(16u16.to_le_bytes());
    b.extend(b"data");
    b.extend((data as u32).to_le_bytes());
    for s in samples {
        b.extend(((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
    }
    b
}

/// The samples of a 16-bit PCM WAV (as [`wav`] writes; several channels are averaged), with its rate;
/// `None` for anything else.
pub fn read_wav(bytes: &[u8]) -> Option<(Vec<f32>, u32)> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let u32_at =
        |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
    let mut at = 12;
    let mut format = None;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32_at(at + 4) as usize;
        let body = at + 8;
        if id == b"fmt " && body + 16 <= bytes.len() {
            format = Some((
                u16_at(body),
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if id == b"data" {
            let (pcm, channels, rate, bits) = format?;
            if pcm != 1 || bits != 16 || channels == 0 {
                return None;
            }
            let end = (body + len).min(bytes.len());
            let samples: Vec<f32> = bytes[body..end]
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
                .collect();
            return Some((downmix(&samples, usize::from(channels)), rate));
        }
        at = body + len + (len & 1);
    }
    None
}

fn segment_json(s: &Segment) -> Value {
    json!({"start": s.start, "end": s.end, "text": s.text})
}

/// The text of a session: one phrase a line, a blank line where the user paused for long.
pub fn text_of(finals: &[Segment]) -> String {
    let mut out = String::new();
    let mut last_end = None;
    for s in finals {
        if let Some(end) = last_end {
            out.push(if s.start - end > 3.0 { '\n' } else { ' ' });
            if s.start - end > 3.0 {
                out.push('\n');
            }
        }
        out.push_str(s.text.trim());
        last_end = Some(s.end);
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

struct Shared {
    sound: Vec<f32>,
    finals: Vec<Segment>,
    full: bool,
}

/// One dictation: feed it sound (or let the microphone do it), read its events, stop it to save.
pub struct Session {
    tx: Sender<Msg>,
    shared: Arc<Mutex<Shared>>,
    events: Option<JoinHandle<()>>,
    core: Option<JoinHandle<()>>,
    mic: Option<mic::Mic>,
}

impl Session {
    /// Start the dictation core; `report` gets each event as JSON (`draft`, `final`, `language`,
    /// `error`).
    pub fn start(
        fast: Engine,
        accurate: Option<Engine>,
        tk: Tokenizer,
        opt: Options,
        report: impl Fn(Value) + Send + 'static,
    ) -> Session {
        let (tx, rx, core) = dictation::spawn(Dictation::new(fast, accurate, tk, opt));
        let shared = Arc::new(Mutex::new(Shared {
            sound: Vec::new(),
            finals: Vec::new(),
            full: false,
        }));
        let s = Arc::clone(&shared);
        let events = std::thread::Builder::new()
            .name("skrynia-dictation-events".into())
            .spawn(move || {
                for event in rx {
                    match event {
                        Event::Draft { start, text } => {
                            report(json!({"event": "draft", "start": start, "text": text}))
                        }
                        Event::Final(seg) => {
                            report(json!({"event": "final", "phrase": segment_json(&seg)}));
                            s.lock().unwrap().finals.push(seg);
                        }
                        Event::Language { code, chosen } => report(
                            json!({"event": "language", "language": code, "chosen": chosen}),
                        ),
                        Event::Error(e) => report(json!({"event": "error", "error": e})),
                        Event::Finished => break,
                    }
                }
            })
            .expect("the dictation events thread starts");
        Session {
            tx,
            shared,
            events: Some(events),
            core: Some(core),
            mic: None,
        }
    }

    /// Start with the installed speech model and the microphone.
    #[cfg(feature = "mic")]
    pub fn with_microphone(
        data: &Path,
        language: Option<String>,
        report: impl Fn(Value) + Send + Sync + 'static,
    ) -> Res<Session> {
        let (engine, tk) = skrynia_speech::onnx::OnnxSpeech::load(data).map_err(|e| {
            format!("модель мовлення не готова (встановлюється кроком setup --speech): {e}")
        })?;
        let mut opt = Options::default();
        opt.decode.language = language.filter(|l| !l.is_empty());
        // how often drafts come, as confirmed after the device check
        if let Some(d) = crate::device::setting(data, skrynia_device::Job::Dictation, "draft_every") {
            opt.draft_every = d;
        }
        let report = Arc::new(report);
        let r = Arc::clone(&report);
        let mut session = Session::start(Box::new(engine), None, tk, opt, move |v| r(v));
        let feeder = session.feeder();
        session.mic = Some(mic::Mic::open(feeder)?);
        report(
            json!({"event": "listening", "device": session.mic.as_ref().map(|m| m.name.clone())}),
        );
        Ok(session)
    }

    /// The user picked the language while speaking (`None`: let dictation find it). The phrase being
    /// said is read again in it; finished phrases stay as they are.
    pub fn set_language(&self, language: Option<String>) {
        let _ = self.tx.send(Msg::Language(language.filter(|l| !l.is_empty())));
    }

    /// Something that feeds this session 16 kHz sound from any thread.
    pub fn feeder(&self) -> Feeder {
        Feeder {
            tx: self.tx.clone(),
            shared: Arc::clone(&self.shared),
        }
    }

    /// Feed 16 kHz mono sound.
    pub fn feed(&self, sound: &[f32]) {
        self.feeder().feed(sound);
    }

    /// Stop listening and let the core finish the last phrase; what was heard and said, unsaved (a
    /// story keeps it as its own note, see `crate::story`).
    pub fn finish(mut self) -> Finished {
        drop(self.mic.take());
        let _ = self.tx.send(Msg::Finish);
        if let Some(t) = self.core.take() {
            let _ = t.join();
        }
        if let Some(t) = self.events.take() {
            let _ = t.join();
        }
        let shared = std::mem::replace(
            &mut *self.shared.lock().unwrap(),
            Shared {
                sound: Vec::new(),
                finals: Vec::new(),
                full: false,
            },
        );
        Finished {
            sound: shared.sound,
            finals: shared.finals,
            full: shared.full,
        }
    }

    /// Stop listening, let the core finish the last phrase, and save the recording and its text into
    /// `folder` (when anything was said). Returns what was saved.
    pub fn stop(self, folder: Option<&Path>) -> Res<Value> {
        let done = self.finish();
        let text = done.text();
        let mut out = done.to_json();
        if let Some(folder) = folder.filter(|_| !done.sound.is_empty()) {
            let (wav_path, txt_path) = save(folder, &done.sound, &text)?;
            out["wav"] = json!(wav_path.display().to_string());
            out["txt"] = json!(txt_path.display().to_string());
        }
        Ok(out)
    }
}

/// What a finished session heard (16 kHz mono) and the phrases it read.
pub struct Finished {
    pub sound: Vec<f32>,
    pub finals: Vec<Segment>,
    /// The session reached its longest and stopped keeping sound.
    pub full: bool,
}

impl Finished {
    pub fn text(&self) -> String {
        text_of(&self.finals)
    }

    pub fn seconds(&self) -> f64 {
        self.sound.len() as f64 / f64::from(RATE)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "text": self.text(),
            "phrases": self.finals.iter().map(segment_json).collect::<Vec<_>>(),
            "seconds": self.seconds(),
            "full": self.full,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.mic.take());
        let _ = self.tx.send(Msg::Finish);
    }
}

/// Feeds a session from another thread (the microphone's).
#[derive(Clone)]
pub struct Feeder {
    tx: Sender<Msg>,
    shared: Arc<Mutex<Shared>>,
}

impl Feeder {
    pub fn feed(&self, sound: &[f32]) {
        if sound.is_empty() {
            return;
        }
        {
            let mut s = self.shared.lock().unwrap();
            if s.sound.len() + sound.len() > MAX_SECONDS * RATE as usize {
                s.full = true;
                return;
            }
            s.sound.extend_from_slice(sound);
        }
        let _ = self.tx.send(Msg::Sound(sound.to_vec()));
    }
}

/// Write the user's own text (his edits of what was recognised, or of a note he typed) over a saved
/// note's text. `was`: the text his editing started from, or that was saved last; what another program wrote
/// into the file since then stays too ([`both::keep_both`]). Only a `.txt` saved in one of `folders`
/// (dictation's and typed notes') is written; a recording stays as it was.
pub fn rewrite(folders: &[&Path], txt: &Path, was: &str, text: &str) -> Res<()> {
    let inside = |p: &Path| p.canonicalize().ok();
    let parent = txt.parent().and_then(inside);
    let ok = txt.extension().is_some_and(|e| e == "txt")
        && txt.is_file()
        && parent.is_some()
        && folders.iter().any(|f| inside(f) == parent);
    if !ok {
        return Err("цей текст не з нотаток цього архіву".into());
    }
    if both::save(txt, was, text)? {
        hints::wrote(txt);
    }
    Ok(())
}

/// Where typed notes go (`<data>/Нотатки`).
pub const NOTES: &str = "Нотатки";

/// Save a note the user typed as `Нотатка <date time>.txt` in `folder`; returns its path.
pub fn save_note(folder: &Path, text: &str) -> Res<PathBuf> {
    if text.trim().is_empty() {
        return Err("нотатка порожня".into());
    }
    std::fs::create_dir_all(folder).map_err(err)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
    let mut path = folder.join(format!("Нотатка {stamp}.txt"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("Нотатка {stamp} ({n}).txt"));
        n += 1;
    }
    hints::wrote(&path);
    std::fs::write(&path, text).map_err(err)?;
    Ok(path)
}

/// Keep a typed note as the user leaves it, like a notes app: its text is written, and a note left
/// empty is removed at once, so no empty «Нотатка …» file stays behind. Only a `Нотатка ….txt` in
/// `folder` is touched (written again under the same name if it was removed while empty). `was`: the text
/// his editing started from, or that was saved last; what another program wrote into the file since then
/// stays too ([`both::keep_both`]), also when he leaves the note empty. Returns whether the file is there now.
pub fn put_note(folder: &Path, txt: &Path, was: &str, text: &str) -> Res<bool> {
    let named = txt.extension().is_some_and(|e| e == "txt")
        && txt
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("Нотатка "));
    let inside = |p: &Path| p.canonicalize().ok();
    let parent = txt.parent().and_then(inside);
    if !named || parent.is_none() || parent != inside(folder) {
        return Err("цей текст не з нотаток цього архіву".into());
    }
    if txt.exists() {
        if both::save(txt, was, text)? {
            hints::wrote(txt);
        }
        // empty now, with nothing from outside in it
        let left = std::fs::read_to_string(txt).map_err(err)?;
        if left.trim_start_matches('\u{feff}').trim().is_empty() {
            hints::wrote(txt);
            std::fs::remove_file(txt).map_err(err)?;
            return Ok(false);
        }
        return Ok(true);
    }
    // removed in another program, and he typed nothing since: it does not come back by itself
    if text.trim().is_empty() || text == was {
        return Ok(false);
    }
    hints::wrote(txt);
    std::fs::write(txt, text).map_err(err)?;
    Ok(true)
}

/// Save a session's recording and text under a name of its time; returns both paths.
pub fn save(folder: &Path, sound: &[f32], text: &str) -> Res<(PathBuf, PathBuf)> {
    std::fs::create_dir_all(folder).map_err(err)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
    let mut name = format!("Диктування {stamp}");
    let mut n = 2;
    while folder.join(format!("{name}.wav")).exists() {
        name = format!("Диктування {stamp} ({n})");
        n += 1;
    }
    let wav_path = folder.join(format!("{name}.wav"));
    let txt_path = folder.join(format!("{name}.txt"));
    hints::wrote(&wav_path);
    hints::wrote(&txt_path);
    std::fs::write(&wav_path, wav(sound, RATE)).map_err(err)?;
    std::fs::write(&txt_path, text).map_err(err)?;
    Ok((wav_path, txt_path))
}

#[cfg(feature = "mic")]
mod mic {
    //! The default microphone through cpal. Its stream lives on a thread of its own (on some systems a
    //! stream may not move between threads); dropping [`Mic`] ends it.

    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{SampleFormat, StreamConfig};

    use super::{downmix, Feeder, Resampler};
    use crate::Res;

    pub struct Mic {
        pub name: String,
        stop: Option<mpsc::Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Drop for Mic {
        fn drop(&mut self) {
            drop(self.stop.take());
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn sink(channels: usize, rate: u32, feeder: Feeder) -> impl FnMut(&[f32]) + Send + 'static {
        let mut resampler = Resampler::new(rate);
        move |data: &[f32]| feeder.feed(&resampler.push(&downmix(data, channels)))
    }

    impl Mic {
        pub fn open(feeder: Feeder) -> Res<Mic> {
            let (ready_tx, ready_rx) = mpsc::channel::<Res<String>>();
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            let thread = std::thread::Builder::new()
                .name("skrynia-microphone".into())
                .spawn(move || {
                    let host = cpal::default_host();
                    let Some(device) = host.default_input_device() else {
                        let _ = ready_tx.send(Err("мікрофона не знайдено".into()));
                        return;
                    };
                    let name = device.name().unwrap_or_else(|_| "мікрофон".into());
                    let config = match device.default_input_config() {
                        Ok(c) => c,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("мікрофон не відкрився: {e}")));
                            return;
                        }
                    };
                    let format = config.sample_format();
                    let cfg: StreamConfig = config.into();
                    let channels = usize::from(cfg.channels);
                    let mut put = sink(channels, cfg.sample_rate.0, feeder);
                    let on_error = |e| eprintln!("мікрофон: {e}");
                    let stream = match format {
                        SampleFormat::F32 => device.build_input_stream(
                            &cfg,
                            move |d: &[f32], _: &_| put(d),
                            on_error,
                            None,
                        ),
                        SampleFormat::I16 => device.build_input_stream(
                            &cfg,
                            move |d: &[i16], _: &_| {
                                let v: Vec<f32> =
                                    d.iter().map(|s| f32::from(*s) / 32768.0).collect();
                                put(&v)
                            },
                            on_error,
                            None,
                        ),
                        SampleFormat::U16 => device.build_input_stream(
                            &cfg,
                            move |d: &[u16], _: &_| {
                                let v: Vec<f32> = d
                                    .iter()
                                    .map(|s| (f32::from(*s) - 32768.0) / 32768.0)
                                    .collect();
                                put(&v)
                            },
                            on_error,
                            None,
                        ),
                        SampleFormat::I32 => device.build_input_stream(
                            &cfg,
                            move |d: &[i32], _: &_| {
                                let v: Vec<f32> =
                                    d.iter().map(|s| *s as f32 / 2_147_483_648.0).collect();
                                put(&v)
                            },
                            on_error,
                            None,
                        ),
                        other => {
                            let _ = ready_tx.send(Err(format!(
                                "мікрофон дає звук у форматі {other}, якого я не читаю"
                            )));
                            return;
                        }
                    };
                    let stream = match stream {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("мікрофон не відкрився: {e}")));
                            return;
                        }
                    };
                    if let Err(e) = stream.play() {
                        let _ = ready_tx.send(Err(format!("мікрофон не почав запис: {e}")));
                        return;
                    }
                    let _ = ready_tx.send(Ok(name));
                    // keep the stream until the session stops
                    let _ = stop_rx.recv();
                    drop(stream);
                })
                .map_err(|e| e.to_string())?;
            match ready_rx.recv() {
                Ok(Ok(name)) => Ok(Mic {
                    name,
                    stop: Some(stop_tx),
                    thread: Some(thread),
                }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => Err("мікрофон не відкрився".into()),
            }
        }
    }
}

#[cfg(not(feature = "mic"))]
mod mic {
    pub struct Mic {
        pub name: String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_keeps_time_and_level() {
        // 48 kHz in 1000-sample pieces: three times fewer samples, the same level, nothing lost at seams
        let mut r = Resampler::new(48_000);
        let mut out = Vec::new();
        for _ in 0..48 {
            out.extend(r.push(&[0.5; 1000]));
        }
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6));
        // 44.1 kHz: one second in odd pieces is still one second
        let mut r = Resampler::new(44_100);
        let n: usize = [441usize, 10_000, 33_659]
            .iter()
            .map(|&k| r.push(&vec![0.1; k]).len())
            .sum();
        assert!((n as i64 - 16_000).abs() <= 1, "{n}");
        // 8 kHz: each sample twice
        let mut r = Resampler::new(8_000);
        assert_eq!(r.push(&[0.1, 0.2, 0.3]), vec![0.1, 0.1, 0.2, 0.2, 0.3, 0.3]);
        // 16 kHz: as is
        let mut r = Resampler::new(16_000);
        assert_eq!(r.push(&[0.1, -0.2]), vec![0.1, -0.2]);
    }

    #[test]
    fn resampler_cuts_what_16khz_cannot_carry() {
        // a 12 kHz tone at 48 kHz averages to almost nothing (it would fold back as noise otherwise)
        let tone: Vec<f32> = (0..4800)
            .map(|i| (2.0 * std::f32::consts::PI * 12_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let out = Resampler::new(48_000).push(&tone);
        let loud = out.iter().map(|s| s.abs()).fold(0.0, f32::max);
        assert!(loud < 0.6, "{loud}");
    }

    #[test]
    fn downmix_and_wav() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(downmix(&[0.3], 1), vec![0.3]);
        let w = wav(&[0.0, 1.0, -1.0, 2.0], 16_000);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 8);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 16_000);
        let samples: Vec<i16> = w[44..]
            .chunks(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(samples, vec![0, 32767, -32767, 32767]);
        let (back, rate) = read_wav(&w).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(back.len(), 4);
        assert!((back[1] - 32767.0 / 32768.0).abs() < 1e-6);
        assert_eq!(read_wav(b"not a wav at all"), None);
    }

    #[test]
    fn text_breaks_at_long_pauses() {
        let seg = |start: f64, end: f64, text: &str| Segment {
            start,
            end,
            text: text.into(),
            logprob: 0.0,
            speaker: None,
        };
        let t = text_of(&[
            seg(0.0, 2.0, "Привіт."),
            seg(2.5, 4.0, " Як справи?"),
            seg(10.0, 11.0, "Нова думка."),
        ]);
        assert_eq!(t, "Привіт. Як справи?\n\nНова думка.\n");
        assert_eq!(text_of(&[]), "");
    }

    #[test]
    fn a_language_picked_while_speaking_is_told() {
        use skrynia_speech::stand_in::{tokenizer_json, tone, ts, Said, Scripted};
        let says = |tokens: &[u32]| Said {
            tries: vec![tokens.to_vec()],
            silent: false,
        };
        let fast = Scripted::new(vec![says(&[ts(0.0), 0, ts(1.0)])]);
        let tk = Tokenizer::from_json(&tokenizer_json()).unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let g = Arc::clone(&got);
        let session = Session::start(Box::new(fast), None, tk, Options::default(), move |v| {
            g.lock().unwrap().push(v)
        });
        session.feed(&tone(300.0, 1.5));
        session.set_language(Some("en".into()));
        session.feed(&tone(300.0, 0.5));
        session.finish();
        let got = got.lock().unwrap();
        let told: Vec<&Value> = got.iter().filter(|v| v["event"] == "language").collect();
        assert_eq!(told.len(), 1, "{got:?}");
        assert_eq!(told[0]["language"], "en");
        assert_eq!(told[0]["chosen"], true);
    }
}
