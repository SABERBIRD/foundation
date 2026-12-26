//! Which model, precision and place each job gets on this device, chosen from what the device is
//! ([`Probe`]) and, when the speed test ran, what it measured ([`Bench`]). The choice is only a proposal:
//! [`crate::state`] keeps it apart from what the user confirmed, and nothing changes until they do.
//!
//! The rules, in short:
//!
//! - a graphics card is used when the tiny model ran on it at least 1.5 times faster than on the
//!   processor; before ONNX Runtime is installed (no speed test of the model yet), a card of its own counts
//!   as usable: through DirectML on Windows (it needs nothing beyond the runtime's DirectML package and
//!   works on the GTX 1070), through CUDA on Linux; a card built into the processor waits for the test;
//! - the speech model is as large as the card's memory (or the processor) allows: large-v3-turbo in full
//!   precision from about 6 GB of card memory, small from 2.5 GB, else small or base in int8 on the
//!   processor, by how fast it is; full precision on the card (int8 is slow there), int8 on the processor;
//! - one speech model serves the background work, voice notes and dictation (the core loads one); on a
//!   slower device dictation drafts come less often;
//! - text on pictures: the server models on a card, the mobile ones on the processor; faces on a card of
//!   its own, else the processor; the speaker model always on the processor (small, and it leaves the card
//!   to speech);
//! - video frames: fewer and smaller on a slow processor;
//! - search by meaning and a language model are not in the program yet: the profile says which size
//!   would fit, for reference;
//! - a model that would fill more than a quarter of the free disk is passed over for the next smaller one.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use skrynia_ocr::place::{self, Place};

use crate::bench::Bench;
use crate::probe::{Gpu, Probe};

/// A job that models or settings are chosen for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Job {
    Ocr,
    Faces,
    Speech,
    Dictation,
    Voices,
    Frames,
    Embeddings,
    Llm,
}

impl Job {
    pub const ALL: [Job; 8] = [
        Job::Speech,
        Job::Dictation,
        Job::Ocr,
        Job::Faces,
        Job::Voices,
        Job::Frames,
        Job::Embeddings,
        Job::Llm,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Job::Ocr => "ocr",
            Job::Faces => "faces",
            Job::Speech => "speech",
            Job::Dictation => "dictation",
            Job::Voices => "voices",
            Job::Frames => "frames",
            Job::Embeddings => "embeddings",
            Job::Llm => "llm",
        }
    }

    pub fn from_key(k: &str) -> Option<Job> {
        Job::ALL.into_iter().find(|j| j.key() == k)
    }

    pub fn uk(self) -> &'static str {
        match self {
            Job::Ocr => "текст на фото й сканах",
            Job::Faces => "обличчя",
            Job::Speech => "мовлення",
            Job::Dictation => "диктування",
            Job::Voices => "хто говорить",
            Job::Frames => "кадри з відео",
            Job::Embeddings => "пошук за змістом",
            Job::Llm => "мовна модель",
        }
    }

    /// Whether the program does this job yet (the others are shown for reference).
    pub fn ready(self) -> bool {
        !matches!(self, Job::Embeddings | Job::Llm)
    }

    /// The name under which the job's models take their place (`skrynia_ocr::place`).
    pub fn place_job(self) -> Option<&'static str> {
        match self {
            Job::Ocr => Some(place::OCR),
            Job::Faces => Some(place::FACES),
            Job::Speech => Some(place::SPEECH),
            Job::Voices => Some(place::VOICES),
            _ => None,
        }
    }
}

/// A model the program can use for a job.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Model {
    pub id: &'static str,
    pub job: Job,
    pub uk: &'static str,
    /// On disk in full precision and in int8, MB (0: there is no int8 file).
    pub full_mb: u64,
    pub int8_mb: u64,
}

