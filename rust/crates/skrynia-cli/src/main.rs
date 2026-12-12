//! `skrynia-rs`: a command line for trying the Rust core on a test archive, until the Tauri shell exists.
//!
//! It works on a data folder of its own (`--data`), like the Python app's `--data`. Importing is allowed
//! only into an archive whose originals folder is inside that data folder, so a copy of the real
//! archive (whose originals stay where they are) is read, never written into its originals.
//!
//! Nothing is downloaded here: `setup` copies files the user downloaded himself into the data folder.

use skrynia_device::probe::{machine_name, Probe};
use skrynia_device::state::{State as DeviceState, Status as DeviceStatus};
use skrynia_device::{options as device_options, Job};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use rusqlite::Connection;
use skrynia_faces::{job as faces, onnx as face_onnx, people};
use skrynia_import::import;
use skrynia_media::{playback, tools::Tools};
use skrynia_ocr::{job as ocr, onnx, pipeline::Config};
use skrynia_parse::parse::{self, Options};
use skrynia_speech::speakers::VoiceEngine;
use skrynia_speech::{job as speech, onnx as speech_onnx, voices as voice_onnx};
use skrynia_store::{Archive, Priority, Writer};

const HELP: &str = "\
skrynia-rs — перевірка ядра Скрині на Rust (тестовий архів)

  skrynia-rs --data ПАПКА status                 що в архіві
  skrynia-rs --data ПАПКА upgrade                оновити архів зі схеми 8 до 9 (спершу копія бази поруч)
  skrynia-rs --data ПАПКА import ПАПКА_З_ФАЙЛАМИ імпорт і розбір (лише в архів цієї папки даних)
  skrynia-rs --data ПАПКА parse                  дорозібрати файли в черзі
  skrynia-rs --data ПАПКА reparse                розібрати всі файли наново
  skrynia-rs --data ПАПКА duplicates             знайти дублікати (лише пропозиції)
  skrynia-rs --data ПАПКА suggest                пропозиції міток через графи
  skrynia-rs --data ПАПКА setup [--ffmpeg ФАЙЛ] [--onnxruntime ФАЙЛ]
                         [--ocr-det ФАЙЛ --ocr-rec ФАЙЛ --ocr-dict ФАЙЛ [--ocr-name НАЗВА]]
                         [--face-det ФАЙЛ --face-rec ФАЙЛ [--face-name НАЗВА]]
                         [--speech ПАПКА_МОДЕЛІ [--speech-variant quantized] [--speech-name НАЗВА]]
                         [--voice ФАЙЛ [--voice-name НАЗВА] [--voice-same 0.5]]
                                                 покласти інструменти й моделі в папку даних
  skrynia-rs --data ПАПКА device                 що це за пристрій, пропозиція моделей і що підтверджено
  skrynia-rs --data ПАПКА device test            перевірити швидкість (кілька секунд) і запропонувати моделі
  skrynia-rs --data ПАПКА device accept [РОБОТА…] прийняти пропозицію (усю або для цих робіт: speech,
                                                 dictation, ocr, faces, voices, frames)
  skrynia-rs --data ПАПКА device options РОБОТА  інші варіанти для роботи, з номерами
  skrynia-rs --data ПАПКА device choose РОБОТА НОМЕР
                                                 обрати свій варіант
  skrynia-rs --data ПАПКА playback [--limit N]   зробити копії відео, які браузер не відкриє
  skrynia-rs --data ПАПКА ocr [--limit N]        розпізнати текст на фото, сканах, у документах і кадрах відео
  skrynia-rs --data ПАПКА speech [--limit N] [--language uk]
                                                 голос у текст: голосові, аудіо і звук відео
                                                 (з моделлю голосів ще й хто говорить)
  skrynia-rs --data ПАПКА dictate ФАЙЛ [--pace real|fast] [--language uk]
                                                 перевірка диктування: запис подається як із мікрофона
  skrynia-rs --data ПАПКА text ЧАСТИНА_НАЗВИ     показати прочитаний, розпізнаний і почутий текст файла
  skrynia-rs --data ПАПКА faces [--limit N]      знайти обличчя на фото й у відео, запропонувати групи
  skrynia-rs --data ПАПКА people [--limit N]     показати групи облич (лише пропозиції)
  skrynia-rs --data ПАПКА name НОМЕР ІМ'Я        назвати всі обличчя групи з цим номером (твоє рішення)
  skrynia-rs --data ПАПКА search СЛОВА           пошук

Ctrl+C зупиняє роботу; незакінчений файл повернеться в чергу через 10 хвилин.";

struct Args {
    data: PathBuf,
    command: String,
    rest: Vec<String>,
}

impl Args {
    fn parse() -> Result<Args, String> {
        let mut data = std::env::var_os("SKRYNIA_DATA").map(PathBuf::from);
        let mut words = Vec::new();
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            if a == "--data" {
                data = Some(it.next().ok_or("після --data потрібна папка")?.into());
            } else if a == "-h" || a == "--help" {
                return Err(String::new());
            } else {
                words.push(a);
            }
        }
        let data = data.ok_or("потрібна папка даних: --data ПАПКА")?;
        if words.is_empty() {
            return Err(String::new());
        }
        let command = words.remove(0);
        Ok(Args {
            data,
            command,
            rest: words,
        })
    }

    /// The value after `--name`.
    fn opt(&self, name: &str) -> Option<&str> {
        let i = self.rest.iter().position(|a| a == name)?;
        self.rest.get(i + 1).map(String::as_str)
    }

    fn limit(&self) -> Result<Option<usize>, String> {
        self.opt("--limit")
            .map(|v| v.parse().map_err(|_| format!("--limit: не число: {v}")))
            .transpose()
    }

    /// Words that are not options or their values.
    fn plain(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut skip = false;
        for a in &self.rest {
            if skip {
                skip = false;
            } else if a.starts_with("--") {
                skip = true;
            } else {
                out.push(a.as_str());
            }
        }
        out
    }
}

