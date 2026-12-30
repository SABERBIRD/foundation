//! The background work on its own thread: reading new files, then the text on pictures, faces, speech and
//! playback copies, a few files at a time, each step only once its model or tool is installed; then,
//! once reading is done and something changed, the grouping (duplicates, events, «та сама річ», series,
//! label suggestions), which only ever proposes; last, the descriptions of photos by the model the user
//! chose, one photo per round, since each takes seconds to a minute. The
//! user's own writes always go first (the writer's user line), pausing stops it after the file in hand,
//! and every batch reports how far it got.
//!
//! Light work goes before every heavy batch: stories waiting for their text and voice notes (recordings
//! of kind `audio`, read and queued at `VOICE_PRIORITY`). They are short and the user is often waiting
//! for them, so they never wait behind a whole video.
//!
//! Power: the heavy work runs only while the device is plugged in, unless the setting «працювати й від
//! батареї» is on (`crate::power`). The light work runs always, on battery too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skrynia_faces::engine::FaceEngine;
use skrynia_faces::{job as faces, onnx as face_onnx, people};
use skrynia_media::playback;
use skrynia_media::tools::Tools;
use skrynia_ocr::{job as ocr, onnx as ocr_onnx};
use skrynia_parse::parse::{self, VOICE_PRIORITY};
use skrynia_speech::speakers::VoiceEngine;
use skrynia_speech::tokens::Tokenizer;
use skrynia_speech::{job as speech, onnx as speech_onnx, voices};

use skrynia_describe::job as describe;
use skrynia_describe::server::{Place, Server};
use skrynia_device::probe::Probe;
use skrynia_device::{Job, State as DeviceState};

use crate::{browse, device, power, story, Core};

/// Files per batch: small, so a pause or the user's own work is never far off.
const BATCH: usize = 10;
/// Recognition is slower: fewer files per batch.
const SLOW_BATCH: usize = 3;
/// With nothing to do, look again after this long (or at once when woken).
const IDLE: Duration = Duration::from_secs(30);
/// On battery with nothing light to do, look at the power again after this long.
const ON_BATTERY_LOOK: Duration = Duration::from_secs(60);
/// Progress notes go to the window at most this often (a rest or a pause is always told), so fast
/// batches never flood the window with events.
pub const TELL_EVERY: Duration = Duration::from_millis(500);

/// The steps, in the order the work takes them.
pub const STEPS: [&str; 7] = [
    "parse", "ocr", "faces", "speech", "playback", "groups", "describe",
];
/// Light steps, taken before each of `STEPS` while any is waiting: stories, then voice notes.
pub const LIGHT: [&str; 2] = ["story", "voice"];

/// The step names as the window shows them.
pub fn step_ua(step: &str) -> &'static str {
    match step {
        "parse" => "Читання файлів",
        "ocr" => "Текст на фото",
        "faces" => "Обличчя",
        "speech" => "Мовлення",
        "playback" => "Копії відео",
        "groups" => "Групування",
        "describe" => "Опис фото",
        "story" => "Розповіді",
        "voice" => "Голосові нотатки",
        _ => "Робота",
    }
}

/// Reading options: queue the later steps once their tools are installed (as the command line does).
/// The previews go beside the database (`store`), the tools are in `tools`.
pub fn parse_options(store: &Path, tools: &Path) -> parse::Options {
    let data = tools;
    let mut opt = parse::Options::for_archive(&Core::db(store));
    opt.enqueue_playback = Tools::locate(data).ffmpeg.is_some();
    opt.enqueue_ocr = ocr_onnx::Models::locate(data).is_ok();
    opt.enqueue_faces = face_onnx::Models::locate(data).is_ok();
    opt.video_frames = opt.enqueue_playback;
    opt.enqueue_speech = opt.enqueue_playback && speech_onnx::Models::locate(data).is_ok();
    opt
}

