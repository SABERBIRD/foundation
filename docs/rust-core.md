# Rust core: plan and first milestone

Status: milestones 1 and 2 built, 2026-12-12 (46 Rust tests, including interop tests with the Python code).
Branch `claude/rust-core`, directory `rust/`; how to run the tests: [rust/README.md](../rust/README.md).

## Why and what was agreed

From the voice call of 2026-12-11 and the user's go-ahead on 2026-12-12 ("Тоді пиши ядро"):

- The core of Скриня moves to Rust. The interface stays HTML, shown by Tauri for now (GPUI maybe much later),
  so the core must not know anything about any interface.
- AI models will run through ONNX (`ort` crate), so Python is not needed for them in the end. The small
  on-device learning from the user's corrections (scikit-learn today) is rewritten in Rust later.
- Tests are ported first, because the tests are what catch logic mistakes.
- Python and Rust meet only at the database and the archive files. Neither calls the other's functions
  (no PyO3 bridge). The Rust core takes over one part after another until Python is not needed.
- The user's rule of 2026-12-12 holds in the core as well: nothing about labels happens automatically. Adding,
  merging or deleting a label made by the archive is only a proposal that the user confirms. A colour variant
  ("Shrike red") and a model ("Shrike") are different classifications and are never merge candidates.

## Layout

`rust/` is a Cargo workspace of small crates. Each crate has one job; the interface talks only to the top one.

| Crate | Job | When |
|---|---|---|
| `skrynia-labels` | Pure label rules with no database: name folding for search (`name_key`), membership source of a statement, the starting slice (branch) of a label. | Milestone 1 |
| `skrynia-store` | The SQLite archive database: open, check the schema, label records, memberships, personal names, search, journal, task queue, processing results. Registers the SQL functions the schema's triggers call. | Milestone 1 |
| `skrynia-import` | Import (hashing while copying, originals by date, origins, real file type, project folders), the duplicate groups for review, and the codec probe that decides how a video is played. | Milestone 2 |
| `skrynia-graphs` | The graphs and their fusion, events and outings, the same-thing question, series, label suggestions with their reasons. | Milestone 3 |
| `skrynia-parse` | Reading what is inside files (EXIF date, place and camera, colours and quality, document text and metadata, e-mail and attachments, video length), identifiers and secrets in text, and the parse queue that turns it all into signal labels. | Milestone 4 |
| `skrynia-media` | Videos that open: which play as they are, and playback copies made by ffmpeg in a background job; still frames for the jobs that look at pictures. | Milestone 5 |
| `skrynia-ocr` | Text on photos, scanned PDF pages and pictures in documents, with the box of every line and word, so it can be selected and copied; searched and checked for secrets (see below). | Milestone 5 |
| `skrynia-faces` | Faces on photos (YuNet and SFace through ONNX), groups of faces that may be one person, and the user's naming, "not this person" and "two different people". | Milestone 6 |
| `skrynia-speech` | Speech to text from voice messages, audio and the sound of videos (Whisper-type models through ONNX): phrases with times, punctuation, paragraphs, the language; searched and checked for secrets. | Milestone 7 |
| `skrynia-learn` | Learning from the user's statements (today scikit-learn). | Later |
| `skrynia-models` | Models through ONNX (`ort`): CLIP and others. | Later |
| `skrynia-slices` | The label filter («і / або / без», kind, date, people, place), label notes with aliases, and saved filters (slices) as small files in the space's service folder. | Label filter |
| `skrynia-home` | Where a space's database, previews, models and tools are on this device; moving them out of the space's folder; the copy of what the user entered that stays in the folder. | 2026-12-24 |
| `skrynia-changes` | The journal of every change in a space ([journal.md](journal.md)): what a transaction changed, written with its author; merging the journals of several devices; the database made again from them; noticing changes made in the folder by hand. | 2026-12-25 |
| `skrynia-app-core` | What the window asks of the core: browsing and search, one file with all that is known of it, the face groups and naming, the background work with pause and progress, the dictation session with the microphone. Tested without a window. | Milestone 7 |
| `skrynia-app` | The Tauri shell and its HTML interface. Talks only to `skrynia-app-core`. | Milestone 7 |

The order of the later crates is not decided; it follows what the Python side changes least at that moment.

## The interface never waits on the core

The user's requirement of 2026-12-12: in the Python app the page times out as unavailable while background
work runs (after giving it files), and deleting, renaming or moving many labels or deleting files freezes
the interface. "The change must pass visually and the user must move on; what happens behind it is another
question." The core is built for this from the start:

- **A user action is shown at once.** The interface applies the change to what it shows immediately and
  hands it to the core; it does not wait for the database. If the change later fails, the interface puts the
  old state back and says so.
- **One writer, many readers.** SQLite runs in WAL mode, so reading never waits for writing. All writes go
  through one writer thread that owns the only writing connection and takes jobs from a queue. Each job is one
  transaction. Reads use their own connections and never queue behind writes.
- **The user goes first.** The write queue has priorities: the user's own actions always run before
  background work. Long background work (recognition, regrouping, relearning) runs on separate worker threads
  and writes in short transactions, so a user action waits at most for one short background transaction,
  never for a whole batch.
- **Bulk actions are one job.** Deleting or renaming many labels, or deleting many files, is one queued job
  with one transaction, not one round trip per item.
- **The API to the interface is non-blocking.** Calls return at once with a handle; results and progress
  arrive as events. The interface never holds a lock or waits on a long call.
- **Nothing is downloaded during normal work.** Models and libraries are fetched only by an explicit setup
  step that the user starts (and that shows what it downloads and how large it is). Normal work never goes to
  the network for them, so it cannot hit download limits or stall on a slow connection.

Milestone 1 already has the writer thread with two priorities ([`skrynia-store`](../rust/crates/skrynia-store)).

## How Python and Rust share one database

