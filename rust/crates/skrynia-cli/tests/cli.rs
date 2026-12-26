//! The command line on a new archive, and its refusal to import into a copy of the real one.

use std::path::Path;
use std::process::Command;

fn run(data: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_skrynia-rs"))
        .arg("--data")
        .arg(data)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            if e.path().is_dir() {
                files(&e.path())
            } else {
                1
            }
        })
        .sum()
}

#[test]
fn import_status_search_and_text() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("нотатка.txt"),
        "Поїздка до Львова, вокзал о 7:15.\n",
    )
    .unwrap();
    let data = dir.path().join("дані");

    let (ok, out) = run(&data, &["import", src.to_str().unwrap()]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Створено новий архів") && out.contains("нових 1"),
        "{out}"
    );

    let (ok, out) = run(&data, &["status"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Файлів: 1") && out.contains("parse / done: 1"),
        "{out}"
    );

    let (ok, out) = run(&data, &["search", "Львова"]);
    assert!(
        ok && out.contains("Знайдено: 1") && out.contains("нотатка.txt"),
        "{out}"
    );

    let (ok, out) = run(&data, &["text", "нотатка"]);
    assert!(ok && out.contains("вокзал о 7:15"), "{out}");

    // text recognition needs the models: a clear message, nothing changed
    let (ok, out) = run(&data, &["ocr"]);
    assert!(!ok && out.contains("det.onnx"), "{out}");

    // faces: the same, and nothing is named without groups to name
    let (ok, out) = run(&data, &["faces"]);
    assert!(
        !ok && out.contains("faces") && out.contains("det.onnx"),
        "{out}"
    );
    let (ok, out) = run(&data, &["setup", "--face-det", "немає.onnx"]);
    assert!(!ok && out.contains("--face-rec"), "{out}");
    let (ok, out) = run(&data, &["status"]);
    assert!(ok && out.contains("Моделі облич: не встановлено"), "{out}");
    let (ok, out) = run(&data, &["people"]);
    assert!(ok && out.contains("Груп облич ще немає"), "{out}");
    let (ok, out) = run(&data, &["name", "1", "Мама"]);
    assert!(!ok && out.contains("немає групи 1"), "{out}");
    let (ok, out) = run(&data, &["name", "1"]);
    assert!(!ok && out.contains("НОМЕР ІМ'Я"), "{out}");

    // speech: ffmpeg first, then the model; setup copies a downloaded model folder
    let (ok, out) = run(&data, &["speech"]);
    assert!(!ok && out.contains("setup --ffmpeg"), "{out}");
    let (ok, out) = run(&data, &["status"]);
    assert!(
        ok && out.contains("Модель мовлення: не встановлено"),
        "{out}"
    );
    let model = dir.path().join("whisper-large-v3-turbo");
    std::fs::create_dir_all(model.join("onnx")).unwrap();
    std::fs::write(model.join("tokenizer.json"), "{}").unwrap();
    let (ok, out) = run(&data, &["setup", "--speech", model.to_str().unwrap()]);
    assert!(!ok && out.contains("немає encoder_model.onnx"), "{out}");
    for f in [
        "encoder_model_quantized.onnx",
        "decoder_model_quantized.onnx",
        "decoder_with_past_model_quantized.onnx",
        "encoder_model.onnx",
        "encoder_model.onnx_data",
        "decoder_model.onnx",
    ] {
        std::fs::write(model.join("onnx").join(f), f).unwrap();
    }
    let (ok, out) = run(&data, &["setup", "--speech", model.to_str().unwrap()]);
    assert!(ok && out.contains("whisper-large-v3-turbo"), "{out}");
    let speech_dir = data.join("моделі").join("speech");
    assert!(speech_dir.join("encoder_model.onnx_data").is_file());
    assert!(!speech_dir.join("encoder_model_quantized.onnx").exists());
    let (ok, out) = run(
        &data,
        &[
            "setup",
            "--speech",
            model.to_str().unwrap(),
            "--speech-variant",
            "quantized",
        ],
    );
    assert!(
        ok && out.contains("whisper-large-v3-turbo_quantized"),
        "{out}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(speech_dir.join("model.json")).unwrap())
            .unwrap();
    assert_eq!(
        json["decoder_with_past"],
        "decoder_with_past_model_quantized.onnx"
    );
    let (ok, out) = run(&data, &["status"]);
    assert!(
        ok && out.contains("Модель мовлення: whisper-large-v3-turbo_quantized"),
        "{out}"
    );

    // dictation from a file: needs a file and ffmpeg first
    let (ok, out) = run(&data, &["dictate"]);
    assert!(!ok && out.contains("dictate ФАЙЛ"), "{out}");
    let (ok, out) = run(&data, &["dictate", "запис.ogg"]);
    assert!(!ok && out.contains("setup --ffmpeg"), "{out}");

    // the speaker model: one file, its name and how alike voices must be
    let (ok, out) = run(&data, &["status"]);
    assert!(
        ok && out.contains("Модель голосів: не встановлено"),
        "{out}"
    );
    let voice = dir.path().join("wespeaker_en_voxceleb_resnet34.onnx");
    std::fs::write(&voice, b"onnx").unwrap();
    let v = voice.to_str().unwrap();
    let (ok, out) = run(&data, &["setup", "--voice", v, "--voice-same", "2"]);
    assert!(!ok && out.contains("--voice-same"), "{out}");
    let (ok, out) = run(&data, &["setup", "--voice", v, "--voice-same", "0,6"]);
    assert!(
        ok && out.contains("wespeaker_en_voxceleb_resnet34"),
        "{out}"
    );
    let voices_dir = data.join("моделі").join("voices");
    assert!(voices_dir.join("voice.onnx").is_file());
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(voices_dir.join("model.json")).unwrap())
            .unwrap();
    assert_eq!(json["same"], 0.6);
    let (ok, out) = run(&data, &["status"]);
    assert!(
        ok && out.contains("Модель голосів: wespeaker_en_voxceleb_resnet34"),
        "{out}"
    );
}

#[test]
fn a_copy_of_an_archive_is_never_imported_into() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("файли");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("a.txt"), "перший").unwrap();
    let real = dir.path().join("справжній");
    assert!(run(&real, &["import", src.to_str().unwrap()]).0);

    // a copy of the archive file alone: its originals are still the real ones
    let copy = dir.path().join("копія");
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::copy(real.join("skrynia.sqlite"), copy.join("skrynia.sqlite")).unwrap();
    std::fs::write(src.join("b.txt"), "другий").unwrap();
    let (ok, out) = run(&copy, &["import", src.to_str().unwrap()]);
    assert!(!ok && out.contains("заборонений"), "{out}");
    let in_real = files(&real.join("Оригінали"));
    assert_eq!(in_real, 1, "nothing new in the real originals");

    // reading the copy is fine
    let (ok, out) = run(&copy, &["reparse"]);
    assert!(ok && out.contains("У черзі на розбір: 1"), "{out}");
}

#[test]
fn an_unknown_command_shows_the_help() {
    let dir = tempfile::tempdir().unwrap();
    let (ok, out) = run(dir.path(), &["щось"]);
    assert!(
        !ok && out.contains("skrynia-rs --data ПАПКА status"),
        "{out}"
    );
}