struct Signal {
    /// The device's confirmed choice changed: drop the loaded models and read the choice again.
    reload: AtomicBool,
    /// Paused by the user, or quitting: the queues stop after the file in hand.
    stop: AtomicBool,
    paused: AtomicBool,
    /// Held for a while by the core itself (the files are being moved): like a pause, but not the
    /// user's, so it is not shown as one.
    hold: AtomicBool,
    quit: AtomicBool,
    /// The setup step installed a tool or a model: queue what was read before it.
    installed: AtomicBool,
    woken: Mutex<bool>,
    bell: Condvar,
}

impl Signal {
    fn ring(&self) {
        *self.woken.lock().unwrap() = true;
        self.bell.notify_all();
    }
    /// Wait until woken or `limit` passes; whether it was woken.
    fn sleep(&self, limit: Duration) -> bool {
        let guard = self.woken.lock().unwrap();
        let (mut guard, _) = self.bell.wait_timeout_while(guard, limit, |w| !*w).unwrap();
        std::mem::replace(&mut *guard, false)
    }
}

/// The background work of one open archive. Dropping it stops the work after the file in hand.
pub struct Work {
    signal: Arc<Signal>,
    thread: Option<JoinHandle<()>>,
}

impl Work {
    /// Start the work; `report` gets a JSON progress note after batches (at most every `TELL_EVERY`)
    /// and when the work rests.
    pub fn start(core: Arc<Core>, report: impl Fn(Value) + Send + 'static) -> Work {
        Self::start_with(core, false, report)
    }

    /// Start the work, paused when `paused`: then nothing is written to the archive (not even the
    /// queues of newly installed models) until `resume`.
    pub fn start_with(
        core: Arc<Core>,
        paused: bool,
        report: impl Fn(Value) + Send + 'static,
    ) -> Work {
        let signal = Arc::new(Signal {
            stop: AtomicBool::new(paused),
            reload: AtomicBool::new(false),
            paused: AtomicBool::new(paused),
            hold: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            installed: AtomicBool::new(false),
            woken: Mutex::new(false),
            bell: Condvar::new(),
        });
        let s = Arc::clone(&signal);
        let thread = std::thread::Builder::new()
            .name("skrynia-work".into())
            .spawn(move || Worker::new(core, s, Box::new(report)).run())
            .expect("the work thread starts");
        Work {
            signal,
            thread: Some(thread),
        }
    }

    /// Pause after the file in hand.
    pub fn pause(&self) {
        self.signal.paused.store(true, Ordering::SeqCst);
        self.signal.stop.store(true, Ordering::SeqCst);
        self.signal.ring();
    }

    /// Go on; also tries again the steps whose model failed before (it may have been replaced).
    pub fn resume(&self) {
        self.signal.paused.store(false, Ordering::SeqCst);
        self.signal
            .stop
            .store(self.signal.hold.load(Ordering::SeqCst), Ordering::SeqCst);
        self.signal.ring();
    }

    /// Hold the work after the file in hand while the files are moved (`true`), then let it go on as
    /// the user left it (`false`).
    pub fn hold(&self, on: bool) {
        self.signal.hold.store(on, Ordering::SeqCst);
        self.signal
            .stop
            .store(on || self.paused(), Ordering::SeqCst);
        self.signal.ring();
    }

    pub fn paused(&self) -> bool {
        self.signal.paused.load(Ordering::SeqCst)
    }

    /// Look at the queues now (new files were imported, a model was installed).
    pub fn wake(&self) {
        self.signal.ring();
    }

    /// The setup step installed a tool or a model: queue the files read before it, and try again the
    /// steps whose model failed.
    pub fn installed(&self) {
        self.signal.installed.store(true, Ordering::SeqCst);
        self.signal.ring();
    }