- **The schema is 11, and an upgrade is always asked for.** The Rust core opens only a database at schema 11 and
  refuses any other version, so it never upgrades or downgrades an archive behind the user's back. An archive at
  schema 8, 9 or 10 is upgraded only when the user asks: `skrynia-rs --data FOLDER upgrade`, or the «Оновити архів»
  button that the window shows when it refuses such an archive. The upgrade first copies the database next to it
  (`skrynia-before-schema-11-YYYYMMDD-HHMMSS.sqlite`, made with SQLite's `VACUUM INTO`), then, in one transaction,
  does the same steps as Codex's Python migration to 9 when needed, adds the user's own store of schema 10 and moves the rest of his words apart in schema 11
  (`skrynia-store/src/upgrade.rs`). Older archives still need the Python `migrate-labels` first.
- **The schema snapshot.** `rust/schema/v9.sql` is the exact schema that the Python code creates for a new
  archive, dumped by `rust/tools/dump_schema.py`. The Rust core uses it to create a new, empty archive (tests
  do this), and a test checks the snapshot against the current Python code when Python is available. When the
  Python schema changes, the snapshot is regenerated and the Rust core is updated in the same change.
- **The SQL functions.** The schema's views and triggers call three functions that the Python code registers
  on each connection: `label_name_key`, `membership_source` and `legacy_slice` (plus `label_uuid`). The Rust
  core registers the same functions with the same results. A golden table produced by the Python code
  (`rust/tests/fixtures/`) checks that both give identical answers.
- **Concurrent use.** Both sides use WAL mode, `foreign_keys=ON`, a 30-second busy timeout and
  `BEGIN IMMEDIATE` for every write, as the Python code does today. Both can run at once on one archive.
- **The task queue is the hand-over point.** When the Rust core takes over a kind of work, it starts claiming
  that kind of task from `tasks`, and the Python worker stops claiming it. Nothing else changes for the archive.
- **Records are written in the same form.** Times use the same ISO format with the local offset, JSON is
  compact with non-ASCII kept as is, label ids are UUID strings, and the vote stored in a membership has the
  same bounds. A record written by one side cannot be told from one written by the other.

## Milestone 1 (this branch)

1. Cargo workspace in `rust/`, crates `skrynia-labels` and `skrynia-store`; SQLite bundled (with FTS5), so
   nothing has to be installed on the user's computer.
2. `skrynia-labels`: `name_key`, `membership_source`, `slice_name` with the branch tables from `tree.py`.
3. `skrynia-store`: open an archive and check its version; create a new one from the snapshot; register the
   SQL functions; the label record (`label_id`, `facet`, `personal_space`), memberships (`assign`, `unassign`,
   `mark_uncertain`, `clear_uncertain`), personal names and label search, journal (`log` with its label
   references), queue (`enqueue`), results (`save_result`, `get_result`).
4. Tests ported first: the label search and personal-name test from `tests/test_label_migration.py`
   (shared UUID with names per user, private labels per author), the rules of `assign` (a user's statement is
   never overwritten by the archive; confirmations count; the stored vote keeps its bounds), name folding
   against the Python golden table, and an interop test: Python creates an archive, Rust writes to it, Python
   reads what Rust wrote (skipped when Python is not available).
5. The writer thread with user and background priorities, with tests: the user's write runs before queued
   background work, a user write finishes quickly while 300 background writes are queued (the Python app
   failed here with "database is locked"), readers never wait for an open write, a failed or panicking job
   rolls back and the writer goes on.

Not in milestone 1: import, readers, graphs, learning, models, the interface. The Python code is not changed.

## Milestone 2 (this branch): import and duplicates

1. Crate `skrynia-import`, a port of `importer.py`, `sniff.py`, the date parts of `names.py`, `images.py`
   and `media.py`, and `dups.py`. It follows the Python code to the detail that shows in the archive: the order
   files are walked in, which folders are skipped, project folders, the storage date (EXIF, then a date in the
   name, then the video's creation time, then the file's own time, with Python's rounding and local time), the
   stored name, the read-only originals, origins, the journal, the parse task and the batch stats.
2. Import never holds up the user. Hashing and copying run outside the writer, into
   `<volume>/.incoming/<uuid>.part`; each file is recorded by one short background job (the check for a file
   already there, the rename into place, the rows). A file copied by an import that stopped before recording
   it is reused, not copied again.
3. Duplicates: the groups are found on a read-only connection and written in one background job, which reads
   again whether each file is in the trash. Nothing is merged or put in the trash: a group is a proposal the
   user looks at, and «Лишити всі» is remembered.
4. Tests: the import cases of `test_core.py` (copies, dates, projects, a second import, a stopped import,
   attachments from memory, the archive check), a user write that stays fast during a 400-file import,
   golden tables from the Python code for names, dates, types and duplicate groups (including a 219-file
   random crowd), and an interop test: Python and Rust import the same folder into two archives and leave the
   same rows; each then imports into the other's archive and finds nothing new; both find the same duplicate
   groups, including after «Лишити всі» and with files in the trash.

Known difference: none in the archive. The Rust import reads EXIF directly, so a JPEG that Pillow cannot open
but whose EXIF is intact gets its EXIF date in Rust and its file date in Python; the tests use real JPEGs.

## Milestone 3 (this branch): graphs, events, series and label suggestions

Crate `skrynia-graphs`, a port of `facts.py`, `graphs.py`, `fusion.py`, `series.py` and the suggestion part of
`checks.py`. The user's requirement of 2026-12-12: every label suggestion rests on the graphs (which neighbours,
which links), never on a lone heuristic, and carries its reasons so the interface can show why.

- **What is ported.** The facts of a file; the 13 graphs between files with their levels; candidate pairs per
  blocking rule; Fellegi–Sunter learning with co-training seeds, sessions per rule, the monotone order and the
  archive prior; groups without chains (union by the cutoff, then average linkage inside each component);
  the learned pause between outings and the outing question (outings over parts by the rhythm were removed
  on 2026-12-23: each part stands alone, decisions.md); the same-thing question with
  its own look levels and cutoff; series of visits; label suggestions spread through the same-thing graph.
- **Same results as Python.** `tests/python_reference.rs` has the Python code write a synthetic archive (24
  products shot on two dates, copies, places, the user's own marks and rejections) and run everything on it;
  Rust must find the same candidates and random pairs, learn the same weights (to 1e-6) and scores (to 1e-9),
  and form the same event parts, outings, same-thing groups, suggestions and series. The random generators are
  bit-exact ports of Python's `random` and numpy's `default_rng`; sums follow numpy's pairwise order.
- **Reasons for each suggestion.** `label_suggestions` keeps Python's columns (the interface reads `evidence` as
  before). Rust also keeps, in meta `label_suggestion_reasons`, every anchor (the file the user marked and his
  mark), its path of one or two links to the file, each link's weight, and what every graph said about each
  link (level and vote). The shared-labels graph is listed but marked as not counted: a label never proves
  itself. Suggestions stay proposals the user confirms (his rule of 2026-12-12); nothing is written as a label.
- **Writes.** Publishing suggestions and the series review goes through the single writer at background
  priority, and is refused if a decision or the outings changed meanwhile (as in Python).
- **Same-person.** Python has no same-person question yet (only the presence probe). It comes with the faces
  step below, as one more graph in the same fusion.

### Where Rust deliberately differs, and the review of 2026-12-11

- **Same-thing learned once per answer.** Python learned the same-thing question twice per answer (once for
  suggestions, once for the review). Rust keeps one learned question per archive revision (`SameThing`) and
  scores it with and without the shared-labels graph from the same levels.
- **The hard 70 % rule for «Це не подія»** is already gone in the current Python code (`dismissal_outweighs`
  replaced it); nothing to copy.
- **× is absolute (solid=1).** By the user's own rule the user is smarter than the algorithm, so his × stays
  final; files he marked are anchors and never get suggestions on that label. Kept, now stated on purpose.
- **Constants in `checks.py`** (two steps of spreading, the strongest path per anchor, score/(1+mass), the
  9-in-10 starting trust, the 1 % trust margin) are kept for identical results and listed as open: each
  should later be learned from his answers or justified, not changed silently.
- **Python's revisit of unchanged outings** (`revisit_outings`, fact hashes) is not ported: Rust recomputes
  outings in full, which gives the same result and is fast enough on his archive size; incremental reuse can
  come back with the job queue.
- **`explain`'s sampled pairs** are replaced by exact per-pair reasons.

### Not in this milestone

- Writing events and outings as labels (`events.regroup_fused`, matching old and new groups, names) and the
  derived labels along label links (`checks.derive`, needs `reindex_labels`) stay in Python for now.
- **scipy.** The Python reference tool runs without scipy, which could not be installed in the sandbox where
  this was written: it uses stand-ins for `linkage`/`fcluster` (the same nearest-neighbour chain as scipy) and
  `cKDTree.query_pairs` (brute force), which give the same partitions and pairs. With scipy installed the real
  functions are used. Rust itself needs neither.

## Milestone 4 (this branch): reading dates, places and text from files

Crate `skrynia-parse`, a port of `images.py`, `docs.py`, `entities.py`, `secrets.py`, `media.mp4_meta` and the
parse part of `process.py` (`parse_file`, `index_search`, the parse queue, `requeue_unparsed`).

- **Pictures.** JPEG (through libjpeg-turbo, the decoder Pillow uses, so the pixels are the same), PNG in all
  of Pillow's modes, GIF, BMP, TIFF and WebP. EXIF date, fractions of a second, camera, program, GPS and
  orientation; the pixel hash, the difference hash, the palette with named colours and accents, and the frame
  quality (sharpness, clipping, brightness, contrast), computed with Pillow's own resampling and integer
  rounding. Checked on more than 20 kinds of picture: every value equals Pillow's.
- **Documents.** Plain text in any of Python's single-byte code pages and UTF-16, HTML (a port of Python 3.13's
  `html.parser` and its entities), RTF with code pages and Unicode escapes, Word, Excel, PowerPoint,
  OpenDocument, PDF and e-mail with its attachments. Title, author, program, dates and page counts.
- **What text tells.** Phone numbers, e-mail addresses, IBANs, car plates, contract numbers, company codes
  (ЄДРПОУ), sums and dates; and keys, tokens and passwords, which make a file «Чутливе» (with a doubt when
  it is only a mention). The user's own date and his own «sensitive or not» stay above all of it.
- **Videos.** The creation time and length from the MP4/MOV atoms.
- **Signals.** Every label Python puts on a file from these (type, format, folders, name date and series,
  camera, place, colours, orientation, animation, author, language, sender, identifiers, date with its
  reliability, the doubt when the EXIF date and the date in the name disagree, «Скан без тексту», «Вміст не
  розібрано»), the stored results, the file's data, the preview and the search index.
- **The interface never waits.** The file is read and decoded on the calling thread with a read connection;
  only one short job goes to the writer, at background priority, with every change of that file in Python's
  order. If the user changed the file meanwhile (his own date, «not sensitive»), the work is done again, so
  his change is never overwritten.
- **Same results as Python.** `tests/python_reference.rs` has the Python code write a folder of 50 files of
  every kind above (with EXIF, GPS, a clashing date in the name, transparency, animation, a broken JPEG, code,
  secrets, e-mails with attachments, a project folder and a folder copied in one go), import it into two equal
  archives, and parse one; Rust parses the other. Files, their data, origins, labels, every membership with
  its confidence and value, results, the search index and the queue must be the same.

### Where Rust deliberately differs

- **PDF.** Python reads PDF with pypdf, Rust with `pdf-extract`. Titles, authors, dates, page counts and the
  «scan without text» check are the same; the line breaks inside the text can differ, so PDF is left out of
  the comparison. The reader is recorded as `pdf`, not `pypdf`.
- **Previews** are made the same way but are not byte-identical (another JPEG encoder; transparency is laid
  on grey before shrinking, not after).
- **CLIP.** Pictures are queued for CLIP only when the caller says the model is installed
  (`Options::enqueue_clip`); there is no CLIP in Rust yet.
- **Rare cases.** Text in East Asian multi-byte encodings is decoded with `encoding_rs`, which can differ from
  Python's codecs on broken bytes; ISO week dates in documents are not read; an MP4 date past the year 9999
  is skipped instead of failing; multi-page TIFF counts as one frame, MPO is not counted as an animation; the
  wording of a reader's error differs.

## Milestone 5 (this branch): videos that open, and text on photos

### Videos that open: MOV and others (`skrynia-media`)

The user's requirement of 2026-12-12: .mov files must open in Скриня. No own decoder is written; the web view
plays what it can and a playback copy covers the rest.

- **What a video needs** (`playback::decide`), from its tracks read from the container's atoms without
  decoding (`skrynia-import::media`):
  - H.264 video with AAC (or MP3) sound, in MP4, MOV or 3GP: plays as it is, served as `video/mp4` (most
    camera and older phone MOV files; today the Python app sends them as `video/quicktime`, which Chromium
    does not play). WebM plays as it is too.
  - H.264 video with other sound (PCM from cameras, AC-3 …): a *remux*, which copies the picture bit for bit
    and only turns the sound into AAC. Fast.
  - Anything else (HEVC from iPhones, ProRes, H.263 and AMR from old phones, MJPEG, AVI, MKV, a container the
    atoms reader cannot follow): a *transcode* to H.264, the longer side at most 1920 (never enlarged).
- **The job.** Queue kind `playback` (priority 60, behind reading and recognition). Reading a file queues
  each video when `parse::Options::enqueue_playback` is on (off for the Python comparison, on in the app);
  `playback::queue_all` queues an archive the Python app filled. One video at a time; the result goes
  through the single writer. A video the user opens moves to the front (`playback::hurry`, a user write).
- **The copy.** `<data>/кеш/відео/<2 letters>/<file id>.mp4`, written to a `.part` file and renamed when
  finished, so a half-made copy is never played. The original is never changed; the copy can be rebuilt
  and is not backed up (a cleared cache makes it again on demand).
- **Encoders.** The graphics card's own H.264 encoder first (NVENC on his GTX 1070, AMF, Quick Sync), then
  software (libx264, Media Foundation, OpenH264); one that fails is not tried again in that run. ffmpeg
  runs below normal priority with no window, on half the processor's cores, and stops at once when the
  user stops the background work (the task goes back to the queue).
