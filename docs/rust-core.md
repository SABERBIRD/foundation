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
| `skrynia-read` | Readers: EXIF, documents, text. | Later |
| `skrynia-graphs` | The graphs and their fusion, events, series. | Later |
| `skrynia-learn` | Learning from the user's statements (today scikit-learn). | Later |
| `skrynia-models` | Models through ONNX (`ort`): CLIP and others. | Later |
| `skrynia-ocr` | Text on photos and scans with the position of every line and word, so it can be selected and copied (see below). | Later |
| `skrynia-app` | The Tauri shell and the HTML interface. Talks only to the crates above. | Later |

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

- **The Python code owns the schema until the Rust core can migrate.** The Rust core opens only a database at
  the schema version it knows (8 today) and refuses any other version, so it never upgrades or downgrades an
  archive behind the user's back. An older archive is migrated by Python as before (`migrate-labels`).
- **The schema snapshot.** `rust/schema/v8.sql` is the exact schema that the Python code creates for a new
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

## Videos that open: MOV and others (partly built)

The user's requirement of 2026-12-12: .mov files must open in Скриня. No own decoder is written; the web view
plays what it can and a playback copy covers the rest.

- **Probe (built, `skrynia-import::media`).** Reading the container's atoms, without decoding, gives the codec
  of each track. H.264 video with AAC sound (most camera and older phone MOV files) plays in the web view when
  served as `video/mp4`; today the Python app sends MOV as `video/quicktime`, which Chromium does not play.
- **Playback copy (later).** HEVC (iPhone), ProRes and other codecs the web view cannot play get an H.264 copy
  in the preview cache, made by a low-priority background job after import. Where only the container is the
  problem, the copy is a remux to MP4 without re-encoding, which is fast and loses nothing. The original file is
  never changed; the copy can be rebuilt and is not backed up.
- **Tool.** ffmpeg, shipped with Скриня and fetched only in the explicit setup step, never during normal work.
- **Room in import.** Import needs nothing new: the reader queues a `playback` job for a video whose probe says
  it needs a copy, through the same task queue and writer as everything else.

## Text on photos and documents (planned)

The user's wish of 2026-12-12: like Google Lens, open a photo or a scan and every piece of text on it is
highlighted, so he can select it and copy it. Not built yet; this is where it fits.

- **Model.** A text detector and recogniser through ONNX (`ort`), run on the device, for the scripts in his
  archive: Ukrainian, Russian and English first, others later. It returns each line and word with its box on
  the image and a confidence. The model is fetched only in the explicit setup step, like every other model.
- **When it runs.** As a background job in the task queue, after import and reading, for images and for PDFs
  without a text layer. It goes through the same writer as everything else, so it never holds up the
  interface. The queue already takes any job kind, so import needs nothing new: the reader queues an `ocr`
  job when it sees an image or a scan.
- **What is kept.** One result per file and model in `results` (step `ocr`): the text and, for each line and
  word, its box in image coordinates and its confidence. Like other derived data it can be rebuilt and is not
  backed up.
- **What it gives.** The interface draws selectable text over the photo from the boxes. Search finds photos and
  scans by the words on them. The sensitive-text check (keys, passwords, 2FA codes) also runs on this text, so
  screenshots of codes become «Чутливе» and are never passed to other models.

## Later milestones (proposal)

2. Import and duplicates: built, see above.
3. Graphs, fusion, events and series (`graphs.py`, `fusion.py`, `events.py`, `series.py`) with their tests and
   the synthetic benchmarks.
4. CLIP through ONNX; then the other models, text recognition (OCR) among them.
5. Learning from the user's statements.
6. The Tauri shell with the current HTML pages; the Python web server is then no longer needed.
7. Migrations move to Rust; the schema snapshot is retired.