    /// The user confirmed another choice of models on this device: the work loads its models again
    /// (after the file in hand) where the new choice says.
    pub fn reload_models(&self) {
        self.signal.reload.store(true, Ordering::SeqCst);
        self.signal.ring();
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        self.signal.quit.store(true, Ordering::SeqCst);
        self.signal.stop.store(true, Ordering::SeqCst);
        self.signal.ring();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A model loaded on first use, or why it could not be.
enum Slot<T> {
    Empty,
    Ready(T),
    Broken(String),
}

impl<T> Slot<T> {
    fn get(&mut self, load: impl FnOnce() -> Result<T, String>) -> Result<&mut T, String> {
        if let Slot::Empty = self {
            *self = match load() {
                Ok(t) => Slot::Ready(t),
                Err(e) => Slot::Broken(e),
            };
        }
        match self {
            Slot::Ready(t) => Ok(t),
            Slot::Broken(e) => Err(e.clone()),
            Slot::Empty => unreachable!(),
        }
    }
}

struct SpeechModels {
    engine: speech_onnx::OnnxSpeech,
    tk: Tokenizer,
    voices: Option<voices::OnnxVoices>,
    sound: speech::Sound,
}

/// Whether light work waits: (a story without its text, a voice note in the speech queue).
pub fn light_pending(data: &Path, con: &rusqlite::Connection) -> (bool, bool) {
    let stories = !skrynia_story::note::waiting(data).is_empty();
    (stories, voice_waiting(con).is_some())
}

/// Which queue holds a voice note now: its reading (`parse`) or its speech (`speech`). Each queue takes
/// its smallest priority first, so the voice note is the one its batch takes.
pub fn voice_waiting(con: &rusqlite::Connection) -> Option<&'static str> {
    let top = |kind: &str| {
        con.query_row(
            "SELECT priority FROM tasks WHERE kind=? AND state='queued' ORDER BY priority, id LIMIT 1",
            [kind],
            |r| r.get::<_, i64>(0),
        )
        .ok()
        .is_some_and(|p| p <= VOICE_PRIORITY)
    };
    if top("parse") {
        Some("parse")
    } else if top(speech::KIND) {
        Some("speech")
    } else {
        None
    }
}

fn load_speech(
    data: &Path,
    tools: Tools,
    voice_note: &mut Option<String>,
) -> Result<SpeechModels, String> {
    let (engine, tk) = speech_onnx::OnnxSpeech::load(data)?;
    let mut sound = speech::Sound {
        tools,
        ..Default::default()
    };
    let voices = match voices::VoiceModel::locate(data) {
        Err(_) => None,
        Ok(_) => match voices::OnnxVoices::load(data) {
            Ok((v, same)) => {
                if let Some(same) = same {
                    sound.voices.same = same;
                }
                Some(v)
            }
            Err(e) => {
                *voice_note = Some(format!(
                    "модель голосів не завантажилась ({e}): текст без мовців"
                ));
                None
            }
        },
    };
    Ok(SpeechModels {
        engine,
        tk,
        voices,
        sound,
    })
}

struct Worker {
    core: Arc<Core>,
    signal: Arc<Signal>,
    report: Box<dyn Fn(Value) + Send>,
    text: Slot<ocr_onnx::OnnxEngine>,
    faces: Slot<face_onnx::OnnxFaces>,
    speech: Slot<SpeechModels>,
    /// What was heard in the stories' recordings.
    heard: story::Heard,
    /// The model describing photos, running while photos wait; stopped when none wait, on pause and on
    /// battery, so the card and the memory are free again.
    describe: Slot<Server>,
    /// This computer, looked at once (where the description model runs).
    probe: Option<Probe>,
    /// What the user confirmed after the device check (frames, picture size; places are set globally).
    device: Option<DeviceState>,
    /// Why a step stands still (a model that did not load or did not work).
    notes: BTreeMap<&'static str, String>,
    /// Steps whose last batch panicked: skipped until the user (or a new install) asks to try again.
    held: BTreeSet<String>,
    done: BTreeMap<&'static str, usize>,
    /// Files were read since the last grouping.
    dirty: bool,
    /// What the last grouping did.
    grouped: Value,
    /// When the last progress note went out.
    told: Option<Instant>,
    /// Whether the queues of installed models were filled (only once the work may write).
    queued: bool,
}

impl Worker {
    fn new(core: Arc<Core>, signal: Arc<Signal>, report: Box<dyn Fn(Value) + Send>) -> Self {
        let device = device::apply(&core.tools());
        Worker {
            core,
            signal,
            report,
            text: Slot::Empty,
            faces: Slot::Empty,
            speech: Slot::Empty,
            heard: story::Heard::default(),
            describe: Slot::Empty,
            probe: None,
            device,
            notes: BTreeMap::new(),
            held: BTreeSet::new(),
            done: BTreeMap::new(),
            dirty: false,
            grouped: Value::Null,
            told: None,
            queued: false,
        }
    }