- **Result** (step `playback`): `action`, the tracks, `mime`, and for a copy its path, encoder, size and
  time taken. A copy that fails (for example a file cut off before its picture data) is kept as a result
  with status `error` and the reason, so the interface says why instead of waiting for ever, and the task
  is not retried in a loop.
- **What the interface asks** (`playback::serve`): play this file with this type, wait (the copy is being
  made), or the reason it cannot play.
- **ffmpeg** is never downloaded by the core. The explicit setup step places it in `<data>/інструменти`
  (`tools::Tools::locate`); without it the copies wait in the queue and videos that play as they are still
  play.
- **Known limit.** HDR video from iPhones (HLG, Dolby Vision) is converted to ordinary 8-bit colour without
  tone mapping, so its copy can look paler than the original. The original is untouched.

### Text on photos (`skrynia-ocr`)

The user's wish of 2026-12-12: like Google Lens, open a photo or a scan and every piece of text on it is
highlighted, so he can select it and copy it.

- **Models.** The usual two-model pipeline (PP-OCR style): a text detector (DB) and a line recogniser
  (CTC), as ONNX files, run by ONNX Runtime on the device: on the graphics card through CUDA or DirectML
  where the runtime can, else on the processor (feature `onnx`). For his archive the recogniser has to read
  Ukrainian, Russian and English (an East Slavic + Latin alphabet). The runtime library and the models are
  never downloaded by the core or at build time: the setup step places the library in
  `<data>/інструменти` and `det.onnx`, `rec.onnx`, `dict.txt` and `model.json` in `<data>/моделі/ocr`
  (`onnx::Models::locate`).
- **What is read** (`pipeline::recognize`). The picture upright (EXIF orientation applied, transparency on
  white) is scaled for the detector (longer side at most 1280, a multiple of 32), the detector's map
  becomes the boxes of the lines (tilted lines too), each line is straightened and read, vertical lines
  are read top to bottom, lines read with less than 0.5 confidence are dropped. The positions of the
  characters along the line give the box of every word.