type Res<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn db(data: &Path) -> PathBuf {
    data.join("skrynia.sqlite")
}

/// Open an existing archive with its writer and a reader.
fn open(data: &Path) -> Res<(Writer, Connection)> {
    let path = db(data);
    if !path.is_file() {
        return Err(format!(
            "у {} немає архіву (skrynia.sqlite); для нового архіву почни з import",
            data.display()
        ));
    }
    let archive = Archive::open(&path).map_err(|e| match e {
        skrynia_store::Error::SchemaVersion { found, expected } => schema_message(found, expected),
        e => err(e),
    })?;
    let writer = Writer::start(archive);
    let reader = Archive::reader(&path).map_err(err)?;
    Ok((writer, reader))
}

fn schema_message(found: i64, expected: i64) -> String {
    if found == skrynia_store::upgrade::PREVIOUS_VERSION {
        format!(
            "архів має схему {found}, а ядро працює зі схемою {expected}. Онови його командою upgrade: \
             спершу поруч буде записано повну копію бази, тоді архів оновиться."
        )
    } else {
        format!(
            "архів має версію схеми {found}, а ядро працює лише з версією {expected}. Старіший архів \
             спершу треба перевести на мітки з UUID у Python-версії (migrate-labels), тоді зроби нову копію."
        )
    }
}

/// Bring a schema 8 archive up to the current schema, after a full copy of its database.
fn upgrade_cmd(data: &Path) -> Res<()> {
    let path = db(data);
    if !path.is_file() {
        return Err(format!(
            "у {} немає архіву (skrynia.sqlite)",
            data.display()
        ));
    }
    let done = skrynia_store::upgrade::upgrade(&path).map_err(|e| match e {
        skrynia_store::Error::SchemaVersion { found, expected } => schema_message(found, expected),
        e => err(e),
    })?;
    match done.backup {
        Some(copy) => println!(
            "Архів оновлено зі схеми {} до {}. Копія бази до оновлення: {}",
            done.from,
            skrynia_store::SCHEMA_VERSION,
            copy.display()
        ),
        None => println!("Архів уже має схему {}, нічого не змінено.", done.from),
    }
    Ok(())
}

fn count(con: &Connection, sql: &str) -> i64 {
    con.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
}