    fn tell(&mut self, step: &str, idle: bool) {
        if !idle && self.told.is_some_and(|t| t.elapsed() < TELL_EVERY) {
            return;
        }
        self.told = Some(Instant::now());
        let left = self
            .core
            .reader()
            .map(|con| browse::waiting(&con))
            .unwrap_or(Value::Null);
        (self.report)(json!({
            "step": step,
            "step_ua": step_ua(step),
            "idle": idle,
            "paused": self.signal.paused.load(Ordering::SeqCst),
            "done": self.done,
            "left": left,
            "notes": self.notes,
            "grouped": self.grouped,
        }));
    }

    /// Put into the queues what was read before a model or a tool was installed.
    fn queue_all(&mut self) {
        let data = self.core.tools();
        let w = self.core.writer();
        let ffmpeg = Tools::locate(&data).ffmpeg.is_some();
        if ocr_onnx::Models::locate(&data).is_ok() {
            let _ = ocr::queue_all(w);
        }
        if face_onnx::Models::locate(&data).is_ok() {
            let _ = faces::queue_all(w);
        }
        if ffmpeg && speech_onnx::Models::locate(&data).is_ok() {
            let _ = speech::queue_all(w);
        }
        if ffmpeg {
            let _ = playback::queue_all(w);
        }
    }

    fn run(mut self) {
        loop {
            if self.signal.quit.load(Ordering::SeqCst) {
                return;
            }
            if self.signal.installed.swap(false, Ordering::SeqCst) {
                self.queue_all();
                self.retry_broken();
            }
            if self.signal.reload.swap(false, Ordering::SeqCst) {
                self.device = device::apply(&self.core.tools());
                self.text = Slot::Empty;
                self.faces = Slot::Empty;
                self.speech = Slot::Empty;
                self.heard = story::Heard::default();
                self.describe = Slot::Empty;
                // queued again once the work runs (never while paused: then nothing is written)
                self.queued = false;
            }
            if self.signal.hold.load(Ordering::SeqCst) {
                self.signal.sleep(IDLE);
                continue;
            }
            if self.signal.paused.load(Ordering::SeqCst) {
                // «пауза» frees the computer: the description model leaves the card and the memory
                self.describe = Slot::Empty;
                self.tell("", true);
                if self.signal.sleep(IDLE) {
                    self.retry_broken();
                }
                continue;
            }
            if !self.queued {
                self.queued = true;
                self.queue_all();
            }
            let heavy = self.heavy_allowed();
            let mut did = 0;
            if !heavy {
                self.describe = Slot::Empty;
                did += self.light();
                if did == 0 {
                    self.tell("", true);
                    // the plug may come back any time: look again sooner than when idle
                    if self.signal.sleep(ON_BATTERY_LOOK) {
                        self.retry_broken();
                    }
                }
                continue;
            }
            for step in STEPS {
                did += self.light();
                if self.signal.stop.load(Ordering::SeqCst) {
                    break;
                }
                let n = match self.guarded(step) {
                    Ok(n) => {
                        if n > 0 {
                            self.notes.remove(step);
                        }
                        n
                    }
                    Err(e) => {
                        self.notes.insert(step, e);
                        0
                    }
                };
                if n > 0 {
                    *self.done.entry(step).or_default() += n;
                    self.tell(step, false);
                }
                did += n;
            }
            if did == 0 && !self.signal.stop.load(Ordering::SeqCst) {
                self.tell("", true);
                // woken by the user (go on, new files, a model installed): try the broken models again
                if self.signal.sleep(IDLE) {
                    self.retry_broken();
                }
            }
        }
    }