/// The models of the jobs, from the lightest to the heaviest.
pub const MODELS: &[Model] = &[
    Model { id: "whisper-tiny", job: Job::Speech, uk: "крихітна модель (tiny)", full_mb: 150, int8_mb: 45 },
    Model { id: "whisper-base", job: Job::Speech, uk: "мала модель (base)", full_mb: 290, int8_mb: 80 },
    Model { id: "whisper-small", job: Job::Speech, uk: "середня модель (small)", full_mb: 970, int8_mb: 250 },
    Model { id: "whisper-medium", job: Job::Speech, uk: "велика модель (medium)", full_mb: 3060, int8_mb: 780 },
    Model { id: "whisper-large-v3-turbo", job: Job::Speech, uk: "велика швидка модель (large-v3-turbo)", full_mb: 3240, int8_mb: 840 },
    Model { id: "ppocr-mobile", job: Job::Ocr, uk: "легкі моделі PP-OCR (mobile)", full_mb: 20, int8_mb: 0 },
    Model { id: "ppocr-server", job: Job::Ocr, uk: "точні моделі PP-OCR (server)", full_mb: 180, int8_mb: 0 },
    Model { id: "yunet+sface", job: Job::Faces, uk: "YuNet і SFace", full_mb: 40, int8_mb: 0 },
    Model { id: "voices", job: Job::Voices, uk: "модель голосів", full_mb: 30, int8_mb: 0 },
    Model { id: "multilingual-e5-small", job: Job::Embeddings, uk: "мала модель змісту (multilingual-e5-small)", full_mb: 470, int8_mb: 120 },
    Model { id: "multilingual-e5-base", job: Job::Embeddings, uk: "більша модель змісту (multilingual-e5-base)", full_mb: 1110, int8_mb: 280 },
    Model { id: "llm-1b", job: Job::Llm, uk: "модель до 1–2 млрд параметрів", full_mb: 0, int8_mb: 1200 },
    Model { id: "llm-4b", job: Job::Llm, uk: "модель до 4 млрд параметрів", full_mb: 0, int8_mb: 2600 },
    Model { id: "llm-8b", job: Job::Llm, uk: "модель до 8 млрд параметрів", full_mb: 0, int8_mb: 5000 },
];

pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

/// Full precision or int8 (`int8` for a language model means 4-bit, as such models are given).
pub fn variant_uk(job: Job, variant: &str) -> &'static str {
    match (job, variant) {
        (Job::Llm, _) => "4 біти",
        (_, "full") => "повна точність",
        (_, "int8") => "стиснена (int8)",
        _ => "",
    }
}

/// What a job gets.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub job: Job,
    /// A [`MODELS`] id; for dictation and video frames the settings are the choice and the model is
    /// `""` (dictation uses the speech model).
    pub model: String,
    /// `full`, `int8` or `""`.
    pub variant: String,
    pub place: Place,
    pub threads: Option<usize>,
    /// Numbers of the job: `every`, `max_frames`, `max_side` (frames), `det_max_side` (text),
    /// `draft_every` (dictation).
    pub settings: BTreeMap<String, f64>,
    /// Why, for the user.
    pub why: String,
    /// The user chose it (rather than accepting a proposal).
    pub by_user: bool,
}

impl Pick {
    fn new(job: Job, model: &str, variant: &str, place: Place) -> Pick {
        Pick {
            job,
            model: model.to_string(),
            variant: variant.to_string(),
            place,
            threads: None,
            settings: BTreeMap::new(),
            why: String::new(),
            by_user: false,
        }
    }

    fn set(mut self, k: &str, v: f64) -> Pick {
        self.settings.insert(k.to_string(), v);
        self
    }

    /// The same choice (who made it and why aside).
    pub fn same(&self, other: &Pick) -> bool {
        self.id() == other.id()
    }

    /// The choice as one string, for the window's lists.
    pub fn id(&self) -> String {
        let s: Vec<String> = self.settings.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!(
            "{}|{}|{}|{}|{}",
            self.model,
            self.variant,
            self.place.key(),
            self.threads.map_or(String::new(), |t| t.to_string()),
            s.join(",")
        )
    }

    /// For the user: «мовлення — велика швидка модель (large-v3-turbo), повна точність, на відеокарті».
    pub fn line_uk(&self) -> String {
        format!("{} — {}", self.job.uk(), self.what_uk())
    }