fn rows(con: &Connection, sql: &str) -> Vec<(String, i64)> {
    let Ok(mut st) = con.prepare(sql) else {
        return Vec::new();
    };
    st.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?.unwrap_or_default(),
            r.get(1)?,
        ))
    })
    .map(|m| m.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

fn status(data: &Path) -> Res<()> {
    let (_w, con) = open(data)?;
    println!("Архів: {}", db(data).display());
    println!(
        "Файлів: {} (у кошику {})",
        count(&con, "SELECT COUNT(*) FROM files"),
        count(
            &con,
            "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL"
        )
    );
    for (kind, n) in rows(
        &con,
        "SELECT kind, COUNT(*) FROM files GROUP BY kind ORDER BY 2 DESC",
    ) {
        println!("  {kind}: {n}");
    }
    println!("Черги:");
    let queues = rows(
        &con,
        "SELECT kind || ' / ' || state, COUNT(*) FROM tasks GROUP BY kind, state ORDER BY kind, state",
    );
    if queues.is_empty() {
        println!("  порожні");
    }
    for (k, n) in queues {
        println!("  {k}: {n}");
    }
    println!("Результати:");
    for (k, n) in rows(
        &con,
        "SELECT step || ' / ' || status, COUNT(*) FROM results GROUP BY step, status ORDER BY step, status",
    ) {
        println!("  {k}: {n}");
    }
    println!(
        "Пропозицій міток: {}",
        count(&con, "SELECT COUNT(*) FROM label_suggestions")
    );
    let tools = Tools::locate(data);
    println!(
        "ffmpeg: {}",
        tools.ffmpeg.as_ref().map_or(
            "не встановлено (setup --ffmpeg)".to_string(),
            |p| p.display().to_string()
        )
    );
    println!(
        "Моделі тексту: {}",
        match onnx::Models::locate(data) {
            Ok(m) => format!(
                "{} ({})",
                m.name,
                m.det.parent().unwrap_or(Path::new("")).display()
            ),
            Err(_) => "не встановлено (setup --ocr-det …)".to_string(),
        }
    );
    println!(
        "Моделі облич: {}",
        match face_onnx::Models::locate(data) {
            Ok(m) => format!(
                "{} ({})",
                m.name,
                m.det.parent().unwrap_or(Path::new("")).display()
            ),
            Err(_) => "не встановлено (setup --face-det …)".to_string(),
        }
    );
    println!(
        "Модель мовлення: {}",
        match speech_onnx::Models::locate(data) {
            Ok(m) => format!(
                "{} ({})",
                m.name,
                m.encoder.parent().unwrap_or(Path::new("")).display()
            ),
            Err(_) => "не встановлено (setup --speech …)".to_string(),
        }
    );
    println!(
        "Модель голосів: {}",
        match voice_onnx::VoiceModel::locate(data) {
            Ok(m) => format!("{} ({})", m.name, m.path.display()),
            Err(_) => "не встановлено (setup --voice …)".to_string(),
        }
    );
    println!(
        "ONNX Runtime: {}",
        if onnx::runtime_path(data).is_file() {
            onnx::runtime_path(data).display().to_string()
        } else {
            "не встановлено (setup --onnxruntime)".to_string()
        }
    );
    Ok(())
}

/// Reading options: queue playback copies and text recognition once their tools are installed.
fn options(data: &Path) -> Options {
    let mut opt = Options::for_archive(&db(data));
    opt.enqueue_playback = Tools::locate(data).ffmpeg.is_some();
    opt.enqueue_ocr = onnx::Models::locate(data).is_ok();
    opt.enqueue_faces = face_onnx::Models::locate(data).is_ok();
    opt.video_frames = opt.enqueue_playback;
    opt.enqueue_speech = opt.enqueue_playback && speech_onnx::Models::locate(data).is_ok();
    opt
}

/// Frames of videos for text and faces, through the ffmpeg of the setup step.
fn videos(data: &Path) -> ocr::Videos {
    ocr::Videos {
        tools: Tools::locate(data),
        ..Default::default()
    }
}

fn waiting_line(waiting: usize) {
    if waiting > 0 {
        println!("Відео чекають на ffmpeg (setup --ffmpeg): {waiting}");
    }
}

fn run_parse(writer: &Writer, reader: &Connection, data: &Path, limit: Option<usize>) -> Res<()> {
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let c = parse::run_queue(writer, reader, &options(data), limit, &stop, |n, _| {
        if n % 100 == 0 {
            eprintln!("  розібрано {n}…");
        }
    })
    .map_err(err)?;
    println!(
        "Розібрано: {} добре, {} без читача, {} з помилкою ({:.1} с)",
        c.ok,
        c.no_reader,
        c.error,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn import_cmd(data: &Path, args: &Args) -> Res<()> {
    let Some(src) = args.plain().first().map(PathBuf::from) else {
        return Err("потрібна папка з файлами: import ПАПКА".into());
    };
    let path = db(data);
    let originals = data.join("Оригінали");
    if !path.exists() {
        std::fs::create_dir_all(data).map_err(err)?;
        let mut archive = Archive::create(&path).map_err(err)?;
        archive.ensure_defaults(&originals).map_err(err)?;
        println!("Створено новий архів: {}", path.display());
    }
    let (writer, reader) = open(data)?;
    // never import into originals outside this data folder (a copy of the real archive points there)
    let (_, volume) = import::volume_path(&reader, None).map_err(err)?;
    let inside = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if !inside(&volume).starts_with(inside(data)) {
        return Err(format!(
            "оригінали цього архіву лежать поза папкою даних ({}). Імпорт у копію справжнього \
             архіву писав би в справжні оригінали, тому він тут заборонений. Для імпорту візьми нову \
             порожню папку даних.",
            volume.display()
        ));
    }
    let started = Instant::now();
    let s = import::import_folder(&writer, data, &src, |_| {}).map_err(err)?;
    println!(
        "Імпорт: {} файлів, нових {}, копій уже наявних {}, без змін {}, помилок {} ({:.1} с)",
        s.files,
        s.new,
        s.copies,
        s.unchanged,
        s.errors,
        started.elapsed().as_secs_f64()
    );
    for e in s.error_list.iter().take(10) {
        println!("  помилка: {e}");
    }
    run_parse(&writer, &reader, data, None)
}

fn reparse(data: &Path) -> Res<()> {
    let (writer, reader) = open(data)?;
    let n = writer
        .submit(Priority::Background, |con| {
            let ids: Vec<String> = {
                let mut st = con.prepare("SELECT id FROM files WHERE trashed_at IS NULL")?;
                let v = st
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                v
            };
            for id in &ids {
                skrynia_store::queue::enqueue(con, "parse", id, None, 50)?;
            }
            Ok(ids.len())
        })
        .wait()
        .map_err(err)?;
    println!("У черзі на розбір: {n}");
    run_parse(&writer, &reader, data, None)
}

fn duplicates(data: &Path) -> Res<()> {
    let (writer, _reader) = open(data)?;
    let s = skrynia_import::dups::refresh(&writer).map_err(err)?;
    println!(
        "Груп схожих файлів: {}, з них просять подивитися: {}. Нічого не видалено.",
        s.groups, s.ask
    );
    Ok(())
}

fn suggest(data: &Path) -> Res<()> {
    let (writer, _reader) = open(data)?;
    let started = Instant::now();
    let out = writer
        .submit(Priority::Background, |con| {
            let plan = skrynia_graphs::suggest::plan(con, &mut None)?;
            skrynia_graphs::suggest::publish(con, &plan)
        })
        .wait()
        .map_err(err)?;
    match out {
        skrynia_graphs::suggest::Published::Done { labels, suggested } => println!(
            "Мітки з позначками: {labels}; пропозицій: {suggested} ({:.1} с). Це лише пропозиції, \
             нічого не позначено.",
            started.elapsed().as_secs_f64()
        ),
        skrynia_graphs::suggest::Published::Retry => {
            println!("Архів змінився під час обчислення; запусти ще раз.")
        }
    }
    Ok(())
}

fn copy_into(src: &str, dir: &Path, name: &str) -> Res<PathBuf> {
    let src = PathBuf::from(src);
    if !src.is_file() {
        return Err(format!("немає файла {}", src.display()));
    }
    std::fs::create_dir_all(dir).map_err(err)?;
    let to = dir.join(name);
    std::fs::copy(&src, &to).map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(to)
}

fn setup(data: &Path, args: &Args) -> Res<()> {
    let tools = skrynia_media::tools::tools_dir(data);
    let mut did = false;
    if let Some(f) = args.opt("--ffmpeg") {
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let to = copy_into(f, &tools, name)?;
        // ffmpeg's own libraries, when it comes as a "shared" build
        if let Some(dir) = Path::new(f).parent() {
            for e in std::fs::read_dir(dir).map_err(err)?.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                    std::fs::copy(&p, tools.join(e.file_name())).map_err(err)?;
                }
            }
        }
        println!("ffmpeg → {}", to.display());
        did = true;
    }
    if let Some(f) = args.opt("--onnxruntime") {
        let target = onnx::runtime_path(data);
        let name = target.file_name().unwrap().to_string_lossy().to_string();
        let to = copy_into(f, &tools, &name)?;
        // the runtime's companions (providers, DirectML) from the same folder
        if let Some(dir) = Path::new(f).parent() {
            for e in std::fs::read_dir(dir).map_err(err)?.flatten() {
                let n = e.file_name().to_string_lossy().to_lowercase();
                if (n.starts_with("onnxruntime") || n.starts_with("directml"))
                    && e.path() != Path::new(f)
                {
                    std::fs::copy(e.path(), tools.join(e.file_name())).map_err(err)?;
                }
            }
        }
        println!("ONNX Runtime → {}", to.display());
        did = true;
    }
    let ocr = [
        args.opt("--ocr-det"),
        args.opt("--ocr-rec"),
        args.opt("--ocr-dict"),
    ];
    if ocr.iter().any(Option::is_some) {
        let [Some(det), Some(rec), Some(dict)] = ocr else {
            return Err(
                "для моделей тексту потрібні всі три: --ocr-det, --ocr-rec, --ocr-dict".into(),
            );
        };
        let dir = onnx::models_dir(data);
        copy_into(det, &dir, "det.onnx")?;
        copy_into(rec, &dir, "rec.onnx")?;
        copy_into(dict, &dir, "dict.txt")?;
        let name = args.opt("--ocr-name").unwrap_or("ppocr");
        std::fs::write(
            dir.join("model.json"),
            serde_json::json!({ "name": name }).to_string(),
        )
        .map_err(err)?;
        println!("Моделі тексту ({name}) → {}", dir.display());
        did = true;
    }
    let face = [args.opt("--face-det"), args.opt("--face-rec")];
    if face.iter().any(Option::is_some) {
        let [Some(det), Some(rec)] = face else {
            return Err("для моделей облич потрібні обидві: --face-det і --face-rec".into());
        };
        let dir = face_onnx::models_dir(data);
        copy_into(det, &dir, "det.onnx")?;
        copy_into(rec, &dir, "rec.onnx")?;
        let name = args.opt("--face-name").unwrap_or("yunet+sface");
        std::fs::write(
            dir.join("model.json"),
            serde_json::json!({ "name": name }).to_string(),
        )
        .map_err(err)?;
        println!("Моделі облич ({name}) → {}", dir.display());
        did = true;
    }
    if let Some(folder) = args.opt("--speech") {
        let name = setup_speech(data, Path::new(folder), args)?;
        println!(
            "Модель мовлення ({name}) → {}",
            speech_onnx::models_dir(data).display()
        );
        did = true;
    }
    if let Some(file) = args.opt("--voice") {
        let dir = voice_onnx::voices_dir(data);
        copy_into(file, &dir, "voice.onnx")?;
        let name = args.opt("--voice-name").map_or_else(
            || {
                Path::new(file)
                    .file_stem()
                    .map_or("voices".to_string(), |n| n.to_string_lossy().to_string())
            },
            str::to_string,
        );
        let mut json = serde_json::json!({ "name": name, "model": "voice.onnx" });
        if let Some(v) = args.opt("--voice-same") {
            let same: f64 = v
                .replace(',', ".")
                .parse()
                .ok()
                .filter(|x: &f64| (-1.0..=1.0).contains(x))
                .ok_or("--voice-same: число від -1 до 1, наприклад 0.5")?;
            json["same"] = same.into();
        }
        std::fs::write(dir.join("model.json"), json.to_string()).map_err(err)?;
        println!("Модель голосів ({name}) → {}", dir.display());
        did = true;
    }
    if !did {
        return Err(
            "нічого не вказано: --ffmpeg, --onnxruntime, --ocr-det/--ocr-rec/--ocr-dict, --face-det/--face-rec, --speech або --voice"
                .into(),
        );
    }
    Ok(())
}

/// Copy a Whisper-type ONNX model from the folder the user downloaded (with its `onnx` subfolder and
/// `tokenizer.json`): the encoder, the decoder and the decoder with past of one variant, each with its
/// weights file beside it (`….onnx_data`), under their own names.
fn setup_speech(data: &Path, folder: &Path, args: &Args) -> Res<String> {
    if !folder.is_dir() {
        return Err(format!("немає папки {}", folder.display()));
    }
    let onnx_dir = if folder.join("onnx").is_dir() {
        folder.join("onnx")
    } else {
        folder.to_path_buf()
    };
    let tokenizer = [
        folder.join("tokenizer.json"),
        onnx_dir.join("tokenizer.json"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .ok_or_else(|| format!("у {} немає tokenizer.json", folder.display()))?;
    let variants: Vec<String> = match args.opt("--speech-variant") {
        Some(v) if v.is_empty() || v == "full" => vec![String::new()],
        Some(v) => vec![format!("_{}", v.trim_start_matches('_'))],
        // full precision suits a graphics card; the smaller int8 file the processor
        None => vec![String::new(), "_quantized".into()],
    };
    let Some(suffix) = variants
        .iter()
        .find(|v| onnx_dir.join(format!("encoder_model{v}.onnx")).is_file())
    else {
        let mut found: Vec<String> = std::fs::read_dir(&onnx_dir)
            .map_err(err)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("encoder_model") && n.ends_with(".onnx"))
            .collect();
        found.sort();
        return Err(format!(
            "у {} немає encoder_model{}.onnx; є: {}",
            onnx_dir.display(),
            variants[0],
            if found.is_empty() {
                "нічого".to_string()
            } else {
                found.join(", ")
            }
        ));
    };
    let dir = speech_onnx::models_dir(data);
    std::fs::create_dir_all(&dir).map_err(err)?;
    let mut names = serde_json::Map::new();
    for (key, stem) in [
        ("encoder", "encoder_model"),
        ("decoder", "decoder_model"),
        ("decoder_with_past", "decoder_with_past_model"),
    ] {
        let file = format!("{stem}{suffix}.onnx");
        if !onnx_dir.join(&file).is_file() {
            if key == "decoder_with_past" {
                continue;
            }
            return Err(format!("у {} немає {file}", onnx_dir.display()));
        }
        for e in std::fs::read_dir(&onnx_dir).map_err(err)?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n == file || n.starts_with(&format!("{file}_data")) {
                eprintln!("  копіюю {n}…");
                copy_into(&e.path().to_string_lossy(), &dir, &n)?;
            }
        }
        names.insert(key.into(), file.into());
    }
    copy_into(&tokenizer.to_string_lossy(), &dir, "tokenizer.json")?;
    let name = args.opt("--speech-name").map_or_else(
        || {
            let base = folder
                .file_name()
                .map_or("whisper".to_string(), |n| n.to_string_lossy().to_string());
            format!("{base}{suffix}")
        },
        str::to_string,
    );
    names.insert("name".into(), name.clone().into());
    std::fs::write(
        dir.join("model.json"),
        serde_json::Value::Object(names).to_string(),
    )
    .map_err(err)?;
    Ok(name)
}

fn playback_cmd(data: &Path, args: &Args) -> Res<()> {
    let (writer, reader) = open(data)?;
    let tools = Tools::locate(data);
    if tools.ffmpeg.is_none() {
        return Err("ffmpeg не встановлено: setup --ffmpeg ШЛЯХ\\ffmpeg.exe".into());
    }
    let queued = playback::queue_all(&writer).map_err(err)?;
    println!("Відео в черзі: {queued}");
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let c = playback::run_queue(
        &writer,
        &reader,
        &tools,
        data,
        args.limit()?,
        &stop,
        |n, _| eprintln!("  відео {n}…"),
    )
    .map_err(err)?;
    println!(
        "Відкриваються як є: {}, зроблено копій: {}, не вдалося: {} ({:.1} с)",
        c.original,
        c.copied,
        c.failed,
        started.elapsed().as_secs_f64()
    );
    println!(
        "Копії лежать у {}",
        data.join("кеш").join("відео").display()
    );
    Ok(())
}

fn ocr_cmd(data: &Path, args: &Args) -> Res<()> {
    let (writer, reader) = open(data)?;
    let mut engine = onnx::OnnxEngine::load(data)?;
    let queued = ocr::queue_all(&writer).map_err(err)?;
    println!("Файлів у черзі на розпізнавання: {queued}");
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let c = ocr::run_queue_with(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        &videos(data),
        args.limit()?,
        &stop,
        |n, _| {
            if n % 10 == 0 {
                eprintln!("  розпізнано {n}…");
            }
        },
    )
    .map_err(err)?;
    println!(
        "З текстом: {}, без тексту: {}, не відкрилися: {} ({:.1} с)",
        c.text,
        c.empty,
        c.failed,
        started.elapsed().as_secs_f64()
    );
    waiting_line(c.waiting);
    if let Some(e) = c.engine_error {
        println!("Модель не спрацювала: {e}. Файли лишилися в черзі.");
    }
    Ok(())
}

fn speech_cmd(data: &Path, args: &Args) -> Res<()> {
    let (writer, reader) = open(data)?;
    let tools = Tools::locate(data);
    if tools.ffmpeg.is_none() {
        return Err("звук береться через ffmpeg: setup --ffmpeg ШЛЯХ\\ffmpeg.exe".into());
    }
    let (mut engine, tk) = speech_onnx::OnnxSpeech::load(data)?;
    let queued = speech::queue_all(&writer).map_err(err)?;
    println!("Записів і відео в черзі: {queued}");
    let mut sound = speech::Sound {
        tools,
        ..Default::default()
    };
    sound.options.language = args.opt("--language").map(str::to_string);
    // telling voices apart is a bonus: without the model, or if it does not load, the text is read anyway
    let mut voices = match voice_onnx::VoiceModel::locate(data) {
        Err(_) => {
            println!("Модель голосів не встановлено: текст буде без мовців (setup --voice …)");
            None
        }
        Ok(_) => match voice_onnx::OnnxVoices::load(data) {
            Ok((v, same)) => {
                if let Some(same) = same {
                    sound.voices.same = same;
                }
                Some(v)
            }
            Err(e) => {
                println!("Модель голосів не завантажилась: {e}. Текст буде без мовців.");
                None
            }
        },
    };
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let c = speech::run_queue(
        &writer,
        &reader,
        &mut engine,
        &tk,
        voices.as_mut().map(|v| v as &mut dyn VoiceEngine),
        &sound,
        args.limit()?,
        &stop,
        |n, _| eprintln!("  файл {n} готовий"),
        |_, s| eprintln!("    прочитано {:.0} с…", s),
    )
    .map_err(err)?;
    println!(
        "З мовленням: {}, без мовлення або без звуку: {}, не відкрилися: {} ({:.1} с)",
        c.spoken,
        c.silent,
        c.failed,
        started.elapsed().as_secs_f64()
    );
    if let Some(e) = c.engine_error {
        println!("Модель не спрацювала: {e}. Записи лишилися в черзі.");
    }
    println!("Подивитися текст: skrynia-rs --data … text ЧАСТИНА_НАЗВИ");
    Ok(())
}

/// Try the dictation core without a microphone: a recording is fed in quarter seconds, as a microphone
/// would (in real time, or as fast as it reads with `--pace fast`); drafts show on one line, finished
/// phrases below it.
fn dictate_cmd(data: &Path, args: &Args) -> Res<()> {
    use skrynia_speech::dictation::{self, Dictation, Event, Msg};
    use std::io::Write;
    let file = args.plain().join(" ");
    if file.is_empty() {
        return Err("потрібен файл із записом: dictate ФАЙЛ".into());
    }
    let tools = Tools::locate(data);
    if tools.ffmpeg.is_none() {
        return Err("звук береться через ffmpeg: setup --ffmpeg ШЛЯХ\\ffmpeg.exe".into());
    }
    let real = match args.opt("--pace") {
        None | Some("real") => true,
        Some("fast") => false,
        Some(p) => return Err(format!("--pace: real або fast, а не {p}")),
    };
    let stop = AtomicBool::new(false);
    let sound = skrynia_media::audio::samples(&tools, Path::new(&file), Some(600.0), &stop)
        .map_err(|e| format!("не вдалося взяти звук: {e:?}"))?
        .ok_or("у файлі немає звуку")?;
    let (engine, tk) = speech_onnx::OnnxSpeech::load(data)?;
    let mut opt = dictation::Options::default();
    opt.decode.language = args.opt("--language").map(str::to_string);
    let (tx, rx, handle) = dictation::spawn(Dictation::new(Box::new(engine), None, tk, opt));
    let started = Instant::now();
    let feeder = std::thread::spawn(move || {
        for chunk in sound.chunks(skrynia_media::audio::RATE / 4) {
            if real {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if tx.send(Msg::Sound(chunk.to_vec())).is_err() {
                return;
            }
        }
        let _ = tx.send(Msg::Finish);
    });
    let mut phrases = 0;
    for event in rx {
        match event {
            Event::Draft { text, .. } => {
                eprint!("\r\x1b[2K… {}", head(&text, 150));
                let _ = std::io::stderr().flush();
            }
            Event::Final(s) => {
                phrases += 1;
                let t = s.start as u64;
                eprint!("\r\x1b[2K");
                println!("[{}:{:02}] {}", t / 60, t % 60, s.text);
            }
            Event::Error(e) => println!("Помилка моделі: {e}"),
            Event::Finished => break,
        }
    }
    let _ = feeder.join();
    let _ = handle.join();
    println!(
        "Готово: фраз {phrases}, {:.1} с від початку",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn text_cmd(data: &Path, args: &Args) -> Res<()> {
    let (_w, con) = open(data)?;
    let part = args.plain().join(" ");
    if part.is_empty() {
        return Err("потрібна частина назви файла: text НАЗВА".into());
    }
    let mut st = con
        .prepare(
            "SELECT DISTINCT o.file_id, o.rel FROM origins o WHERE o.rel LIKE ? ORDER BY o.rel LIMIT 5",
        )
        .map_err(err)?;
    let found: Vec<(String, String)> = st
        .query_map([format!("%{part}%")], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .filter_map(Result::ok)
        .collect();
    if found.is_empty() {
        println!("Файлів з «{part}» у назві не знайдено.");
    }
    for (fid, rel) in found {
        println!("=== {rel}");
        let get = |step: &str| -> Option<serde_json::Value> {
            con.query_row(
                "SELECT data FROM results WHERE file_id=? AND step=? AND status='ok' ORDER BY rowid DESC LIMIT 1",
                [&fid, step],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
        };
        if let Some(t) = get("text") {
            let s = t["text"].as_str().unwrap_or_default();
            println!(
                "--- текст з файла ({} знаків)\n{}",
                s.chars().count(),
                head(s, 1500)
            );
        }
        match get("ocr") {
            Some(o) => {
                let s = o["text"].as_str().unwrap_or_default();
                println!(
                    "--- розпізнаний текст\n{}",
                    if s.is_empty() {
                        "(немає)"
                    } else {
                        head(s, 1500)
                    }
                );
                if let Some(pages) = o["pages"].as_array() {
                    println!("    сторінок з текстом на картинках: {}", pages.len());
                }
            }
            None => println!("--- розпізнаного тексту ще немає"),
        }
        if let Some(sp) = get("speech") {
            if sp["sound"] == false {
                println!("--- звуку немає");
            } else if sp["segments"].as_array().is_some_and(Vec::is_empty) {
                println!("--- мовлення не почуто");
            } else {
                let t = speech::timed_text(&sp);
                let voices = sp["speakers"].as_array().map_or(0, Vec::len);
                println!(
                    "--- почутий текст (мова: {}{})\n{}",
                    sp["language"].as_str().unwrap_or("?"),
                    if voices > 0 {
                        format!(", голосів: {voices}")
                    } else {
                        String::new()
                    },
                    head(&t, 3000)
                );
                if let Some(e) = sp["voices_error"].as_str() {
                    println!("    мовців не розрізнено: {e}");
                }
            }
        }
    }
    Ok(())
}

fn head(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

fn search_cmd(data: &Path, args: &Args) -> Res<()> {
    let (_w, con) = open(data)?;
    let words = args.plain().join(" ");
    let query = words
        .split_whitespace()
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ");
    let mut st = con
        .prepare("SELECT (SELECT rel FROM origins o WHERE o.file_id=search.file_id LIMIT 1) FROM search \
             WHERE search MATCH ? ORDER BY rank LIMIT 30")
        .map_err(err)?;
    let hits: Vec<String> = st
        .query_map([query], |r| r.get::<_, Option<String>>(0))
        .map_err(err)?
        .filter_map(Result::ok)
        .flatten()
        .collect();
    println!("Знайдено: {}", hits.len());
    for h in hits {
        println!("  {h}");
    }
    Ok(())
}

fn faces_cmd(data: &Path, args: &Args) -> Res<()> {
    let (writer, reader) = open(data)?;
    let mut engine = face_onnx::OnnxFaces::load(data)?;
    let queued = faces::queue_all(&writer).map_err(err)?;
    println!("Фото й відео в черзі на обличчя: {queued}");
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    let c = faces::run_queue_with(
        &writer,
        &reader,
        &mut engine,
        &faces::Config::default(),
        &videos(data),
        args.limit()?,
        &stop,
        |n, _| {
            if n % 20 == 0 {
                eprintln!("  переглянуто {n}…");
            }
        },
    )
    .map_err(err)?;
    println!(
        "З обличчями: {}, без облич: {}, облич знайдено: {} (людина в одному відео рахується раз), не відкрилися: {} ({:.1} с)",
        c.with_faces,
        c.without,
        c.faces,
        c.failed,
        started.elapsed().as_secs_f64()
    );
    waiting_line(c.waiting);
    if let Some(e) = c.engine_error {
        println!("Модель не спрацювала: {e}. Фото лишилися в черзі.");
    }
    use skrynia_faces::engine::FaceEngine;
    let s = people::refresh(&writer, &reader, engine.levels()).map_err(err)?;
    println!(
        "Облич в архіві: {}, груп «можливо одна людина»: {} (з іменем: {}), пропозицій: {}",
        s.faces, s.groups, s.named_groups, s.proposals
    );
    println!("Подивитися: skrynia-rs --data … people");
    Ok(())
}

fn origin(con: &Connection, file: &str) -> String {
    con.query_row(
        "SELECT rel FROM origins WHERE file_id=? LIMIT 1",
        [file],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_else(|_| file.chars().take(12).collect())
}

fn label_name(con: &Connection, id: &str) -> String {
    con.query_row("SELECT name FROM label_details WHERE id=?", [id], |r| {
        r.get::<_, String>(0)
    })
    .unwrap_or_else(|_| "?".into())
}

fn people_cmd(data: &Path, args: &Args) -> Res<()> {
    let (_w, con) = open(data)?;
    let g = people::groups(&con).map_err(err)?;
    let groups = g["groups"].as_array().cloned().unwrap_or_default();
    if groups.is_empty() {
        println!("Груп облич ще немає (спершу: faces).");
        return Ok(());
    }
    println!(
        "Облич: {}, замалих, щоб розрізнити: {}, груп: {}. Це лише пропозиції: нічого не назване без тебе.",
        g["faces"], g["small"], groups.len()
    );
    let shown = args.limit()?.unwrap_or(30);
    for (n, grp) in groups.iter().take(shown).enumerate() {
        let faces = grp["faces"].as_array().map_or(0, Vec::len);
        let who = grp["person"]
            .as_str()
            .map_or("без імені".to_string(), |p| label_name(&con, p));
        let proposals = grp["proposals"].as_array().map_or(0, Vec::len);
        let mut line = format!("{}. {who}: облич {faces}", n + 1);
        if proposals > 0 {
            line += &format!(", нових пропозицій {proposals}");
        }
        for h in grp["hints"].as_array().into_iter().flatten() {
            line += &format!(
                "; можливо, {} ({})",
                label_name(&con, h["label"].as_str().unwrap_or("")),
                h["similarity"]
            );
        }
        println!("{line}");
        for f in grp["faces"].as_array().into_iter().flatten().take(4) {
            let file = f["file"].as_str().unwrap_or("");
            println!(
                "     {}{}",
                origin(&con, file),
                if f["named"].as_bool() == Some(true) {
                    "  ✓"
                } else {
                    ""
                }
            );
        }
    }
    if groups.len() > shown {
        println!("… ще {} груп (--limit N)", groups.len() - shown);
    }
    Ok(())
}

fn name_cmd(data: &Path, args: &Args) -> Res<()> {
    let words = args.plain();
    let (Some(number), name) = (words.first(), words[1.min(words.len())..].join(" ")) else {
        return Err("потрібно: name НОМЕР ІМ'Я".into());
    };
    if name.trim().is_empty() {
        return Err("потрібно: name НОМЕР ІМ'Я".into());
    }
    let n: usize = number
        .parse()
        .map_err(|_| format!("номер групи — число з people: {number}"))?;
    let (writer, reader) = open(data)?;
    let g = people::groups(&reader).map_err(err)?;
    let group = g["groups"]
        .as_array()
        .and_then(|a| a.get(n.wrapping_sub(1)))
        .ok_or_else(|| format!("немає групи {n} (див. people)"))?;
    let refs: Vec<people::FaceRef> = group["faces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(people::FaceRef::from_json)
        .collect();
    let files: std::collections::BTreeSet<&str> = refs.iter().map(|r| r.file.as_str()).collect();
    let count = (refs.len(), files.len());
    let label_owned = name.trim().to_string();
    writer
        .submit(Priority::User, move |con| {
            people::name_faces(con, &refs, &label_owned)
        })
        .wait()
        .map_err(err)?;
    println!(
        "Назвав «{}»: облич {}, файлів {}.",
        name.trim(),
        count.0,
        count.1
    );
    let models = face_onnx::Models::locate(data)
        .map(|m| m.levels)
        .unwrap_or_default();
    let s = people::refresh(&writer, &reader, models).map_err(err)?;
    println!(
        "Груп: {} (з іменем: {}), пропозицій: {}",
        s.groups, s.named_groups, s.proposals
    );
    Ok(())
}

fn show_device(data: &Path) {
    let now = Probe::detect(data);
    let st = DeviceStatus::of(data, now.clone());
    let s = &st.state;
    println!("Пристрій «{}»:", s.machine);
    for l in now.lines_uk() {
        println!("  {l}");
    }
    if st.hardware_changed {
        println!("\nЗалізо змінилось від останньої перевірки (тоді було):");
        for l in s.probe.lines_uk() {
            println!("  {l}");
        }
    }
    match (&s.tested_at, &s.bench) {
        (Some(at), Some(b)) => {
            println!("\nПеревірка швидкості {at}:");
            for l in b.lines_uk() {
                println!("  {l}");
            }
        }
        _ => println!("\nШвидкість ще не перевірялась: skrynia-rs --data … device test"),
    }
    println!("\nПропозиція:");
    for p in &s.suggested.picks {
        let mark = match s.confirmed.get(p.job) {
            Some(c) if c.same(p) => "✓",
            Some(_) => "≠",
            None => "·",
        };
        println!("  {mark} {} ({})", p.line_uk(), p.why);
    }
    for n in &s.suggested.notes {
        println!("  {n}");
    }
    if s.confirmed.picks.is_empty() {
        println!("\nНічого ще не підтверджено: моделі працюють як раніше (відеокарта, де можна).");
        println!("Прийняти: skrynia-rs --data … device accept");
    } else {
        println!("\nПідтверджено{}:", s.confirmed_at.as_ref().map_or(String::new(), |a| format!(" {a}")));
        for p in &s.confirmed.picks {
            println!("  {}{}", p.line_uk(), if p.by_user { " (твій вибір)" } else { "" });
        }
    }
}

fn device_cmd(data: &Path, args: &Args) -> Res<()> {
    let plain = args.plain();
    let job = |k: Option<&&str>| -> Res<Job> {
        let k = k.ok_or("вкажи роботу: speech, dictation, ocr, faces, voices, frames")?;
        Job::from_key(k).ok_or_else(|| format!("невідома робота «{k}»"))
    };
    let load = || {
        DeviceState::load(data, &machine_name()).unwrap_or_else(|| DeviceState::new(Probe::detect(data)))
    };
    match plain.first().copied() {
        None | Some("show") => {}
        Some("test") => {
            let probe = Probe::detect(data);
            let mut s = load();
            let stop = AtomicBool::new(false);
            let b = skrynia_device::bench::run(
                data,
                &skrynia_device::state::device_dir(data),
                &stop,
                |step| println!("перевіряю: {step}…"),
            );
            s.tested(probe, b);
            s.save(data)?;
            println!();
        }
        Some("accept") => {
            let jobs = plain[1..].iter().map(|k| job(Some(k))).collect::<Res<Vec<_>>>()?;
            let mut s = load();
            s.accept(&jobs);
            s.save(data)?;
            println!("Прийнято.\n");
        }
        Some("options") => {
            let j = job(plain.get(1))?;
            let s = load();
            for (i, o) in device_options(j, &s.probe).iter().enumerate() {
                println!("{:>3}. {}", i + 1, o.what_uk());
            }
            return Ok(());
        }
        Some("choose") => {
            let j = job(plain.get(1))?;
            let n: usize = plain
                .get(2)
                .and_then(|n| n.parse().ok())
                .ok_or("вкажи номер варіанта (device options РОБОТА)")?;
            let mut s = load();
            let id = device_options(j, &s.probe)
                .get(n.wrapping_sub(1))
                .map(|o| o.id())
                .ok_or("немає варіанта з таким номером")?;
            s.choose(j, &id)?;
            s.save(data)?;
            println!("Обрано.\n");
        }
        Some(other) => return Err(format!("device: невідома дія «{other}»")),
    }
    show_device(data);
    Ok(())
}

fn main() -> ExitCode {
    let args = match Args::parse() {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{e}\n");
            }
            eprintln!("{HELP}");
            return ExitCode::from(2);
        }
    };
    let data = args.data.clone();
    // the models run where the user confirmed after the device check (as before it when nothing is)
    if let Some(s) = DeviceState::load(&data, &machine_name()) {
        s.apply();
    }
    let out = match args.command.as_str() {
        "status" => status(&data),
        "upgrade" => upgrade_cmd(&data),
        "import" => import_cmd(&data, &args),
        "parse" => {
            open(&data).and_then(|(w, r)| run_parse(&w, &r, &data, args.limit().ok().flatten()))
        }
        "reparse" => reparse(&data),
        "duplicates" => duplicates(&data),
        "suggest" => suggest(&data),
        "setup" => setup(&data, &args),
        "playback" => playback_cmd(&data, &args),
        "ocr" => ocr_cmd(&data, &args),
        "speech" => speech_cmd(&data, &args),
        "text" => text_cmd(&data, &args),
        "dictate" => dictate_cmd(&data, &args),
        "search" => search_cmd(&data, &args),
        "faces" => faces_cmd(&data, &args),
        "people" => people_cmd(&data, &args),
        "name" => name_cmd(&data, &args),
        "device" => device_cmd(&data, &args),
        other => Err(format!("невідома команда: {other}\n\n{HELP}")),
    };
    match out {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Помилка: {e}");
            ExitCode::FAILURE
        }
    }
}