    /// Stories and voice notes, one at a time, while any waits (and nothing stops the work).
    fn light(&mut self) -> usize {
        let mut did = 0;
        loop {
            let mut round = 0;
            for step in LIGHT {
                if self.signal.stop.load(Ordering::SeqCst) {
                    return did;
                }
                let n = match self.guarded(step) {
                    Ok(n) => {
                        if n > 0 {
                            self.notes.remove(step);
                        }
                        n
                    }
                    Err(e) => {
                        self.notes.insert(step, e);
                        0
                    }
                };
                if n > 0 {
                    *self.done.entry(step).or_default() += n;
                    self.tell(step, false);
                }
                round += n;
            }
            if round == 0 {
                return did;
            }
            did += round;
        }
    }

    /// Heavy work runs while plugged in, or on battery when the user allowed it.
    fn heavy_allowed(&mut self) -> bool {
        let allowed = self
            .core
            .reader()
            .map(|con| power::on_battery(&con))
            .unwrap_or(false);
        let ok = power::heavy_allowed(power::now(), allowed);
        if ok {
            self.notes.remove("battery");
        } else {
            self.notes.insert(
                "battery",
                "пристрій на батареї: фонова робота чекає на мережу (голосові нотатки й розповіді \
                 розбираються все одно)"
                    .into(),
            );
        }
        ok
    }

    /// A confirmed number of the device check's choice.
    fn setting(&self, job: Job, key: &str) -> Option<f64> {
        self.device.as_ref()?.setting(job, key)
    }

    /// How frames are taken from videos: as confirmed after the device check, else the usual way.
    fn videos(&self, data: &Path) -> ocr::Videos {
        let mut v = ocr::Videos {
            tools: Tools::locate(data),
            ..Default::default()
        };
        if let Some(e) = self.setting(Job::Frames, "every") {
            v.sampling.every = e;
        }
        if let Some(n) = self.setting(Job::Frames, "max_frames") {
            v.sampling.max_frames = n as usize;
        }
        if let Some(s) = self.setting(Job::Frames, "max_side") {
            v.sampling.max_side = s as u32;
        }
        v
    }