    /// The choice without the job's name.
    pub fn what_uk(&self) -> String {
        let s = |k: &str| self.settings.get(k).copied().unwrap_or(0.0);
        match self.job {
            Job::Dictation => format!(
                "та сама модель, що й для мовлення; чернетка щонайчастіше раз на {} с",
                fmt_num(s("draft_every"))
            ),
            Job::Frames => format!(
                "кадр не частіше ніж раз на {} с, до {} кадрів з відео, до {} пікселів",
                fmt_num(s("every")),
                s("max_frames"),
                s("max_side")
            ),
            _ => {
                let m = model(&self.model).map_or(self.model.as_str(), |m| m.uk);
                let mut parts = vec![m.to_string()];
                let v = variant_uk(self.job, &self.variant);
                if !v.is_empty() {
                    parts.push(v.to_string());
                }
                parts.push(self.place.uk().to_string());
                if self.job == Job::Ocr {
                    if let Some(side) = self.settings.get("det_max_side") {
                        parts.push(format!("фото до {side} пікселів"));
                    }
                }
                let mut t = parts.join(", ");
                if !self.job.ready() {
                    t.push_str(" (ще не в програмі, для довідки)");
                }
                t
            }
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "job": self.job.key(), "model": self.model, "variant": self.variant,
            "place": self.place.key(), "threads": self.threads, "settings": self.settings,
            "why": self.why, "by_user": self.by_user,
            "id": self.id(), "line": self.line_uk(), "what": self.what_uk(),
            "job_uk": self.job.uk(), "ready": self.job.ready(),
        })
    }

    pub fn from_json(v: &Value) -> Option<Pick> {
        Some(Pick {
            job: Job::from_key(v["job"].as_str()?)?,
            model: v["model"].as_str().unwrap_or("").to_string(),
            variant: v["variant"].as_str().unwrap_or("").to_string(),
            place: Place::from_key(v["place"].as_str().unwrap_or("auto")).unwrap_or_default(),
            threads: v["threads"].as_u64().map(|t| t as usize),
            settings: v["settings"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, x)| Some((k.clone(), x.as_f64()?)))
                        .collect()
                })
                .unwrap_or_default(),
            why: v["why"].as_str().unwrap_or("").to_string(),
            by_user: v["by_user"].as_bool().unwrap_or(false),
        })
    }
}

fn fmt_num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        format!("{x}").replace('.', ",")
    }
}

/// A choice for every job.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub picks: Vec<Pick>,
    /// Things the user should know about the choice as a whole.
    pub notes: Vec<String>,
    /// Whether the speed test of the model ran (else the choice rests on what the device is).
    pub measured: bool,
}

impl Profile {
    pub fn get(&self, job: Job) -> Option<&Pick> {
        self.picks.iter().find(|p| p.job == job)
    }

    /// Put a pick in place of the job's one.
    pub fn put(&mut self, pick: Pick) {
        self.picks.retain(|p| p.job != pick.job);
        self.picks.push(pick);
        self.picks
            .sort_by_key(|p| Job::ALL.iter().position(|j| *j == p.job).unwrap_or(99));
    }

    pub fn lines_uk(&self) -> Vec<String> {
        self.picks.iter().map(Pick::line_uk).collect()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "picks": self.picks.iter().map(Pick::to_json).collect::<Vec<_>>(),
            "notes": self.notes, "measured": self.measured,
        })
    }

    pub fn from_json(v: &Value) -> Profile {
        Profile {
            picks: v["picks"]
                .as_array()
                .map(|a| a.iter().filter_map(Pick::from_json).collect())
                .unwrap_or_default(),
            notes: v["notes"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default(),
            measured: v["measured"].as_bool().unwrap_or(false),
        }
    }
}

/// How fast the processor is for models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cpu {
    Weak,
    Medium,
    Strong,
}

/// The tiny model on the processor (ms) or, without that, threads and memory.
pub fn cpu_tier(probe: &Probe, bench: Option<&Bench>) -> Cpu {
    let by_ram = |t: Cpu| {
        if probe.ram_mb > 0 && probe.ram_mb < 7 * 1024 {
            t.min(Cpu::Medium)
        } else {
            t
        }
    };
    if let Some(ms) = bench.and_then(|b| b.ms(Place::Cpu)) {
        return by_ram(if ms <= 4.0 {
            Cpu::Strong
        } else if ms <= 10.0 {
            Cpu::Medium
        } else {
            Cpu::Weak
        });
    }
    let avx2 = probe.features.iter().any(|f| f == "avx2" || f == "neon");
    by_ram(if probe.threads >= 12 && avx2 {
        Cpu::Strong
    } else if probe.threads >= 6 {
        Cpu::Medium
    } else {
        Cpu::Weak
    })
}