- **What is kept** (`results`, step `ocr`, model = the model's name): the picture's size, the text (lines on
  one row joined by a space, rows by a new line) and, for each line and word, its text, confidence and box
  (four corners, in pixels of the upright picture). Derived data: can be rebuilt, not backed up.
- **What it gives.** The interface can draw selectable text over the photo from the boxes. In the same
  write, the recognised text is added to the file's search text, so the photo is found by the words on it,
  and the secrets check runs on it, so a screenshot of a password or a 2FA code becomes «Чутливе» like a
  text file would (the user's own decision about a file is never changed). Reading the file again keeps
  both (`parse` adds the newest `ocr` result to the text it searches and checks); reading the picture again
  replaces the old recognised text instead of adding it twice.
- **The job.** Queue kind `ocr` (priority 40). Reading a picture queues it when
  `parse::Options::enqueue_ocr` is on (once the models are installed); `job::queue_all` queues the whole
  archive after the setup step. A picture the user opens goes first (`job::hurry`). A picture that cannot
  be opened fails alone; a model that fails stops the run and leaves the pictures queued, so a broken
  install does not mark the whole archive as failed.
- **Tested** with a stand-in engine (the models cannot be fetched in the test environment): boxes, words,
  search, the secrets check, reading again, a broken model. The first run with the real models will be on
  his computer after the setup step; any tuning of the sizes and thresholds then follows his archive.
- **Text in documents** (`documents`, the user's question of 2026-12-12: "not only on photos, but in PDFs
  and others too?"). The text layer of PDF, Word, Excel, PowerPoint and OpenDocument files is read by
  `skrynia-parse`; the same `ocr` job now reads their pictures too, queued after reading like photos:
  - *PDF.* Each page's content (with its forms) is walked to find every picture it draws and where. The
    picture is decoded from the file itself, no page renderer: JPEG, fax (CCITT G3/G4) and the plain
    encodings (Flate, LZW, ASCII85/Hex, RunLength; grey, RGB, CMYK, indexed, separation; soft masks laid
    on white). JPEG 2000 and JBIG2 are counted under `skipped` and not read yet. On a page that has a text
    layer, a picture covering more than half of the page is a scan that already has its text (or a
    background) and is not read again (`covered_by_text`); smaller pictures there (a screenshot, a stamp)
    are read. A picture is turned the way the reader sees it (the page's `/Rotate` and the drawing matrix)
    before it is read, so sideways scans read upright. A picture drawn on many pages is read once.
  - *Boxes on the page*: every line and word of a PDF is kept in points from the top left of the page as
    the reader sees it (rotation applied), per page: `{"kind": "pdf", "pages": [{"number", "width",
    "height", "rotate", "text_layer", "lines"}], "text", "pictures_read", "covered_by_text", "skipped"}`.
    The interface draws the page and lays the boxes over it, scaled, so text can be selected on a PDF page
    as on a photo.
  - *Office and OpenDocument*: the pictures kept in the file (`word/media`, `ppt/media`, `xl/media`,
    `Pictures`), boxes in each picture's pixels with its path in the file: `{"kind": "document", "parts":
    [{"path", "width", "height", "lines"}], "text", "skipped"}`. Drawings (EMF, WMF, SVG) are skipped.
  - At most 300 pages and 400 pictures per document. A document stopped half way goes back to the queue
    and is read from its start next time. The recognised text joins search and the «Чутливе» check as for
    photos.
- **Not yet.** JPEG 2000 and JBIG2 pictures in PDFs, inline pictures in page content (small, skipped),
  a classifier for text upside down, and the setup step itself (with the Tauri shell). Text in video
  frames: see below.

## Milestone 6 (this branch): faces and the same-person groups (`skrynia-faces`)

The user's wish of 2026-12-12. The Python app has no same-person question yet (only a presence probe that says
whether a person is in the picture), so this is new work, not a port.

- **Models.** YuNet finds faces and their five landmarks (OpenCV Zoo `face_detection_yunet`, MIT licence; the
  `2023mar` file has a fixed 640×640 input, which the engine reads from the model). SFace turns each face,
  aligned to 112×112 by the landmarks, into a 128-number embedding (`face_recognition_sface`, Apache 2.0).
  Both run through ONNX (`ort`) on the device, behind the feature `onnx`; the setup step copies them to
  `<data>/моделі/faces/det.onnx` and `rec.onnx`, with `model.json` for the name and the levels. Nothing is
  downloaded by the program.
- **When it runs.** Reading an image queues it for `faces` (priority 45, after text) when the models are set
  up. The background job takes the queue through the single writer like text recognition does; if the model
  itself fails, the file goes back to the queue and the job stops, so nothing is lost.
- **What is kept.** Per file and model, in `results` (step `faces`, version 1): the picture's size, and for
  each face its box, landmarks, detector score, sharpness, how turned it is, and the embedding. Faces smaller
  than 20 pixels are only counted (`small`). Derived data: it can be rebuilt, is not backed up, and never leaves
  the device.
- **Levels.** SFace's published level for "the same person" is a cosine of 0.363; 0.5 is "almost certainly",
  0.3 "maybe". The archive uses them as they are. (Until 2026-12-23 it raised them to the 99.9th and 99th
  percentiles of random pairs; in a family archive random pairs are often the same person, so almost no group
  formed. See decisions.md, "Three grouping fixes from the clustering comparison".) An adjusted level, if ever
  needed, is learned from the user's «Так / Ні».
- **Groups.** Faces are grouped by average linkage at the "same" level, with what the user said as hard rules:
  faces he named one person start together, faces of different people, faces on one photo, a face he said is
  not this person, and two faces he said are different people are never joined. Faces under 32 pixels are not
  grouped. The groups go to meta `face_groups`: named groups first, each with its faces and their similarity,
  proposals (an unnamed face in a named group: score, a level in words, up to three reasons) and, for an
  unnamed group, hints at named people it is close to.
- **What the user says.** Naming faces (`people::name_faces`) is an ordinary user statement on the file:
  the person label (role `tag`, `{"kind":"людина"}`, found by name or made) with `solid=1` and `sign=1`, and
  the face boxes in the statement's properties (`faces: [{file, index, box}]`, matched to faces again by box,
  so a re-run of the model keeps them; putting the label on again by hand or merging it into another keeps them too). "Not this person" (`not_person`) takes the face out of that statement
  (the statement goes when no face is left) and keeps the decision in meta `face_decisions` (`not`); "two
  different people" (`apart`) keeps the pair there too. Every one of these goes to the journal. Naming a face
  again drops an old "not" for it.
- **Never automatic.** No face is named, no group gets a name and no two groups are joined without the user;
  the groups and proposals are only shown. His rule of 2026-12-12 applies as to labels: the user is smarter than
  the algorithm.
- **Command line.** `skrynia-rs setup --face-det … --face-rec …`, then `faces` (find faces and refresh the
  groups), `people` (numbered groups with names, counts, proposals and hints), and `name N ІМ'Я` (name every
  face of group N: his decision, written as his statement).
- **Not yet.** The same-person graph inside the fusion of milestone 3 (so «Мама» on a few photos spreads to
  events as proposals), a table for the decisions instead of meta, "not this person" and "two different
  people" in the command line, and the real models on his PC: the test uses a stand-in engine, because the
  model hosts are blocked here.

## Faces and text in video frames

The user asked on 2026-12-12 whether what works on photos also works in videos. It does now, for text and
faces; speech follows in the next section.

- **Frames** (`skrynia_media::frames`). ffmpeg (only the one the setup step puts in `<data>/інструменти`)
  decodes the video upright, as the player shows it, and sends frames as BMP pictures through a pipe; nothing
  is written to disk. A frame every 2 seconds at least, 40 frames at most per video, spread over its whole
  length (so a 20-minute film gives a frame every 30 seconds), the longer side at most 1280 pixels. Each
  frame says when it is shown (from ffmpeg's `showinfo`). From 10 seconds between frames, only key frames are
  decoded first, which is many times faster; if that gives fewer than three quarters of the frames wanted (a
  screen recording with few key frames), every frame is decoded. Needs ffmpeg 5.1 or newer (`-fps_mode`).
- **Text** (`ocr` job). Each frame is read like a picture. A frame is kept only when its text differs from the
  frame before, so a sign filmed for ten seconds is one frame; the video's text holds each line once and goes
  to search and the secrets check like a photo's. Result: `{"kind": "video", "every", "frames": [{"at",
  "width", "height", "text", "lines"}], "frames_read", "text"}`.
- **Faces** (`faces` job). Faces are followed from frame to frame: a face joins the track of the same person
  (similarity at the "same" level, never two faces of one frame), and each track keeps its clearest face with
  every second it was seen (`at`, `times`). So a person in a clip is one face in the groups, and the clip
  joins the photos of that person as a proposal like any photo.
- **When.** Reading a video queues it for both jobs when ffmpeg and the models are set up
  (`Options::video_frames`); `queue_all` of both jobs includes videos. Without ffmpeg a video waits in the
  queue and the run says how many wait. Both jobs stop at once when asked; a video stopped half way is read
  again from its start.


## Speech to text, structured

### Built: phrases with times, punctuation and paragraphs (`skrynia-speech`)

- **Sound.** `skrynia_media::audio::samples`: the first sound track of any file ffmpeg opens (voice messages
  in OGG/Opus, M4A, MP3, AMR, WAV, FLAC, and the sound of videos), as 16 kHz mono samples through a pipe;
  nothing is written to disk. A video with no sound is told apart from a broken file. Recordings over 3 hours
  are read up to 3 hours (`cut_at` in the result).
- **Spectrogram** (`mel`). Whisper's log-mel spectrogram, 80 or 128 rows as the model asks (large-v3 and
  turbo read 128), the same as the Hugging Face feature extractor: checked against a NumPy copy of it, equal
  to within 0.0001 on a test signal.
- **Model** (`onnx`, feature `onnx`). Whisper-type ONNX exports (onnx-community `whisper-*` folders): the
  encoder once per 30-second window, then the decoder token by token, reusing its past work through
  `decoder_with_past` when the model has it. The tokenizer is read from the model's own `tokenizer.json`, so
  its special tokens and languages always match the model. Full-precision files suit the graphics card (the
  GTX 1070 is slow at half precision); the `_quantized` files are smaller and suit the processor. Half-precision
  inputs (`_fp16`) and the merged decoder are refused with a clear reason. The engine sits behind a trait
  (`SpeechEngine`), so whisper.cpp or another runtime can replace it without touching the rest.
- **Reading** (`decode`). Whisper's own way of reading a long recording: window by window, greedy decoding
  with its timestamp rules (times in pairs, never going back, the first within a second), the language found
  once on the first window (or given: `--language uk`), windows the model calls silence skipped, and a window
  that reads badly (repeats itself, compression over 2.4, or unsure, average log-probability under −1) read
  again with a little chance (temperatures 0.2 … 1.0, a fixed seed, so a file always reads the same way). An
  unfinished phrase at the end of a window is read again from its start in the next one.
- **Structure kept.** Phrases with their start and end (to play from any sentence), their text with the
  model's punctuation and capitals, how sure the model was; paragraphs at a pause of 2 seconds or more, or at
  the end of a sentence once a paragraph is long. Result (step `speech`): `{"language",
  "language_probability", "duration", "segments": [{"start", "end", "text", "logprob", "speaker"}],
  "paragraphs": [[0, 1], [2]], "speakers": [{"label", "seconds", "voice"}], "text", "sound"}`.
- **Search.** All recognised text of a file (on its pictures, then what is said in it) goes into search after
  its own text, each part replaced by its newer reading (`parse::recognised_text`,
  `parse::update_recognised`, shared with the text job), and the secrets check runs on it. Reading the file
  again keeps it. For the Python app's archives nothing changes: they have no `speech` results.
- **When it runs.** The `speech` queue (priority 50, after faces, before playback copies) gets every sound
  and video when the model and ffmpeg are installed (`Options::enqueue_speech`), and files with sound
  extensions the type sniffing does not recognise (`.mp3` without ID3, `.aac`, `.amr`, `.wma`, `.opus`,
  `.m4a`). Without ffmpeg recordings wait in the queue. A stop takes effect within a token; a recording
  stopped half way is read again.
- **Differences from Whisper.** No conditioning on the previous window's text (it makes loops worse and
  each window is read on its own); one sample per temperature instead of five; a phrase with only one time at
  its start begins at that time, not at the window's start.
- **Not yet.** "Who is speaking" (proposing a known person for a voice), words with their own times, and
  the dictation window below. The real models are not run here (huggingface.co is closed to this sandbox);
  the first real run is on the user's PC, after the setup step.

### Built: speakers, «Мовець 1», «Мовець 2» (`speakers`, `fbank`, `voices`)

- **Voice prints.** A speaker model through ONNX (`voices`, feature `onnx`): the WeSpeaker and 3D-Speaker
  models that sherpa-onnx publishes on GitHub (for example `wespeaker_en_voxceleb_resnet34.onnx`, 26 MB; a
  voice print does not depend much on the language). They read Kaldi filter-bank features (`fbank`: 25 ms
  frames every 10 ms, Povey window, 80 bands from 20 Hz, the mean taken away); how the sound is scaled and the
  features normalised is read from the notes in the model file (`normalize_samples`,
  `feature_normalize_type`; checked on the two published files). NeMo models want other features and are
  refused with a reason. Installed by `setup --voice FILE` into `<data>/моделі/voices`.
- **Telling voices apart** (`speakers::assign`). Each phrase of a second or more gets a print (long phrases in
  pieces of up to 10 s, averaged); prints are grouped by average linkage on cosine similarity, merged while
  they are at least 0.5 alike (`--voice-same` at setup changes it); a voice heard under 3 seconds in all joins
  the most alike longer voice; a phrase too short to judge takes the voice of the phrase nearest in time.
  Voices are numbered in the order they first speak, and a new paragraph starts where the voice changes. The
  grouping is a nearest-neighbour chain (n² time), so a 3-hour recording with thousands of phrases is fine.
- **Kept.** Each phrase's `speaker`, and per voice its label, seconds and print (`speakers`), so a later step
  can *propose* that a voice is a person the user named elsewhere. Nothing names anyone or joins recordings
  on its own. The CLI's `text` shows the speaker where the voice changes.
- **Optional.** Without the speaker model, or if it fails to load or run, the text is read anyway, without
  speakers (`voices_error` says why when it failed on a recording). Recordings read before the speaker model
  was installed keep no speakers for now; telling them apart later without reading the text again is planned.

### Planned

The user's wish of 2026-12-12: voice messages and the sound of videos become text, and the text must be
structured, not a heap of words without punctuation or speakers ("таке місиво, що слабо допоможе").

- **Model.** A Whisper-class speech recogniser through ONNX, multilingual, so Ukrainian works (with Russian
  and English); fetched only in the explicit setup step. ffmpeg (the same one used for playback copies, `skrynia-media`)
  extracts the audio track of videos and decodes voice-message formats (OGG/Opus, M4A, AMR) to 16 kHz mono.
- **Structure kept.**
  - *Punctuation and capitals*: Whisper-class models produce them; no word dump.
  - *Segments with times*: every sentence or phrase keeps its start and end, so clicking it plays the video or
    the voice message from that moment, and search results open at the right second.
  - *Speakers*: speaker separation (diarization) by speaker embeddings from a small ONNX model, clustered per
    recording into «Мовець 1», «Мовець 2»… Turns follow the speaker changes.
  - *Paragraphs*: a new paragraph at a speaker change or a long pause.
  - *Who is speaking*: a speaker can be proposed as a known person when the voice matches the same speaker in
    other recordings or a face in the same video (the same-person graph). Only a proposal; the user confirms,
    and only then the name replaces «Мовець 1» across that recording.
- **What is kept.** One result per file and model in `results` (step `speech`): language, then segments as
  records (start, end, speaker, text, confidence), and the speaker embeddings for matching. The text also goes
  into the search index, so a video is found by what is said in it.
- **When it runs.** A background job after import, long files in chunks so a cancel or a user action never
  waits; the heaviest jobs prefer the strongest device and charging phones at night, as agreed for spaces.
- **Dictation window (the user's wish of 2026-12-12; decision 1.16 in docs/spaces-and-devices.md).** A window
  for recording a voice message where the words appear on screen while he speaks, in two passes:
  - *First pass, live*: a small quantised model on short overlapping chunks of the microphone stream shows
    words within a second or so. This text is marked provisional (shown lighter) and is never the final record.
  - *Second pass, accurate*: the full model, with punctuation, capitals and the structure above, runs a few
    seconds behind on finished phrases (cut at pauses) and replaces the provisional words in place, phrase by
    phrase, so text does not jump around elsewhere on the screen. If his computer cannot keep both passes up
    in real time (the GTX 1070 is the reference), the second pass runs once he stops recording, and until then
    only the first pass shows; the core measures this on the device and picks the mode, he can override it.
  - *Core side* (speech step): a streaming API (`start`, audio frames in, `provisional` and `final` phrase
    events out, `stop`), both passes as jobs of a new priority "recording" that sits above background work and
    below his own clicks, so dictation never waits for indexing and the interface never waits for dictation.
  - *Kept*: the recording itself as an audio file in the archive (an ordinary file like any other), with its
    structured transcript as its `speech` result, so it is searchable and replayable from any sentence.
  - *Window* (Tauri step): record and stop, live text, the provisional text swapped in place, edit before
    saving.

### Built: the dictation window's core (`dictation`)

- **Two passes.** `Dictation` takes 16 kHz mono samples as they come. While there is speech it shows a
  *draft* about every second: the fast model reads what is being said now, with no second tries. When the
  speaker pauses (0.7 s), or after about 20 s of unbroken speech, the phrase is read again with the accurate
  model (or the same model with all of Whisper's second tries) and comes out *final*, with its times,
  punctuation and capitals, replacing the draft of that stretch. In long speech every phrase but the last is
  final, and the last is read again with what follows, so no word is cut in half.
- **Speech and silence.** 30 ms frames louder than −40 dBFS (`speech_level`) are speech, checked frame by
  frame, so a pause inside sound that arrives all at once still ends its phrase. Silence alone says nothing,
  and only its last 0.2 s is kept for the start of the next word.
- **The language (decided 2026-12-13, «Як у Telegram»).** Given, or found on each finished phrase, so speech
  that moves between languages is read in the language of each phrase; a phrase the model is less than half
  sure about keeps the language before, and drafts are read in the last language found, so the text does not
  flicker. The user can pick another while speaking (`Msg::Language`): the phrase being said is read again in
  it, finished phrases stay. Each change comes out as a `Language` event.
- **Never in the way.** `spawn` runs dictation on its own thread: the interface sends samples and reads
  `Draft`, `Final`, `Language`, `Error` and `Finished` events, and never waits. Sound that comes in while a reading runs is
  taken together afterwards, so on a slow computer drafts get rarer but dictation never falls behind by more
  than one reading. Dictation does not touch the archive while it listens.
- **Trying it.** `skrynia-rs dictate ФАЙЛ` feeds a recording in quarter seconds as a microphone would (real
  time, or `--pace fast`) and prints the drafts on one line and the finished phrases below.
- **Not yet.** Keeping the recording as an archive file
  with its transcript as its `speech` result; a smaller quantised model for the drafts beside the full one
  (both engines are already separate, the setup step installs one model today); measuring the device and
  waiting with the accurate pass until the speaker stops when the computer cannot keep up.

### Planned: his own words in what is said

Decided 2026-12-25 (decisions.md, "Voice recognition learns his own words"): names the model cannot know are written the
way he writes them. The same for dictation, voice notes, stories, voice messages and the sound of videos. Not built:
today `decode` gives the model only its start, the language and the task.

- **Dictionary.** Worked out on the device from his own labels (not the archive's), `label_aliases`, his names for shared
  labels, names of people, unusual words of the notes he typed and his corrections. Made with no model, renewed when one
  of these changes; it can be thrown away and made again. Which words are ordinary, and so never replaced, has to come from a
  list of common words of each language; which list is chosen when this is built.
- **Hint (`decode`).** Words of the dictionary go before the start token, after `start_of_prev`. A Whisper-type model
  takes 224 tokens there at most, a few dozen names, and of a long list only some come out right. So the words are
  picked: those near what was already said in this recording, then the labels of the file, its folder or its batch,
  then labels used lately. The text of the window before is still not given. A window that reads badly is read again
  without the hint. A model that takes no hint works without one.
- **Spelling.** Fixed rules after a phrase is read accurately and before it is shown as final or saved: one to three
  heard words are compared by sound with the dictionary, across both alphabets. `name_key` is too strict for this (it
  makes «беглінг» `behlinh` and «bagLING» `bagling`), so a looser comparison is needed: like sounds count as near,
  not only equal letters. Two of his words equally near, or an ordinary word: left as heard. An ending said in the same
  alphabet stays («Шрайка»). Times, speakers, order and paragraphs are not touched.
- **The tidy pass** of a story (`clean::tidy`) stays as it is and runs after this step; its tests, which allow no word to
  be replaced, stay too. This step gets tests of its own: outside the words of the dictionary the text is the same, letter for
  letter.
- **Learning.** Where he can edit the text, what was shown is compared with what he wrote. A pair that sounds alike is a
  correction, and so is a replacement he changed back. Pairs are his data: the journal's `own` part, beside the
  examples for duplicates, never the `files` part that goes to other people. How near is near enough is learned from
  them on each device and is not written down.
- **Kept.** The `speech` result keeps, for each replaced word, what was heard. Nothing of this is written into his notes.
  Search gets the text in his spelling, so a voice message is found by the name of a label.
- **Only while a recording is being read.** A text that is there already is not gone over when the dictionary grows, neither his
  notes nor the `speech` results: the base rule in [architecture.md](architecture.md). A recording is read anew only when he asks.
  So when this step is built, `job::VERSION` is not raised for it: a higher number sends every old recording to be read again.
- **To measure first**, on his recordings of Ukrainian mixed with English, with every size of model that the device check
  offers: with the hint and without it, his words right, words changed wrongly, words nobody said, English words right.
  Whether English words that are not his need something more is decided after that.

## Milestone 7 (this branch): the window (`skrynia-app`, `skrynia-app-core`)

A first window over the Rust core, so everything built so far can be tried with a mouse rather than the
command line. Tauri 2 shows a plain HTML interface (`crates/skrynia-app/ui`: no framework, no build step);
the Rust side is a thin layer of commands over `skrynia-app-core`, which holds all the logic and its tests.

- **Never waiting.** Every command runs off the window's thread (`spawn_blocking`); reading uses its own
  connection; writes go through the single writer, the user's in its user line. Long work reports through
  events: `work` (the background work), `import` (how far, then the result), `dictation` (drafts, phrases).
- **Archive tab.** The data folder is typed in and remembered in the app's own settings (with the last
  eight). The archive at a glance: files by kind, the trash, label suggestions, what is installed (ffmpeg,
  onnxruntime, each model), what waits in each queue. Pause and go on. Import of a folder, refused for a
  copy of the real archive whose originals lie elsewhere (as on the command line).
- **The background work** (`work`): one thread reads new files, then text on pictures, faces (the groups
  are rebuilt after new faces, nothing named), speech (with speakers when that model is installed) and video
  copies, a few files at a time, each step only once its model or tool is installed; models load on first
  use; a model that fails is left alone until the user goes on, imports or reopens. Pausing stops after
  the file in hand.
- **Search tab.** Words are searched in names, text, text on pictures and what is said (quoted, so nothing
  is taken as query syntax); no words shows the newest files. Pictures show as themselves. One file: the
  picture or the player (a video that needs a copy says so and goes to the front of the copy queue), kind,
  date and where it came from, size, pixels, faces, «Чутливе», labels, every place it was imported from, its
  text, the text on its pictures, and what is said, by paragraph and speaker, each phrase's time moving
  the player there.
- **People tab.** The groups "may be one person", faces cut out of their photos by their boxes, the hints
  "maybe …", naming a group (the user's statement, first in the writer's line; the groups are rebuilt) and
  "not this person" on a face of a named group.
- **Dictation tab.** The default microphone (cpal) on its own thread, any rate and channels turned into
  16 kHz mono (averaged over each sample's span, which also keeps out what 16 kHz cannot carry), the
  dictation core on another; drafts in grey while speaking, the accurate phrase after each pause. Stop
  finishes the last phrase and saves the recording (16-bit WAV) and its text into `<data>/Диктування`; an
  hour at most per session. Nothing said, nothing saved. Every phrase can be edited at once, the grey
  tail too. A phrase the user typed into is his: the model never writes over it and nothing is offered
  beside it (no buttons); a phrase with the cursor in it is not changed until the cursor leaves. As in
  Telegram, typing into the grey tail makes the words it showed his: what is said after them comes in a new
  grey tail at the end, and the phrase's accurate reading leaves out the words he took, so new words never
  go into the middle of his text. A language list beside the microphone («Мова: сама», or a language) is
  kept for the next time, can be changed while speaking, and shows the language found («Мова: сама
  (англійська)»). His edits are written over the saved text (`dictate_rewrite`, only a
  `.txt` in `<data>/Диктування`); the recording stays as it was.
- **«+» (bottom right).** The familiar speed dial: «+» turns into «×», the screen dims and four actions
  slide out: «Додати файли» (the system dialog, one file or many; a folder, or files, can also be dropped
  anywhere on the window, and either way all of it becomes one import batch with «🎙 Розкажи, що це за
  подія» after it), «Записати голосову нотатку» (a new note with the recording already on; the text comes
  into it as it is heard), «Написати текстову нотатку» (a new note open at once with the cursor in it,
  like Obsidian) and «Створити новий простір» (only says that spaces come later). A click anywhere else,
  or Esc, closes it.
- **Notes keep themselves (the user's rule of 2026-12-12).** No save button. A typed note's file
  (`Нотатка <date time>.txt` in `<data>/Нотатки`) is made with its first words and written 0.7 s after
  each change and when the note is left (another tab, a new note, the window closing). A note left empty
  is removed at once, so no empty «Нова нотатка» stays behind; the core only ever writes or removes a
  `Нотатка ….txt` in that folder. A voice note's edits are written over its recording's text the same way.
  Looking at another tab does not stop a recording; starting a new note does.
- **Folders at the left (the user's wish of 2026-12-12, like Obsidian).** The archive's folders as they
  lie on disk (the originals' folder), not hidden any more: folders open in place with their files, a
  folder's files also show at the right as a gallery, a file opens its page. Always shown on a wide window;
  under 900 px it slides out with ☰. Read from the archive's own list of files (`browse::folder`), so a
  file in the bin is not shown.
- **Where new files go («Налаштування» → «Куди класти нові файли»).** The archive's top by default, or a
  folder the user picks (kept per archive in the window's settings). Files added with «+», dropped on the
  window or imported as a folder go there under their own names, a folder with its own name and
  everything under it; a name already taken by other bytes gets ` (2)`, the same bytes are not copied
  again (`import_paths`/`import_folder_into` with `into`). Files already in the archive are never moved
  or renamed: the old year/month folders with date names stay as they are and show in the tree as such.
  Without `into` (the CLI, the Python-compatible path) the old layout is kept.
- **«Перекласти все в корінь» (the user's word of 2026-12-12: «можна зразу злити все в одну кореневу
  теку»; later «потрібно одноразово… потім мені ця функція взагалі не потрібна»).** Not in the window: a
  one-time file next to the launcher, `Перекласти в корінь (один раз).cmd`, asks for the archive folder,
  shows the preview and moves only after he types «так» (CLI: `skrynia-rs --data ПАПКА to-root`, `--apply`
  to do it). Never runs on its own. The preview (`arrange::plan_to_root`) lists how many files move,
  from which year/month folders, and which get ` (2)` because the name is taken (big and small letters
  count as the same, as on Windows). Only `YYYY/MM/name` files of the originals' folder move, each to the
  top under the name it was first found with; the user's own folders and Скриня's service folders are not
  touched. `arrange::apply` moves the files, then changes every path in one database transaction (with a
  `move` line in the journal for each); if a file cannot move, a name turned up since the preview, or the
  database does not match, every file goes back and the database stays as it was. Old folders are removed
  only when empty. The window must be closed while it runs. Refused for a copy whose originals lie outside its data folder.
- **The bin is a hidden folder in the space (the user's word of 2026-12-12, like Obsidian's `.trash`).** A file
  put in the bin moves into `.trash` at the top of the originals' folder (`name (2)` when taken) and its
  path in the database changes in the same writer job; where it lay is kept in the file's `extra`
  (`trash_from`). Restoring moves it back there (`name (2)` if that name is taken now); undo from the
  journal does the same. If the action fails, every file that moved goes back. A file not on disk is only
  marked, and files trashed before this stay where they are. The tree at the left never shows `.trash`
  (nor any dot-folder). The bin's tab says where each file was.
- **The bin empties itself (the user, 2026-12-25; decisions.md, "The trash empties itself").** `skrynia_import::emptying`.
  A *look* reads what lies in `.trash`, counts time (`Clock`, kept in `meta`), keeps for each file when its stay began
  (table `bin_stays`, made when first needed) and says what has to go. Files are then erased in short writer jobs at background
  priority, so his own actions go first; each job checks the setting and each file once more just before. A file leaves the disk
  and the pages in one job: the record is changed first, the bytes go last, and only a failed commit can part the
  two, which the next looks settle. `skrynia_app_core::emptying` gives the window the setting and asks before a choice that
  would erase something at once; the keeper's thread (`place.rs`) runs a look when the space opens and every five minutes.
- **Duplicates in three tabs (agreed with the user 2026-12-12: «давай зробиш так, як ти пропонуєш»).** He
  must know duplicates take room, but nothing nags: no popups, warnings or "new" badges. One group per set
  of copies or similar shots, newest first, each file with its picture, size, resolution, where it lies
  and when it was added. «Пропозиції»: groups he has not marked; «У кошик» per file and «Це навмисно» for
  the group (the old «Лишити всі», `dups_keep_all`). «Погоджені»: the marked groups, the same view, still
  with «У кошик»; a new file joining the group brings it back to «Пропозиції» (the files still in the
  archive are no longer a subset of the kept set). «Видалені»: groups with files in the bin, each shown
  where it lies in `.trash` and where it was, with «↩ Відновити», and the group's other files beside it. A
  file he puts in the bin from a group keeps its place in the group (`dedupe.чому` «ти обрав інший
  кадр», as in the Python app), so it shows there. The page and «Огляд» say how much room the extra files
  take (each group less its largest file) and how much of it is on purpose. Byte-identical files are
  stored once by design (`locations` is one row per content and volume), so they take no extra room; the
  page lists them folded away under «Пропозиції». Keeping real separate copies would need a schema change.
- **Full screen (the user's wish of 2026-12-12).** F11 or Alt+Enter puts the window over the whole screen with no title
  bar or buttons (Tauri `setFullscreen`, permission `core:window:allow-set-fullscreen`); F11 or Alt+Enter again, or Esc,
  brings it back as it was. Esc first closes an open «+». Alt+Enter is caught before any field, so it puts no new line in a note (Shift+Enter and Ctrl+Enter stay the note's own).
- **Files shown.** Only the data folder and the archive's originals are open to the window (Tauri's asset
  scope); the page's content rules allow nothing else.
- **Built and seen.** Built and run on Linux under a virtual screen: the archive, search, one file, people
  (with a hand-made group) and the dictation tab's message without a model. Windows is where it is meant to
  run (WebView2 comes with Windows 10 and 11).
- **Stories.** The «Розповіді» tab and the power setting: see "The voice story of an import batch".
- **Not yet.** The dictated recording as an archive file with its text as its `speech` result. The old
  app's pages are now in the window: see "The old app's pages in the window".

## The old app's pages in the window (`skrynia-review`, `skrynia-setup`, 2026-12-12)

The user asked to move the old app's pages into the window so that Rust is the only program. All of them
are ported except «Діагностика експерименту», which the user dropped ("the experiment was just an
experiment"). The logic lives in `skrynia-review` (what the user decides and what the archive shows him to
decide) and `skrynia-app-core::pages`; the window reaches it through two commands, `page` (reads, on the
reader connection) and `act` (the user's changes, first in the writer's line, then the background work is
woken). Every change shows at once; nothing about labels changes without the user.

- **Menu pages.** «Знахідки» (grouped findings, sorted, paged; confirm, reject, group), «Усі мітки» (the
  tree; a label's page with its files, renaming, hiding, its period and kind, merging and deleting, each
  the user's own act),
  «Невпевнено», «Вміст не розібрано», «Журнал» (with undo), «Папки» (the folder tree with each folder's
  files), «Кошик» (restore; empties itself since 2026-12-25) and the duplicate groups.
- **One file.** Beside what the search tab already showed: the labels by branch with ✓/✗/× (a removed label
  can be put back from the message that follows), the date with its source and the user's own date, the
  folders it was imported from, the trash, a label added by hand, the files near it (copies, similar, the
  same event, letters, the user's own labels), and «Знайти схожі за виглядом» by the file's own look vectors.
- **Settings («Налаштування»).** One place for what decides where the archive is and what may run: the
  archive folder (open, new, recent), the background work (pause/go on, the first-open permission, what
  waits, «працювати й від батареї») and the tools and models. On start with no archive the window opens
  here; the «Архів» tab, the header's work line and the «Люди» hints link here. Each tool and model is installed from files the user downloaded himself and
  points at (the same rules as `skrynia-rs setup`, now in `skrynia-setup`). Nothing is downloaded and
  nothing is checked on the network when the program starts; installing wakes the background work, which
  then queues the files the new model can read. Downloading from inside the program is not built: the
  model addresses could not be checked from the build machine.
- **«Огляд».** «Статистика та імпорти» (counts that open their page, kinds, the last ten imports),
  «Голоси графів» (how the fused graphs voted when the background grouping last built events: outings,
  their parts, why a part holds together and why it stays apart from its neighbours; «Перерахувати» only
  asks the background grouping) and «Карта зв'язків».
- **«Карта зв'язків»** (`pages/map.rs`, `ui/graphmap.js`), a port of `graph_map.py`. The raw graphs (the
  measured look cosine among them), the outing and same-thing questions (odds relative to each question's
  own boundary) and the summary (each evidence family counted once) are scored on the questions'
  candidate pairs plus map-only local links. The layout is three weighted-distance landmarks per connected
  part, packed by file count; lines are each file's strongest four, at most 16 000. Choosing an anchor
  compares it with every file; a second click shows the pair, graph by graph. Built once per archive
  revision (files and dates, the outing generation, the last decision) and kept until it changes. One
  difference: geographic neighbours are found by a full comparison up to 20 000 places with coordinates,
  and only along latitude and longitude above that (the Python used a k-d tree).
- **Tested** with Rust tests on small archives (`pages::tests`); the window itself was not run on the build
  machine this time (no WebKit there), so it is first seen on Windows.

## The label filter and slices (`skrynia-slices`)

The user's ask of 2026-12-12: a filter over labels that is the base of the interface, and a filter saved under a
name as a **slice** («зріз», like a saved Obsidian Bases view). Users never type brackets or ids: a label is
picked by its name or one of its aliases.

- **The filter.** Labels joined by «і» (all of them), «або» (any of them) and «без» (none of them), nested as deep
  as needed, plus the file's kind, a date range (`2024`, `2024-05` or `2024-05-17` at either end), people (labels
  under «Люди») and places (labels under «Місця», or a point and a distance in km on the file's GPS). The query is
  JSON: `{"filter": {"all": [{"label": "Карпати"}, {"not": {"person": "Оля"}}]}, "proposals": false, "sort":
  "newest"}`; a map with several keys means "all of them", unknown keys are refused rather than ignored.
- **What counts as a label on a file** follows the rules of Codex's schema 9 (commit af272c2, see below), worked
  out on `file_labels`: the user's (or everyone's) positive statement; open
  proposals of the archive (`source='proposal'`, not service) count only when the user ticks «рахувати й
  пропозиції Скрині»; a file the user said "no" to never matches. Trashed files never show.
- **Finding a label by a word** goes name, then alias, then `name_key` (so «Shrike» finds «Шрайк» with no alias).
  A word that fits two labels is never guessed: the filter refuses it and names the candidates. Once found, a
  label is kept by its id, and the current name is written back, so a slice survives a rename.
- **Label notes.** Each label may have its own Markdown note in `<space>/.skrynia/labels/<Name>.md`: frontmatter
  `skrynia: label`, `format: 1`, `id`, `name`, `aliases`, and below it the user's free description. Скриня writes
  only `aliases` (and the id and name on a new note), keeps every other field and the body as they are, writes
  through a temporary file, and refuses a note of a newer format. A hand-written note without an id is matched by
  its name or file name; a note it cannot place is reported in the window, never acted on. An alias that is
  another label's name or alias is refused. The archive's own `label_aliases` table (schema 9) is read too when
  it exists; the note is where the user's own aliases live.
- **Slices.** `<space>/.skrynia/slices/<Name>.md`: frontmatter `skrynia: slice`, `format: 1`, `name`, `filter`
  (labels written as `"[[Карпати]]"` plus their `id`), `proposals`, `sort`; unknown fields and the body are kept on
  every save, a newer format is refused, and a second slice with a taken name is refused unless the user saves over
  the one he opened. Embedding a slice in a note is later.
- **No types are shown (the user, 2026-12-12: «Всі мітки повинні автоматично втратити тип і стати просто
  мітками»).** A label is shown by its name only; the old wide branches («Люди», «Події», «Речі») and the old role
  are never shown in the picker, the file card or an error. The role column still exists in the archive because
  the event engine and the rules for proposals read it; nothing the user sees depends on it. Two labels with one
  name get a hint so the user can tell them apart: the label each is most strongly linked to («пов'язана з
  «Карпати»»), or else the years of its files («файли 2024 року»). The person and place filters still use the
  branches internally to find the right labels.
- **Same-name labels are a merge proposal.** The window lists labels whose names are the same (case and accents
  ignored) under «Мітки з однаковою назвою» with «Об'єднати» and «Це різні». Nothing merges by itself. «Об'єднати»
  keeps the label with the most applied files (then the user's own, then the older one) and its name, moves the
  other labels' files, statements, aliases (archive and notes) to it, moves their notes to
  `.skrynia/labels/об'єднані/`, and writes it to the journal; «Це різні» is remembered (`labels_distinct`) and the
  pair is never proposed again. Colour variants such as «Shrike red» and «Shrike» have different names, so they are
  never proposed.