    /// One batch of a step, a panic inside it (a model or a library that misbehaves) turned into the
    /// step's note: the rest of the work goes on, and the window says what is wrong.
    fn guarded(&mut self, step: &str) -> Result<usize, String> {
        if self.held.contains(step) {
            return Err(self.notes.get(step).cloned().unwrap_or_default());
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.batch(step))) {
            Ok(r) => r,
            Err(panic) => {
                let why = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "невідома помилка".into());
                self.held.insert(step.to_string());
                Err(format!("крок «{}» зупинився: {why}", step_ua(step)))
            }
        }
    }

    fn retry_broken(&mut self) {
        self.held.clear();
        let again = matches!(self.text, Slot::Broken(_))
            || matches!(self.faces, Slot::Broken(_))
            || matches!(self.speech, Slot::Broken(_));
        if matches!(self.describe, Slot::Broken(_)) {
            self.describe = Slot::Empty;
        }
        if matches!(self.text, Slot::Broken(_)) {
            self.text = Slot::Empty;
        }
        if matches!(self.faces, Slot::Broken(_)) {
            self.faces = Slot::Empty;
        }
        if matches!(self.speech, Slot::Broken(_)) {
            self.speech = Slot::Empty;
        }
        if again {
            self.queue_all();
        }
    }

    /// One batch of one step; the number of files it finished.
    fn batch(&mut self, step: &str) -> Result<usize, String> {
        let core = Arc::clone(&self.core);
        // the models and tools of the device
        let tools_at = core.tools();
        let data = tools_at.as_path();
        let writer = core.writer();
        let reader = core.reader()?;
        let stop = &self.signal.stop;
        let pending = |kind: &str| -> bool {
            reader
                .query_row(
                    "SELECT 1 FROM tasks WHERE kind=? AND state='queued' LIMIT 1",
                    [kind],
                    |_| Ok(()),
                )
                .is_ok()
        };
        match step {
            "parse" => {
                if !pending("parse") {
                    return Ok(0);
                }
                let c = parse::run_queue(
                    writer,
                    &reader,
                    &parse_options(&core.store, data),
                    Some(BATCH),
                    stop,
                    |_, _| {},
                )
                .map_err(|e| e.to_string())?;
                let n = c.ok + c.no_reader + c.error;
                self.dirty |= n > 0;
                Ok(n)
            }
            "ocr" => {
                if !pending(ocr::KIND) || ocr_onnx::Models::locate(data).is_err() {
                    return Ok(0);
                }
                let videos = self.videos(data);
                let mut config = skrynia_ocr::pipeline::Config::default();
                if let Some(side) = self.setting(Job::Ocr, "det_max_side") {
                    config.det.max_side = side as usize;
                }
                let engine = self.text.get(|| ocr_onnx::OnnxEngine::load(data))?;
                let c = ocr::run_queue_with(
                    writer,
                    &reader,
                    engine,
                    &config,
                    &videos,
                    Some(SLOW_BATCH),
                    stop,
                    |_, _| {},
                )
                .map_err(|e| e.to_string())?;
                if let Some(e) = c.engine_error {
                    self.text = Slot::Broken(e.clone());
                    return Err(e);
                }
                Ok(c.text + c.empty + c.failed)
            }
            "faces" => {
                if !pending(faces::KIND) || face_onnx::Models::locate(data).is_err() {
                    return Ok(0);
                }
                let videos = self.videos(data);
                let engine = self.faces.get(|| face_onnx::OnnxFaces::load(data))?;
                let c = faces::run_queue_with(
                    writer,
                    &reader,
                    engine,
                    &faces::Config::default(),
                    &videos,
                    Some(SLOW_BATCH),
                    stop,
                    |_, _| {},
                )
                .map_err(|e| e.to_string())?;
                let levels = engine.levels();
                if let Some(e) = c.engine_error {
                    self.faces = Slot::Broken(e.clone());
                    return Err(e);
                }
                if c.with_faces > 0 {
                    // new faces: the groups "may be one person" are rebuilt (still nothing named)
                    people::refresh(writer, &reader, levels).map_err(|e| e.to_string())?;
                }
                Ok(c.with_faces + c.without + c.failed)
            }
            "speech" => {
                let tools = Tools::locate(data);
                if !pending(speech::KIND)
                    || tools.ffmpeg.is_none()
                    || speech_onnx::Models::locate(data).is_err()
                {
                    return Ok(0);
                }
                let mut voice_note = None;
                let m = self
                    .speech
                    .get(|| load_speech(data, tools, &mut voice_note))?;
                let c = speech::run_queue(
                    writer,
                    &reader,
                    &mut m.engine,
                    &m.tk,
                    m.voices.as_mut().map(|v| v as &mut dyn VoiceEngine),
                    &m.sound,
                    Some(1),
                    stop,
                    |_, _| {},
                    |_, _| {},
                )
                .map_err(|e| e.to_string())?;
                if let Some(note) = voice_note {
                    self.notes.insert("voices", note);
                }
                if let Some(e) = c.engine_error {
                    self.speech = Slot::Broken(e.clone());
                    return Err(e);
                }
                Ok(c.spoken + c.silent + c.failed)
            }
            "story" => {
                if !light_pending(&core.data, &reader).0 {
                    self.notes.remove("story");
                    return Ok(0);
                }
                // a text lost under an older copy of its note needs no model
                match story::put_back(&core.data) {
                    story::Outcome::Done(_) => {
                        core.touch();
                        return Ok(1);
                    }
                    left if !story::unheard(&core.data) => {
                        return match left {
                            story::Outcome::Later(why) => Err(why),
                            _ => Ok(0),
                        }
                    }
                    _ => {}
                }
                speech_onnx::Models::locate(data).map_err(|e| {
                    format!("розповідь чекає на модель мовлення (встанови її на вкладці «Налаштування»), бракує: {}", e.join(", "))
                })?;
                let mut voice_note = None;
                let tools = Tools::locate(data);
                let m = self
                    .speech
                    .get(|| load_speech(data, tools, &mut voice_note))?;
                match story::read_waiting(&core.data, &mut m.engine, &m.tk, stop, &mut self.heard) {
                    Ok(story::Outcome::Done(_)) => {
                        // the note is a file, which the writer does not see
                        core.touch();
                        Ok(1)
                    }
                    Ok(story::Outcome::Nothing) => Ok(0),
                    // the model is fine, only the note could not be written: tried again at the next look
                    Ok(story::Outcome::Later(why)) => Err(why),
                    Err(e) => {
                        self.speech = Slot::Broken(e.clone());
                        Err(e)
                    }
                }
            }
            "voice" => match voice_waiting(&reader) {
                None => Ok(0),
                Some("parse") => {
                    let c = parse::run_queue(
                        writer,
                        &reader,
                        &parse_options(&core.store, data),
                        Some(1),
                        stop,
                        |_, _| {},
                    )
                    .map_err(|e| e.to_string())?;
                    Ok(c.ok + c.no_reader + c.error)
                }
                Some(_) => self.batch("speech"),
            },
            "playback" => {
                let tools = Tools::locate(data);
                if !pending(playback::KIND) || tools.ffmpeg.is_none() {
                    return Ok(0);
                }
                let c =
                    playback::run_queue(writer, &reader, &tools, &core.store, Some(1), stop, |_, _| {})
                        .map_err(|e| e.to_string())?;
                Ok(c.original + c.copied + c.failed)
            }
            "describe" => {
                if !skrynia_describe::runtime_installed(data) {
                    self.describe = Slot::Empty;
                    return Ok(0);
                }
                let probe = self
                    .probe
                    .get_or_insert_with(|| Probe::detect(data))
                    .clone();
                let Some(model) = skrynia_describe::current(data, &probe) else {
                    return Ok(0);
                };
                if !model.installed(data) || !skrynia_describe::runtime_installed(data) {
                    self.describe = Slot::Empty;
                    return Ok(0);
                }
                describe::queue_all(writer).map_err(|e| e.to_string())?;
                if !pending(describe::KIND) {
                    self.describe = Slot::Empty;
                    return Ok(0);
                }
                // the user chose another model: the running one stops
                if matches!(&self.describe, Slot::Ready(s) if s.model != model.id) {
                    self.describe = Slot::Empty;
                }
                let place = Place::from_key(skrynia_describe::judge(&model, &probe).place);
                let server = self
                    .describe
                    .get(|| Server::start(data, &model, place, probe.threads))?;
                let c = describe::run_queue(writer, &reader, server, Some(1), stop)
                    .map_err(|e| e.to_string())?;
                if let Some(e) = c.engine_error {
                    self.describe = Slot::Broken(e.clone());
                    return Err(e);
                }
                Ok(c.described + c.skipped + c.failed)
            }
            "groups" => {
                // after reading is done, and only when files were read or the user changed labels
                if pending("parse") || !(self.dirty || skrynia_review::background::wanted(&reader))
                {
                    return Ok(0);
                }
                drop(reader);
                self.dirty = false;
                let out =
                    skrynia_review::background::run(writer, stop).map_err(|e| e.to_string())?;
                self.grouped = out;
                Ok(1)
            }
            _ => Ok(0),
        }
    }
}