/// The graphics card the models use, if any.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub place: Place,
    pub name: String,
    /// Memory the models may fill, MB.
    pub memory_mb: u64,
    /// Times faster than the processor on the tiny model, when measured.
    pub speedup: Option<f64>,
}

/// Which card, and through what, from the speed test or, without it, from what the device is.
pub fn card(probe: &Probe, bench: Option<&Bench>) -> Option<Card> {
    let memory = |place: Place| -> (String, u64) {
        let g: Option<&Gpu> = match place {
            Place::Cuda => probe.cuda_gpu(),
            _ => probe.directml_gpu(),
        };
        match g {
            Some(g) if g.vram_mb >= 1024 => (g.name.clone(), g.vram_mb),
            // built into the processor: it borrows main memory
            Some(g) => (g.name.clone(), (probe.ram_mb / 4).min(4096)),
            None => ("відеокарта".to_string(), 0),
        }
    };
    let measured = bench.is_some_and(|b| b.ms(Place::Cpu).is_some());
    if measured {
        let (place, speedup) = bench?.best_gpu()?;
        if speedup < 1.5 {
            return None;
        }
        let (name, memory_mb) = memory(place);
        return Some(Card {
            place,
            name,
            memory_mb,
            speedup: Some(speedup),
        });
    }
    let g = probe.best_gpu()?;
    let place = if probe.os == "windows" {
        Place::DirectMl
    } else if g.vendor == crate::probe::Vendor::Nvidia && probe.os == "linux" {
        Place::Cuda
    } else {
        return None;
    };
    Some(Card {
        place,
        name: g.name.clone(),
        memory_mb: g.vram_mb,
        speedup: None,
    })
}

/// «у 3 рази», «у 8 разів».
fn times_suffix(n: u64) -> &'static str {
    if (2..=4).contains(&(n % 10)) && !(12..=14).contains(&(n % 100)) {
        "и"
    } else {
        "ів"
    }
}

fn threads_for(probe: &Probe) -> usize {
    probe.threads.saturating_sub(2).clamp(1, 8)
}

fn gb(mb: u64) -> String {
    format!("{:.0} ГБ", mb as f64 / 1024.0)
}

/// Step down to a smaller model of the job while the chosen one would fill more than a quarter of the
/// free disk.
fn fit_disk(probe: &Probe, job: Job, id: &str, variant: &str) -> (&'static str, bool) {
    let models: Vec<&Model> = MODELS.iter().filter(|m| m.job == job).collect();
    let mut i = models.iter().position(|m| m.id == id).unwrap_or(0);
    let Some(free) = probe.disk_free_mb else {
        return (models[i].id, false);
    };
    let size = |m: &Model| if variant == "int8" && m.int8_mb > 0 { m.int8_mb } else { m.full_mb };
    let start = i;
    while i > 0 && size(models[i]) * 4 > free {
        i -= 1;
    }
    (models[i].id, i != start)
}