- **Counts include proposals separately.** A label shows its applied files and «ще N лише в пропозиціях». An
  automatic event whose members are still only proposals shows 0 files with N proposals; this is why many dated
  events showed «файлів 0». Labels with neither files nor proposals go to the end of the picker; nothing is deleted.
- **The formula field (the user's choice, 2026-12-12).** The filter is one field, like a search box with chips:
  labels are blue chips with «#», «і», «або», «не» and brackets are chips of their own. Typing opens a list under
  the field: «Мітки» (with file counts), «Для формули» (the operators; first when the text is exactly one, so
  «не» offers the operator and a label named «не»), and «Інше»: the word inside files, or the text kept as a label
  that does not exist (shown dashed in red with a hint). The first choice is highlighted; ↑↓ move, Enter or Tab
  accept, Space never accepts, Esc closes, Backspace in an empty field removes the chip before it. Clicking «і» or
  «або» switches it, × removes a chip, chips are dragged to a new place, and a palette beside the field has «і»,
  «або», «не», «(», «)» to click or drag in, plus «+ мітка». «не» binds first, then «і», then «або»; two labels side
  by side mean «і». A broken formula (a missing bracket, an operator with nothing after it) shows a short hint and
  runs nothing. There is no separate "reads as" line: the field shows the formula itself. Only found files are
  shown; when none, «Нічого не знайдено». An empty field shows every file. The type, dates and place stay under
  «Тип, дата, місце на мапі» and join the formula with «і».
- **In the core** the formula is the same JSON as before (`all`, `any`, `not`, `label`), plus `text` (words
  inside files: the text index for files already read, the folder and name for files not read yet) and `unknown`
  (text kept as a label that does not exist: matches no file, kept as typed in a saved slice).
- **The window.** The «Пошук» tab, top to bottom (the user's layout, 2026-12-12): a block of slice chips that wrap
  onto more lines, «Усі файли» first; the formula field with its palette; the found files, 60 at a time with
  «Показати ще». There is no separate «Зрізи» tab. A slice chip starts with a magnifier, a label chip with «#», so
  the two never look alike. A press on a slice chip puts its formula into the field. «Зберегти зріз» first shows a
  name field already filled from the first labels («Шрайк», «Шрайк і ще 2»), never the raw formula; a second press
  or Enter saves. A double-click on a slice chip (a long press on a touch screen) renames it in place, and its file
  is renamed with it. Every call is off the window's thread and the newest answer wins. Clicking a label chip opens
  its panel, where its aliases are added and removed. A saved slice that puts a type, date or place inside brackets
  runs as it is and is changed in its file. Words typed into the field and kept as «слово всередині файлів»
  replace the old search box; results are sorted by the sort choice, not by how well they match. Built and run on
  Linux under a virtual screen.
- **Most used first, then «Ще…» (the user's ask, 2026-12-12).** The row above the field shows the most used slices
  and labels, as many as fit in two lines, then a «Ще…» chip. How often a slice is opened or a label picked is
  counted in the window for now (not in the archive); with no count yet, slices and labels with the most files
  take turns. «Ще…» opens a panel with every slice and every label in two parts and a search of its own: right
  under the chips on a computer, a sheet from the bottom on a narrow screen. A press on a label there or in the
  row puts it into the field; a press on a slice opens it. A label already in the field is shown filled.
- **Where the folders are.** The space's folder keeps its notes and slices in
  `<data>/.skrynia/`. Obsidian does not show dot-folders, so these notes do not appear in an Obsidian vault opened
  on the same folder; whether Скриня should keep them in a visible folder is open.

### Schema 9 (Codex, af272c2)

Rust follows schema 9 (`rust/schema/v9.sql`): the views `finding_candidates`, `event_candidates`,
`applied_file_labels`, `applied_statements`, the `label_aliases` table and `previously_adopted_events`. The file
card and the search index read `applied_statements`, so an open event proposal is never shown or searched as a
label. Adding or removing an alias in the window writes both the label's note and the archive's `label_aliases` row
(the note stays where the user's aliases live; the row is what search and the Python code read). The upgrade from
schema 8 was checked against Codex's Python migration on the same archive: every table and view came out the same.

### Schema 10: his labels in a store of their own (2026-12-14)

`rust/schema/v10.sql` adds `user_labels` on top of schema 9: the user's own statements, «так» or «точно ні», and
nothing the archive works out (docs/decisions.md, «His labels first»). `labels::assign` writes a statement of his
there first; triggers keep its copy in `file_labels` (provenance `user`, model `''`, attribution `user`) an exact
echo and refuse any other write that would create, flip or re-attribute it; deleting the copy (unmark, a deleted
label or file) takes it out of his store too. Readers keep reading `file_labels` and the views. Python makes
schema 9; the interop tests bring its archive up to 10 before Rust opens it.

### Schema 11: everything he says apart (2026-12-25)

`rust/schema/v11.sql`: `user_facts`, `user_faces`, `user_label_facts`, `user_answers`, `user_carried`, and `gone_at` beside
`trashed_at`. The rule, the tables and what the upgrade does: [layers.md](layers.md). In code: `skrynia_store::said` (facts of
files and labels, faces) and `skrynia_store::answers`. To ask whether a file is there, use the generated column `files.here`
(neither in the bin nor missing). The Python code does not know these places: it can read such an archive, but what he says
there would not be his. An archive is changed by one of the two only.

### Planned: reading notes (decided on the call of 2026-12-12)

- **Parser: `pulldown-cmark`.** It is fast and gives byte offsets for every link, so a renamed label can be
  patched in place in the user's text without reformatting anything else. Frontmatter is read and written
  separately (today a small own reader on `yaml-rust2`; `gray_matter` is an option). Comrak and markdown-rs were
  considered and rejected: notes are mostly short, so speed and minimal edits matter more than a full tree.
- **One small notes library** shared by Скриня and bagLING, with no file system or threads inside it so it builds
  for WebAssembly: frontmatter, links and their offsets, mentions, in-place edits.
- **Mentions of people.** In a note the user can @-mention a person who shares a space with him (not a full
  contact list). He can also attach his own private label to such a person; that label is his alone, like his
  other private labels. Mentioning a space in a note is not needed (the user's view).

## The voice story of an import batch (`skrynia-story`, decided on the call of 2026-12-12)

After a batch of photos is imported, the user can tell in a few words what the event was. What was said
becomes hints for the graphs: which photos of the batch are one event, and which older event they belong to.
Nothing is applied by itself: every hint is a card the user says yes or no to.

- **The story is a note of its own.** `<data>/Розповіді/<date> <batch>.md`: a small frontmatter (batch,
  when recorded, the recording, the events the user joined it to, the cards he said no to) and a body with
  `![[<recording>.wav]]` and the tidy text. The window shows a player in place of the link and the text;
  «Редагувати» shows the body as it is in the file. The original recording lies next to the note.
- **Only the tidy text is kept** (his word: no raw transcript). The tidy pass (`clean::tidy`) is a fixed set
  of rules, not a model: sounds of thinking («е», «мм») and «ну» go, a word said as a pause between commas
  goes, a word or two said again at once is kept once, words cut off half-way go; punctuation and capitals
  are set right. No word is replaced or moved, no paragraph is joined or split. The tests check that the
  tidy text keeps the same words in the same order, only fewer of the dropped kinds. A story he typed is tidied the
  same way when it is saved, line breaks and the hyphens of a list included (his word, 2026-12-26: «так і повинно бути»).
- **Cues** (`cues`, `dates`): dates («у суботу», «12 грудня», «позавчора», relative to when the story was
  recorded), names of known events, people and places and their aliases, and the words left over as a
  suggested name for a new event.
- **Cards** (`propose`, `app-core/story.rs`):
  - "these N photos fit event X": an existing event named in the story or with photos near the batch in
    time (up to 30 days) or place (2 km), with its reasons and the event's own photos to compare;
  - "these N photos look like one event": a group of the batch from the graphs' fusion (never by time
    alone: where the graphs find no group there is no such card, 2026-12-23), with photos taken nearby in the days
    around it that belong to no event yet; it needs a name (typed, or the one heard in the story).
  Every photo on a card has a tick. «Так» writes only the ticked photos, as the user's statements, first in
  the writer's line; the unticked ones are remembered and not offered for that event again. «Ні» is
  remembered in the note and the card does not come back.
- **The window.** After an import the window offers «🎙 Розкажи, що це за подія». The «Розповіді» tab:
  the batches with their stories, a big microphone button with the drafts and phrases as they are said,
  a field to type the story instead, the note, and the cards. Speaking uses the dictation core; with no
  speech model the recording is saved and the note waits for its text.
- **The text comes beside his words, never in their place** (built 2026-12-26, `note::set_text`; the base rule in
  [architecture.md](architecture.md)). A note that waits for its text is an ordinary file, and he may write in it with
  another program.
  - *Where it goes:* under the recording's link, wherever he left it; at the end when he took the link out. Everything else
    in the file stays letter for letter, the head and the line ends too; in the head only `waiting` becomes `ready`.
  - *How it is written:* the file is read just before the writing, the new version is made from it in a temporary file, the
    note is read once more, and only when it is still the same does the new version take its place in one step. If it changed, all
    of this is done again. A note renamed or deleted meanwhile is not made anew; one that does not wait any more is left alone.
  - *Another program holds the file* (some let nobody replace a file they have open): the story goes on waiting, the other
    stories do not wait for it, and the text goes in at a later look. What was heard is remembered while the space is open
    (`story::Heard`), so the sound is not read again.
  - *A program that opened the note before the text came, and saves its older copy over it:* that copy still says that the
    story waits, so at the next look of the background work (within a minute when it is idle) the text goes in again,
    beside what he wrote there, **with the corrections he made to it in Скриня** (his word, 2026-12-30: «Повертай мою правку»;
    built the same day, `note::put_back`, below).
  - *In the window:* a story left open shows its text as soon as it is there (it went on saying «Розшифровую запис…», because the
    window kept what it had read before); a text that comes while he edits a story does not redraw it, so what he is typing stays.
- **His correction comes back, not the text first heard** (built 2026-12-30).
  - *What is remembered:* the note's body as Скриня saved it last (the text put in, or his edit in the window), and the body as it
    was while the story waited. It lies in `.skrynia/stories/text/<recording>.json`, so it outlives a restart. It is not in the
    journal, it is only for this, and the story itself is its note.
  - *When it is used:* only when the note on the disk says again that it waits, though its text was there. An edit in Скриня, or
    of the newest version in another program, is saved as before and nothing is put back.
  - *What comes back:* every line that was saved since the story waited, in its order, under the recording's link. The lines the
    note had while it waited are his own, and the copy decides about them, so they are not put in a second time. What he
    added in that copy stays, letter for letter. A text he took out in Скриня stays out.
  - *Mixed text:* a line of his own that he changed or moved in Скриня may be there twice, as the copy has it and as he left it. No line
    disappears.
  - *Whose text:* it goes by the recording, its size and the moment the story was told, so a renamed note finds its text,
    and a copy of the note or a later recording under the same name does not get another's. When he deletes a story with its
    recording, what is remembered of it is deleted at the next saving of any story.
  - *No model is needed*, and no sound: the text comes back also where neither is there any more.
  - *What it does not catch:* a program that opened the note after the text came and saves that older version. Its head says
    that the text is there, so the file looks like any edit of his, and it stands. The same for a correction made in
    another program and not in Скриня: it is not remembered.
- **Saving in the window does not wipe what another program wrote meanwhile** (his «Так, виправ», 2026-12-30; built the same day,
  `skrynia-slices::both`). One code for every text the window edits: a story, a typed note, the text of a dictation.
  - *What was wrong:* the window put the whole text of the field in place of the file. In a story that was between «Редагувати» and
    «Зберегти». A typed note and a dictation save themselves as he types, and a typed note was also written again when he
    only opened and left it.
  - *How it is now:* the window tells what text its editing started from (or was saved last). The file is read just before
    the writing. All of the window's text is saved as it is, and every line that came into the file since then is put at its
    place in it. The lines are compared with a ready library (`similar`). It is written in one step, only over the very text it was
    made from; if the file changed at that moment, all of this is done again.
  - *One line changed on both sides* is there twice, his from the window first. So is a line that he changed only in the
    other program while the window still shows the old one: from the file alone it cannot be told from an older copy, and what he sees in
    the window when he saves must not go. He takes out the extra one himself.
  - *A line taken out in the other program* comes back when the window still shows it and he changed something there. With nothing changed
    in the window the file is not written at all.
  - *An older copy without the text, saved while he edits the story:* the text comes back together with his edit (above).
  - *A note deleted in the other program* does not come back by itself; what he types after that is saved. A note he empties in the
    window is deleted only when nothing from outside is left in it.
  - *A file that is no longer in readable letters* (saved in an old encoding) is not written over; the window says that it was not saved.
  - *While he types*, the field does not change under his hands: what came from outside shows when the note is opened again.
  - *«Скасувати» after a slice is saved* had the same fault for the text below its head; now it puts back only the head, which is all
    that a save changes. Aliases of a label and a slice's new name are read and written in one go, with nothing open in between.
- **Voice notes go first** (his words: «нотатки легкі … нафіга користувачу чекати, поки пройде там ціле
  відео»). The background work runs the light steps before every heavy one: stories waiting for their text,
  then voice notes in the parse and speech queues. Audio files are queued at priority 5 (other files 10 for
  reading, 50 for speech), so a voice message imported after a video is read before it.
- **Heavy work waits for mains power** (decided 2026-12-12). Text on photos, faces, the speech of videos and
  video copies run only while the device is plugged in, unless «Працювати й від батареї» is ticked on the
  archive tab (kept in the archive's `meta` table as `work_on_battery`). Stories and voice notes always run,
  on battery too (his words: «голосовий буде працювати постійно»). Power is read from Windows
  (`GetSystemPowerStatus`) or Linux (`/sys/class/power_supply`); a computer with no battery counts as on
  mains.
- **Planned, not built.** Matching the story's words to the pictures themselves (CLIP text to image): the
  cards are built from dates, names, times and places only.

## What lives on the device (`skrynia-home`)

Built 2026-12-24 (see `decisions.md`, "The database, previews and models live on the device: how it is built").
**Everywhere else in this document `<data>/кеш`, `<data>/моделі`, `<data>/інструменти`, `<data>/skrynia.sqlite` and
`<data>/.skrynia/device` are the places inside one folder; in the window they are now in the app's local data folder:**

| What | Where |
|---|---|
| `skrynia.sqlite`, `кеш/` (`Core::store`) | `<device>/spaces/<space id>/` |
| `моделі/`, `інструменти/`, `.skrynia/device/` (`Core::tools()`) | `<device>/`, one set for all spaces |
| his files, the bin, label notes, slices, stories (`Core::data`) | the space's folder |

- `settle` finds or makes the place of a space and moves an older database; `locate` only looks. `Layout` says where
  things are; when the move is not possible now, `store` stays the space's folder and `stayed` says why.
- `place::move_rest` (app core) moves models, tools, previews and video copies in the background; `place::Keeper`
  keeps the space's journal ([journal.md](journal.md)); `.skrynia/saved/<device>.sqlite` only until the journal is whole.
- The command line (`skrynia-rs --data FOLDER`) follows a space that the window has moved. For an archive that the
  window never opened it keeps everything inside the folder, as before, so test archives stay in one place.

## The device check and the choice of models (`skrynia-device`)

Decided 2026-12-12 (see `decisions.md`, "Device check and the choice of models").

- `probe`: what the device has. Windows: the registry (processor name, display adapters with their own memory),
  `nvidia-smi` for NVIDIA cards (memory, driver, compute capability), `GlobalMemoryStatusEx`,
  `GetSystemPowerStatus`, `GetDiskFreeSpaceExW`; Linux: `/proc`, `/sys/class/drm`, `statvfs`,
  `/sys/class/power_supply`. All commands run hidden (no console window). A fingerprint of the hardware (not of
  free memory or disk) tells when to propose a new check.
- `bench`: a few seconds, on inputs bundled in the program: `assets/bench.onnx` (225 KB, a small convolution and
  matrix network made by `assets/make_bench.py`) and `assets/bench.jpg`. Matrix work on one and all threads,
  photo decoding, disk write (with flush) and read under the data folder, and the tiny model on the processor,
  CUDA and DirectML (feature `onnx`; each place in its own thread, median of several runs). Without ONNX Runtime
  the model part is skipped and the proposal says so. It can be stopped between steps.
- `profile`: the catalogue of models per job (Whisper tiny to large-v3-turbo, PP-OCR mobile and server, YuNet and
  SFace, the speaker model, multilingual-e5, language models by size) and `choose`, a pure function from the
  probe and the test to one `Pick` per job: model, precision, place, threads, settings and a reason in Ukrainian.
  `options` lists what the user can pick instead. Tests cover his desktop (GTX 1070 8 GB) and the Zenbook 14
  (no card of its own), measured and not.
- `state`: the per-device file `<data>/.skrynia/device/<machine>.json` with the last test, the proposal and the
  confirmed picks; `accept`, `choose`, `differs`, and `apply`, which sets the process-wide place plan.
- `skrynia-ocr::place`: the place plan (job → processor, CUDA, DirectML or as before, and threads) that every
  ONNX loader (`session_for`) reads: text, faces, speech, speakers. An explicit place uses that provider only
  and fails loudly.

What a confirmed pick changes now: where each model runs and with how many threads, the text detector's photo
size, how often and how many frames are taken from videos, and how often dictation drafts. The background work
reloads its models after «Прийняти» (queuing nothing while paused). The model size and precision are a proposal
for the setup step, which installs the model files; until then the installed files are used.

In the window: the «Пристрій» tab (`ui/device.js`). On the command line: `skrynia-rs --data … device`,
`device test`, `device accept [jobs]`, `device options JOB`, `device choose JOB N`.

## Later milestones (proposal)

The user's queue of 2026-12-12, after milestone 3, in the order that is easiest to build:

3. Graphs, fusion, events and series, and label suggestions spread through the graphs: built, see above.
4. Reading files: EXIF date and place, document text: built, see above.
5. Playback copies of MOV and other videos (ffmpeg); text on photos (OCR) with boxes: built, see above.
6. Faces and the same-person groups, and faces and text in video frames: built, see above.
6a. Speech to text with times, punctuation and paragraphs: built, see above.
6b. Speakers («Мовець 1», «Мовець 2»): built, see above.
6c. The dictation window's core (drafts while speaking, the accurate text after a pause): built, see above.
6d. His own words in what is said (a dictionary of them, a hint before reading, his spelling after): planned, see above.
7. The Tauri shell: a first window built, see above. Next: the rest of the current HTML pages, so the Python
   web server is no longer needed.
8. Learning from the user's statements; migrations move to Rust and the schema snapshot is retired.

All models and ffmpeg are fetched only in the explicit setup step.
