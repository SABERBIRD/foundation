# Скриня: Rust core

The Rust core of Скриня, growing beside the Python code until Python is no longer needed. The plan, the
module boundaries and how both share one archive are in [docs/rust-core.md](../docs/rust-core.md).

| Crate | What it does now |
|---|---|
| `crates/skrynia-labels` | Label rules with no database: name folding for search, membership sources, starting slices. |
| `crates/skrynia-store` | The SQLite archive: open and create, labels and memberships, personal names, search, journal, task queue, results, and the single writer thread that puts the user's writes first. |
| `crates/skrynia-import` | Import of a folder into the archive (hashing while copying, originals by date, origins, real file type, project folders, the archive check), duplicate groups for review, and the video codec probe. |
| `crates/skrynia-graphs` | Graphs between files and their fusion: events and outings, the same-thing question, series of visits, and label suggestions spread through the graphs, each with its reasons. |
| `crates/skrynia-parse` | Reading what is inside files: EXIF date, place and camera, colours and quality, the text of documents and e-mails, identifiers and secrets in text, video length; and the parse queue that turns it into signal labels. |
| `crates/skrynia-media` | Videos that open: which play as they are, and H.264 playback copies made by ffmpeg in a background job; still frames spread over a video for text and faces. |
| `crates/skrynia-cli` | `skrynia-rs`, a command line for trying the core on a test archive before the Tauri shell: import, reading, duplicates, label suggestions, setup from files downloaded by hand, playback copies, text recognition (photos, documents, video frames), faces and their groups (photos and videos), naming a group, speech to text, dictation from a file, search. |
| `crates/skrynia-ocr` | Text on photos, scanned PDF pages and pictures inside documents, with the box of every line and word: the detector and recogniser pipeline, the ONNX engine (feature `onnx`), and the background job that adds the text to search and the secrets check. |
| `crates/skrynia-speech` | Speech to text from voice messages, audio and the sound of videos: Whisper's spectrogram and reading rules, the ONNX engine for Whisper-type models (feature `onnx`), speakers told apart by voice prints (Kaldi filter bank, WeSpeaker/3D-Speaker ONNX models, average-linkage grouping), the dictation core (quick drafts while speaking, the accurate text after a pause, on its own thread), and the background job that keeps phrases with times, speakers and paragraphs and adds the text to search. |
| `crates/skrynia-app-core` | What the window asks of the core, tested without a window: the archive at a glance, search, one file with all that is known of it, the face groups and naming, the old app's pages (`pages`: menu pages, one file, setup, statistics, graph votes, the map of links), the background work on its own thread with pause and progress, import, and the dictation session (microphone resampled to 16 kHz, saved as WAV and text), the voice story of an import batch with its cards, the power check (heavy work only on mains unless allowed; voice notes always), and several spaces in one window (`many`: «Усі сховища» puts the answers of every space together, ids tagged with their space, the space's emoji). |
| `crates/skrynia-home` | Where a space's database, previews, models and tools are on this device: finding them for a folder that was moved, renamed or copied, moving them out of an older archive safely, and the copy of what the user entered that stays in the space's folder. |
| `crates/skrynia-changes` | The journal of every change in a space (docs/journal.md): writing down what changed in the files and in what the user entered, merging the journals of several devices, making a database again from them, and noticing what was changed in the folder by hand. |
| `crates/skrynia-story` | The voice story of an import batch, with no database: the tidy pass (punctuation and readability only, no word changed or moved), dates and other cues heard in the story, the proposal cards, and the story note with its linked recording. |
| `crates/skrynia-app` | `skrynia`, the window: Tauri 2 with a plain HTML interface (`ui/`) in Ukrainian, a thin layer of commands and events over `skrynia-app-core`. |
| `crates/skrynia-device` | The device check: what the device has (processor, memory, graphics card, disk, battery), a speed test of a few seconds on tiny bundled inputs, and the proposal of a model, precision and place for each job, which changes nothing until the user accepts it; kept per device, in the app's local data folder. |
| `crates/skrynia-faces` | Faces on photos: the detector and embedding engine (YuNet and SFace through ONNX, feature `onnx`), the background job, groups of faces that may be one person, and the user's naming, "not this person" and "two different people". Nothing is named or joined without the user. |
| `crates/skrynia-review` | What the user decides about labels and files and what the archive shows him to decide: findings, the label tree, unsure and unread files, the journal with undo, folders, the trash, merges and deletes as proposals, and the events the archive proposes. Nothing about labels changes on its own. |
| `crates/skrynia-setup` | The setup step: which tools and models are installed, and installing each from files the user downloaded (used by the window's «Налаштування» and by `skrynia-rs setup`). Nothing is downloaded. |

## Running the tests

```
cd rust
cargo test
```

SQLite and the image and document readers are built in, so nothing else has to be installed (Rust 1.89 or newer). The interop tests run the Python code
(`tools/interop_python.py`) on the same archives when Python 3.10+ is found (the import test also needs
Pillow, as the Python app does; the graphs comparison, `tools/graphs_reference.py`, needs numpy; the parse comparison,
`tools/parse_reference.py`, needs Pillow); set `SKRYNIA_REQUIRE_PYTHON=1`
to make a missing Python an error, or `SKRYNIA_PYTHON` to pick the interpreter.

The playback-copy tests make their test videos with the `ffmpeg` found on PATH and are skipped without it
(`SKRYNIA_REQUIRE_FFMPEG=1` makes that an error). Скриня itself never looks on PATH: it uses only the
ffmpeg the setup step puts in `інструменти` of the app's local data folder (or of the archive, for one that only the command line uses). `cargo test --all-features` also builds the ONNX engine;
it needs no ONNX Runtime at build time (the library is loaded at run time from the same folder).

At every push GitHub builds everything and runs these tests and the window scenarios (`ui-tests/run.sh`) on Windows,
Mac and Linux, and keeps statistics of each test: [docs/checks.md](../docs/checks.md).

## Trying it on a test archive

```
cargo build --release
target/release/skrynia-rs --help
```

`skrynia-rs --data FOLDER …` works like the Python app's `--data`. It imports only into an archive whose
originals folder is inside that data folder, so a copy of the real archive file (its originals stay where
they are) can be read and recognised but is never imported into. `setup` copies ffmpeg, ONNX Runtime and
the text models from files downloaded by hand; nothing is downloaded by the program.

The Rust core works on schema 11. `skrynia-rs --data FOLDER upgrade` brings an archive of schema 8, 9 or 10 to it; it
first copies the database next to it (`skrynia-before-schema-11-….sqlite`) and says where the copy is. The
window offers the same as an «Оновити архів» button. Nothing is upgraded on open.

## When the Python schema changes

```
python rust/tools/python_reference.py          # rewrite rust/schema/ and rust/fixtures/
python rust/tools/python_reference.py --check  # only check
```

Then run `cargo test`: it shows what the Rust core has to follow.

## Tables generated from Python

`crates/skrynia-parse/src/tables.rs` (code pages, encoding aliases, HTML entities) is written by
`python rust/tools/gen_parse_tables.py` and `cargo fmt` from the Python standard library; run both again if Python changes them.

## Запуск на Windows без термінала

Двічі клацни `Запустити Скриню.cmd` у корені репозиторію: він підтягне нове з GitHub (`git pull --ff-only`), збере вікно (`cargo build --release -p skrynia-app` у `rust`) і запустить `rust\target\release\skrynia.exe`. Перша збірка довга, далі швидко. Ярлик на робочий стіл: права кнопка на файлі → «Надіслати» → «Робочий стіл (створити ярлик)».

## Як перевірити розповідь про подію на Windows

1. Онови гілку: `git checkout docs/initial-design`, `git pull`, далі в папці `rust`: `cargo test` і `cargo build --release`.
2. Запусти `rust\target\release\skrynia.exe`, відкрий **тестову** папку даних і імпортуй папку з кількома фото одного дня.
3. Після імпорту натисни «🎙 Розкажи, що це за подія» (або вкладка «Розповіді»). Натисни велику кнопку мікрофона, скажи кілька речень (наприклад, «У суботу ходили на Говерлу з Олею»), натисни ще раз, щоб зупинити. Без моделі мовлення запис збережеться, а текст з'явиться, коли модель буде встановлено; можна й просто вписати текст у поле.
4. Подивись нотатку: плеєр і підчищений текст, «Редагувати» показує файл як він є (`![[….wav]]` і текст). Файли лежать у `<папка даних>\Розповіді`.
5. Картки нижче: «ці фото схожі на одну подію» або «пасують до події …». Зніми галочку з фото, яке не пасує, і натисни «Так» або «Ні». Без «Так» в архіві нічого не змінюється.
6. На вкладці «Налаштування» є «працювати й від батареї». Без галочки на ноутбуці від батареї важка фонова робота чекає на мережу, а голосові нотатки й розповіді розбираються завжди.

## Як перевірити вкладку «Пристрій» на Windows

1. Онови гілку й збери: `cargo test` і `cargo build --release` у папці `rust` (або `Запустити Скриню.cmd`).
2. Відкрий **тестову** папку даних, де фонову роботу вже дозволено. На новому пристрої перевірка швидкості почнеться сама (кілька секунд, від мережі, не від батареї); інакше вкладка «Пристрій» → «Перевірити».
3. Подивись, що Скриня знайшла (процесор, пам'ять, GTX 1070 і її 8 ГБ, вільне місце) і що заміряла: пробна модель на процесорі, CUDA і DirectML. Якщо ONNX Runtime ще не встановлено, буде сказано, що модель не заміряна.
4. Нижче для кожної роботи пропозиція з причиною. Поки не натиснеш «Прийняти» або не обереш інший варіант у списку, моделі працюють як раніше.
5. Те саме в терміналі: `skrynia-rs --data <папка> device`, `device test`, `device accept`, `device options speech`, `device choose speech 3`.