/// The proposal for this device.
pub fn choose(probe: &Probe, bench: Option<&Bench>) -> Profile {
    let cpu = cpu_tier(probe, bench);
    let card = card(probe, bench);
    let threads = threads_for(probe);
    let measured = bench.is_some_and(|b| b.ms(Place::Cpu).is_some());
    let mut notes = Vec::new();
    let card_why = |c: &Card| match c.speedup {
        Some(x) => format!(
            "{}: пробна модель на ній у {:.0} раз{} швидша, ніж на процесорі",
            c.name,
            x,
            times_suffix(x.round() as u64)
        ),
        None => format!(
            "{} ({} своєї пам'яті); швидкість ще не заміряна, бо немає ONNX Runtime",
            c.name,
            gb(c.memory_mb)
        ),
    };
    let cpu_uk = match cpu {
        Cpu::Strong => "швидкий процесор",
        Cpu::Medium => "процесор середньої швидкості",
        Cpu::Weak => "повільний процесор",
    };

    // speech: as large as the card (or the processor) allows
    let mut speech = match &card {
        Some(c) if c.memory_mb >= 6000 => {
            let mut p = Pick::new(Job::Speech, "whisper-large-v3-turbo", "full", c.place);
            p.why = format!("{}; вміщається найточніша швидка модель", card_why(c));
            p
        }
        Some(c) if c.memory_mb >= 2500 => {
            let mut p = Pick::new(Job::Speech, "whisper-small", "full", c.place);
            p.why = format!("{}; більша модель не вміститься в {}", card_why(c), gb(c.memory_mb));
            p
        }
        _ => {
            let id = if cpu == Cpu::Strong && probe.ram_mb >= 7 * 1024 {
                "whisper-small"
            } else {
                "whisper-base"
            };
            let mut p = Pick::new(Job::Speech, id, "int8", Place::Cpu);
            p.threads = Some(threads);
            p.why = match &card {
                None if probe.best_gpu().is_some() && measured => format!(
                    "{cpu_uk}; на відеокарті пробна модель не була помітно швидшою, тож стиснена модель на процесорі"
                ),
                _ => format!(
                    "{cpu_uk}, без окремої відеокарти: стиснена модель на процесорі{}",
                    if id == "whisper-base" { "; середня тут була б надто повільна" } else { "" }
                ),
            };
            p
        }
    };
    let (fit, smaller) = fit_disk(probe, Job::Speech, &speech.model, &speech.variant);
    if smaller {
        speech.model = fit.to_string();
        speech.why.push_str("; менша, бо на диску мало місця");
    }

    // dictation: the same model, drafts as often as the device keeps up
    let draft_every = if card.is_some() || cpu == Cpu::Strong {
        1.0
    } else if cpu == Cpu::Medium {
        1.5
    } else {
        2.5
    };
    let mut dictation = Pick::new(Job::Dictation, "", "", Place::Auto).set("draft_every", draft_every);
    dictation.why = if draft_every <= 1.0 {
        "пристрій встигає давати чернетку щосекунди".into()
    } else {
        "щоб чернетки не відставали від мовлення, вони рідші".into()
    };

    // text on pictures
    let mut ocr = match &card {
        Some(c) => {
            let mut p = Pick::new(Job::Ocr, "ppocr-server", "full", c.place).set("det_max_side", 1600.0);
            p.why = format!("{}: точні моделі й більші фото без затримок", card_why(c));
            p
        }
        None => {
            let side = if cpu == Cpu::Weak { 960.0 } else { 1280.0 };
            let mut p = Pick::new(Job::Ocr, "ppocr-mobile", "full", Place::Cpu).set("det_max_side", side);
            p.threads = Some(threads);
            p.why = format!("{cpu_uk}: легкі моделі на процесорі майже такі ж точні й набагато швидші");
            p
        }
    };
    let (fit, smaller) = fit_disk(probe, Job::Ocr, &ocr.model, "full");
    if smaller {
        ocr.model = fit.to_string();
        ocr.why.push_str("; легші, бо на диску мало місця");
    }

    // faces
    let faces = match &card {
        Some(c) if c.memory_mb >= 2048 => {
            let mut p = Pick::new(Job::Faces, "yunet+sface", "full", c.place);
            p.why = "моделі облич малі, але на відеокарті тисячі фото йдуть швидше".into();
            p
        }
        _ => {
            let mut p = Pick::new(Job::Faces, "yunet+sface", "full", Place::Cpu);
            p.threads = Some(threads.min(4));
            p.why = "моделі облич малі, процесор з ними справляється".into();
            p
        }
    };

    // speakers: small, on the processor, leaving the card to speech
    let mut voices = Pick::new(Job::Voices, "voices", "full", Place::Cpu);
    voices.threads = Some(2);
    voices.why = "модель голосів мала; на процесорі вона не забирає відеокарту в мовлення".into();

    // video frames
    let (every, max_frames, max_side) = match (card.is_some(), cpu) {
        (true, _) | (_, Cpu::Strong) => (2.0, 40.0, 1280.0),
        (_, Cpu::Medium) => (3.0, 30.0, 1280.0),
        _ => (5.0, 20.0, 960.0),
    };
    let mut frames = Pick::new(Job::Frames, "", "", Place::Cpu)
        .set("every", every)
        .set("max_frames", max_frames)
        .set("max_side", max_side);
    frames.why = if every <= 2.0 {
        "звичайна густина кадрів".into()
    } else {
        format!("{cpu_uk}: менше кадрів, щоб відео не забирали весь час")
    };

    // search by meaning (not in the program yet)
    let mut embeddings = match &card {
        Some(c) => {
            let mut p = Pick::new(Job::Embeddings, "multilingual-e5-base", "full", c.place);
            p.why = format!("{} вистачає й для більшої моделі", c.name);
            p
        }
        None => {
            let mut p = Pick::new(Job::Embeddings, "multilingual-e5-small", "int8", Place::Cpu);
            p.threads = Some(threads);
            p.why = "мала стиснена модель на процесорі".into();
            p
        }
    };
    let (fit, _) = fit_disk(probe, Job::Embeddings, &embeddings.model, &embeddings.variant);
    embeddings.model = fit.to_string();

    // a language model (not in the program yet)
    let llm = match &card {
        Some(c) if c.memory_mb >= 7000 && c.place != Place::Cpu => {
            let mut p = Pick::new(Job::Llm, "llm-8b", "int8", c.place);
            p.why = format!("{} своєї пам'яті вміщають модель до 8 млрд параметрів у 4 бітах", gb(c.memory_mb));
            p
        }
        Some(c) if c.memory_mb >= 4000 => {
            let mut p = Pick::new(Job::Llm, "llm-4b", "int8", c.place);
            p.why = format!("{} пам'яті вистачить на модель до 4 млрд параметрів", gb(c.memory_mb));
            p
        }
        _ => {
            let id = if probe.ram_mb >= 15 * 1024 && cpu == Cpu::Strong { "llm-4b" } else { "llm-1b" };
            let mut p = Pick::new(Job::Llm, id, "int8", Place::Cpu);
            p.threads = Some(threads);
            p.why = "без відеокарти мовна модель іде на процесорі, тож лише невелика й повільніше".into();
            p
        }
    };

    if !measured {
        notes.push(
            "Швидкість моделей ще не заміряна (немає ONNX Runtime), тож вибір іде з того, що є в пристрої. Після встановлення перевір ще раз."
                .into(),
        );
    }
    if probe.has_battery {
        notes.push(
            "Це ноутбук: на батареї важка фонова робота чекає на мережу, якщо не ввімкнено «працювати й від батареї». Голосові нотатки розбираються завжди, тією ж моделлю мовлення."
                .into(),
        );
    }
    if speech.place.gpu() && speech.place == Place::DirectMl && probe.cuda_gpu().is_some() {
        notes.push(
            "Для відеокарти NVIDIA обрано DirectML: йому досить пакета ONNX Runtime з DirectML. CUDA може бути швидшою, але потребує CUDA 12 і cuDNN; якщо встановиш їх і ONNX Runtime для GPU, перевірка це заміряє."
                .into(),
        );
    }
    if let Some(g) = probe.cuda_gpu() {
        if g.compute.is_some_and(|c| c < (7, 5)) {
            notes.push(format!(
                "{} — старше покоління (Pascal): половинна точність (fp16) на ній повільна, тому моделі в повній точності.",
                g.name
            ));
        }
    }

    Profile {
        picks: vec![speech, dictation, ocr, faces, voices, frames, embeddings, llm],
        notes,
        measured,
    }
}

/// The other choices the user may make for a job on this device (the proposal among them).
pub fn options(job: Job, probe: &Probe) -> Vec<Pick> {
    let mut places = vec![Place::Cpu];
    if probe.cuda_gpu().is_some() {
        places.push(Place::Cuda);
    }
    if probe.directml_gpu().is_some() {
        places.push(Place::DirectMl);
    }
    let threads = threads_for(probe);
    let mut out = Vec::new();
    match job {
        Job::Dictation => {
            for d in [1.0, 1.5, 2.5] {
                out.push(Pick::new(job, "", "", Place::Auto).set("draft_every", d));
            }
        }
        Job::Frames => {
            for (e, n, s) in [(2.0, 40.0, 1280.0), (3.0, 30.0, 1280.0), (5.0, 20.0, 960.0)] {
                out.push(
                    Pick::new(job, "", "", Place::Cpu)
                        .set("every", e)
                        .set("max_frames", n)
                        .set("max_side", s),
                );
            }
        }
        _ => {
            for m in MODELS.iter().filter(|m| m.job == job) {
                for &place in &places {
                    let variants: Vec<&str> = match (m.int8_mb > 0, m.full_mb > 0, place.gpu()) {
                        // int8 runs slowly on the card: full precision there
                        (_, true, true) => vec!["full"],
                        (true, true, false) => vec!["int8", "full"],
                        (true, false, _) => vec!["int8"],
                        _ => vec!["full"],
                    };
                    for v in variants {
                        let mut p = Pick::new(job, m.id, v, place);
                        if place == Place::Cpu {
                            p.threads = Some(match job {
                                Job::Voices => 2,
                                Job::Faces => threads.min(4),
                                _ => threads,
                            });
                        }
                        if job == Job::Ocr {
                            for side in [960.0, 1280.0, 1600.0] {
                                out.push(p.clone().set("det_max_side", side));
                            }
                        } else {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::OnnxRun;
    use crate::probe::{Gpu, Vendor};

    /// His desktop: Windows, GTX 1070 8 GB (Pascal, compute 6.1), a desktop processor.
    pub fn gtx1070_pc() -> Probe {
        Probe {
            os: "windows".into(),
            machine: "DESKTOP".into(),
            cpu: "Intel(R) Core(TM) i7-8700 CPU @ 3.20GHz".into(),
            threads: 12,
            features: vec!["avx2".into(), "fma".into()],
            ram_mb: 32 * 1024,
            ram_free_mb: 20 * 1024,
            gpus: vec![Gpu {
                name: "NVIDIA GeForce GTX 1070".into(),
                vendor: Vendor::Nvidia,
                vram_mb: 8192,
                compute: Some((6, 1)),
                driver: Some("582.78".into()),
            }],
            disk_free_mb: Some(900 * 1024),
            has_battery: false,
        }
    }

    /// His laptop: ASUS Zenbook 14 OLED UX3405CA, Core Ultra with Intel Arc graphics built in, no card of
    /// its own.
    pub fn zenbook() -> Probe {
        Probe {
            os: "windows".into(),
            machine: "ZENBOOK".into(),
            cpu: "Intel(R) Core(TM) Ultra 7 255H".into(),
            threads: 16,
            features: vec!["avx2".into(), "fma".into(), "avx_vnni".into()],
            ram_mb: 16 * 1024,
            ram_free_mb: 8 * 1024,
            gpus: vec![Gpu {
                name: "Intel(R) Arc(TM) 140T GPU (16GB)".into(),
                vendor: Vendor::Intel,
                vram_mb: 128,
                compute: None,
                driver: None,
            }],
            disk_free_mb: Some(300 * 1024),
            has_battery: true,
        }
    }

    fn bench(cpu: f64, cuda: Option<f64>, dml: Option<f64>) -> Bench {
        let run = |place, ms: Option<f64>| OnnxRun {
            place,
            ms,
            error: ms.is_none().then(|| "не запустилась".to_string()),
        };
        Bench {
            onnx: vec![run(Place::Cpu, Some(cpu)), run(Place::Cuda, cuda), run(Place::DirectMl, dml)],
            ..Default::default()
        }
    }

    #[test]
    fn gtx1070_without_a_runtime_yet_gets_the_big_model_on_directml() {
        let p = choose(&gtx1070_pc(), None);
        let speech = p.get(Job::Speech).unwrap();
        assert_eq!(speech.model, "whisper-large-v3-turbo");
        assert_eq!(speech.variant, "full");
        assert_eq!(speech.place, Place::DirectMl);
        assert_eq!(p.get(Job::Ocr).unwrap().model, "ppocr-server");
        assert_eq!(p.get(Job::Faces).unwrap().place, Place::DirectMl);
        assert_eq!(p.get(Job::Voices).unwrap().place, Place::Cpu);
        assert_eq!(p.get(Job::Dictation).unwrap().settings["draft_every"], 1.0);
        assert_eq!(p.get(Job::Llm).unwrap().model, "llm-8b");
        assert!(!p.measured);
        assert!(p.notes.iter().any(|n| n.contains("Pascal")));
        assert!(speech.line_uk().starts_with("мовлення — велика швидка модель (large-v3-turbo), повна точність, на відеокарті (DirectML)"));
    }

    #[test]
    fn gtx1070_takes_cuda_when_the_test_finds_it_faster() {
        let p = choose(&gtx1070_pc(), Some(&bench(12.0, Some(1.5), Some(2.5))));
        assert_eq!(p.get(Job::Speech).unwrap().place, Place::Cuda);
        assert!(p.get(Job::Speech).unwrap().why.contains("8 разів"));
        assert!(p.measured);
        // CUDA missing (no CUDA 12 / cuDNN): DirectML
        let p = choose(&gtx1070_pc(), Some(&bench(12.0, None, Some(2.5))));
        assert_eq!(p.get(Job::Speech).unwrap().place, Place::DirectMl);
        assert_eq!(p.get(Job::Ocr).unwrap().place, Place::DirectMl);
    }

    #[test]
    fn a_card_that_is_not_faster_is_not_used() {
        let p = choose(&gtx1070_pc(), Some(&bench(3.0, None, Some(2.6))));
        let s = p.get(Job::Speech).unwrap();
        assert_eq!(s.place, Place::Cpu);
        assert_eq!(s.variant, "int8");
        assert!(s.why.contains("не була помітно швидшою"));
    }

    #[test]
    fn zenbook_runs_on_the_processor_until_the_test_says_otherwise() {
        let p = choose(&zenbook(), None);
        let s = p.get(Job::Speech).unwrap();
        assert_eq!(s.place, Place::Cpu);
        assert_eq!(s.model, "whisper-small");
        assert_eq!(s.variant, "int8");
        assert_eq!(s.threads, Some(8));
        assert_eq!(p.get(Job::Ocr).unwrap().model, "ppocr-mobile");
        assert_eq!(p.get(Job::Faces).unwrap().place, Place::Cpu);
        assert!(p.notes.iter().any(|n| n.contains("ноутбук")));
        assert_eq!(p.get(Job::Llm).unwrap().model, "llm-4b");
        // the built-in Arc measured clearly faster: it borrows main memory, so small speech on it
        let p = choose(&zenbook(), Some(&bench(5.0, None, Some(1.6))));
        let s = p.get(Job::Speech).unwrap();
        assert_eq!(s.place, Place::DirectMl);
        assert_eq!(s.model, "whisper-small");
        assert_eq!(s.variant, "full");
    }

    #[test]
    fn a_slow_small_laptop_gets_light_models_and_fewer_frames() {
        let mut old = zenbook();
        old.threads = 4;
        old.features = vec![];
        old.ram_mb = 4 * 1024;
        old.gpus.clear();
        let p = choose(&old, None);
        assert_eq!(p.get(Job::Speech).unwrap().model, "whisper-base");
        assert_eq!(p.get(Job::Dictation).unwrap().settings["draft_every"], 2.5);
        assert_eq!(p.get(Job::Frames).unwrap().settings["every"], 5.0);
        assert_eq!(p.get(Job::Ocr).unwrap().settings["det_max_side"], 960.0);
        assert_eq!(p.get(Job::Llm).unwrap().model, "llm-1b");
    }

    #[test]
    fn little_free_disk_means_a_smaller_model() {
        let mut pc = gtx1070_pc();
        pc.disk_free_mb = Some(6 * 1024);
        let s = choose(&pc, None);
        let s = s.get(Job::Speech).unwrap();
        assert_eq!(s.model, "whisper-small");
        assert!(s.why.contains("мало місця"));
    }

    #[test]
    fn linux_with_nvidia_uses_cuda_and_mac_uses_the_processor() {
        let mut pc = gtx1070_pc();
        pc.os = "linux".into();
        assert_eq!(choose(&pc, None).get(Job::Speech).unwrap().place, Place::Cuda);
        let mut mac = zenbook();
        mac.os = "macos".into();
        assert_eq!(choose(&mac, None).get(Job::Speech).unwrap().place, Place::Cpu);
    }

    #[test]
    fn options_hold_the_proposal_and_no_int8_on_the_card() {
        for probe in [gtx1070_pc(), zenbook()] {
            let p = choose(&probe, None);
            for pick in p.picks.iter().filter(|p| p.job.ready() && p.job != Job::Dictation) {
                let opts = options(pick.job, &probe);
                assert!(opts.iter().any(|o| o.same(pick)), "{:?} not among options", pick.job);
                assert!(opts.iter().all(|o| !(o.place.gpu() && o.variant == "int8")));
            }
        }
        let opts = options(Job::Speech, &zenbook());
        assert!(opts.iter().any(|o| o.place == Place::DirectMl));
        assert!(!opts.iter().any(|o| o.place == Place::Cuda));
    }

    #[test]
    fn picks_survive_json() {
        let p = choose(&gtx1070_pc(), None);
        assert_eq!(Profile::from_json(&p.to_json()), p);
    }
}
