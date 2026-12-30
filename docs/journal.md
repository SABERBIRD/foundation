# The journal of changes

How a space remembers every change in its files and in what the user entered, so that any of his devices can put
the whole picture together again and the changes of two devices merge with nothing lost.

- Decided by the user: 2026-12-11 ([spaces-and-devices.md](spaces-and-devices.md) 1.14), 2026-12-15 (1.25),
  2026-12-16 (an author on every entry), 2026-12-19 (1.27, versions are history), and 2026-12-24: «Давай журнал,
  але в ньому ж повинні бути не тільки мітки… а ще й інші дані, бо змінюватись будуть не тільки мітки, а й самі
  файли». What those decisions left open is settled here as defaults; each says so.
- Built in the crate `skrynia-changes`. **Not here:** carrying journals or files between devices. The core opens no
  network connection; whatever copies the space's folder copies the journals, later our own connector.

## 1. The idea in one page

- The journal is **the lasting data of the space**; the SQLite database on a device is a cache that can be made
  again from the journals and the files.
- Each device writes **only its own files**, and only at their end. No file is ever changed by two devices, so any
  sync tool can copy them and never meets a conflict.
- An entry says **what became of one thing**: a file's place, a label, a label on a file, an answer. It says who
  did it (user and device) and when. A file's bytes are never in the journal, only its hash.
- Reading all entries of all devices in any order gives the same picture on every device.
- **Nothing has to remember to write to the journal.** The core compares what the database says with what the
  journal already says and writes the difference, in the same transaction as the change. A new button of a later
  version is journaled without a line of code of its own.

## 2. What others do, and what was chosen

Checked 2026-12-24.

| Question | What is known | Chosen |
|---|---|---|
| One shared file or one per device | Sync tools make conflict copies of a file two devices changed. Projects that sync through a plain folder give each device its own append-only files cut into parts, and remember how far each was read. | Own files per device, cut into parts of about 1 MB. A finished part never changes again. |
| Ready engine for merging | Ready libraries exist for merging documents that are typed in together. They bring their own binary file that nobody can read by eye, keep the whole document in memory, and solve a harder question (letters typed into one text at once) than ours. | No engine: three small, well studied rules (section 5). The files are plain text, one entry a line, so they stay readable without Скриня. |
| "Newer" without clocks | A counter that goes one past the largest number seen (Lamport 1978) never puts an effect before its cause, whatever the clocks say. | The counter; the clock's time is kept for showing only. |
| Delete against edit | "Observed remove" sets (Bieniusa and others, 2012): a delete names what its device had seen; anything it had not seen survives. Deleted things leave no growing pile behind. | The same rule for every kind of thing. |
| Rename against edit | Files that have a lasting id of their own, apart from path and content, survive a rename on one device and an edit on another as one file. | An id per file place. |
| Finding what changed | Writing journal calls by hand at every change is forgotten sooner or later; the usual cure is to have the database mark what a transaction touched, and to keep the entries in the same transaction until they are written out. | Triggers mark, the end of the transaction compares and writes. |
| Two programs shortening one log at once | Safe only when nothing is ever overwritten. | No shortening for now: the journal of a large archive is read in seconds (section 8). |

## 3. The files

```
.skrynia/journal/<device>/files/000001.jsonl    what the space holds: files, their places, the emoji
.skrynia/journal/<device>/own/000001.jsonl      what this user entered: labels, answers, people, dates
```

- `<device>` is the computer's name and eight characters of the writer's id, for example `DESKTOP-1f3c9a2e`.
- **Two parts, because they go to different people.** When a space is one day shared with others, only `files`
  goes to them. `own` holds labels, label notes, names of people and answers, which never go to other people by
  themselves (2026-12-12, 2026-12-15); it goes only to the same user's devices. Sharing a label writes a new, clean
  entry into `files`. Nothing in `files` hints at what is in `own`.
- The first line of each part of a journal is its header; each other line is one entry. Every line is JSON.

```json
{"skrynia":"journal","v":1,"lane":"own","writer":"1f3c9a2e-…","user":"7b20…","name":"DESKTOP","part":1,"after":0,"x":"5e0c…"}
{"n":1,"c":1,"t":"2026-12-24T17:20:11+02:00","by":"7b20…","on":"label","id":"5b0e…","set":{"name":"Море","role":"tag"},"x":"91ab…"}
{"n":2,"c":2,"t":"2026-12-24T17:20:11+02:00","by":"7b20…","on":"mark","ids":["5b0e…|a3f1…","5b0e…|77c0…"],"set":{"yes":true},"x":"0c4d…"}
{"n":3,"c":9,"t":"2026-12-24T17:31:02+02:00","by":"7b20…","seen":{"c81d…":41},"on":"mark","id":"5b0e…|77c0…","del":true,"x":"b7e2…"}
```

| Field | Meaning |
|---|---|
| `n` | The number of the entry in this device's part of the journal: 1, 2, 3… with no gaps. |
| `c` | The order number: one more than the largest number this device had seen anywhere in the space. |
| `t` | The device's clock, for showing. It decides nothing. |
| `by` | The user who made the change; `null` when nobody did it in Скриня (the file was changed in the folder by hand or by another program). The device is the journal's owner. |
| `seen` | How far this device had read the others' journals, written only when it grew. |
| `on`, `id` / `ids` | The kind of thing and which one (or several that changed the same way). |
| `set` | The fields that changed and their new values; `null` takes a field away. |
| `del` | The thing is gone. (A label merged into another is not gone: its field `into` names the other.) |
| `x` | The start of the SHA-256 of the previous line's `x` and this line. |

- `auto: true` marks what Скриня did by itself: to join two journals, to take his words along with a file that was
  changed by hand, or to empty the trash. With `by: null` nobody asked for it at that moment. In `seen` devices are named by the eight characters of their folder's name.
- The header's `from` is the `x` of the last entry of the part before, so parts are chained too; the first entry of a
  journal follows its writer's id.
- The chain of `x` shows a line that is cut off, damaged, missing or changed. It is also the place where a
  signature goes later: signing the last `x` signs everything before it, with no change to the format.
- **A user is an id today and a key later.** The decision of 2026-12-16 is that a user is a key on the device. The id
  is made now; the key is bound to it when there is something to check with it, on the step that connects two
  devices. The entries written before then stay his.
- A device that opens a private space where one user has written takes that user: a private space is one person's.

**Versions of Скриня (1.11).** A kind or a field that a version does not know is kept in its database and never
written back changed (journals of others are never written to). A journal with a larger `v` is not read past; its
device's changes wait until Скриня here is updated.

## 4. What is written down

`files`:

| `on` | One of them is | Fields |
|---|---|---|
| `item` | a file in the space, by its lasting id | `path` in the space, `file` (SHA-256 of the content), `size`, `was` (the content before an edit), `as` (`copy`, `link` for Скриня's own link, or `loose` for a note or a recording, which is not in the archive), `batch`, `added`, `bin` (when it went to the bin), `lies` (where it lies in the bin), `gone` (when it was found missing from the folder, or erased from the bin) |
| `space` | the space | the emoji |

`own`:

| `on` | One of them is | Fields |
|---|---|---|
| `label` | a label of his, or one he said something about | name, role, parent, each property by itself (kind, 18+, hidden, part of…), each alias by itself, his own name for a shared label |
| `mark` | a label on a file | `yes` (так / точно ні), how he said it, the faces it is about |
| `link` | a link he drew between two labels | strength |
| `fact` | what he said about a file | his date, «Чутливе», «лишити» |
| `origin` | where a file was added from | folder, times, the batch |
| `batch` | one adding of files (its folder's path tells about him, so it is here) | what, from which folder, when |
| `answer` | one answer of his «Так / Ні»: `<which question>/<about what>` (these are different labels, not an event, not duplicates, keep them all, this face is not that person, not a project, the label fits, the name of a series…) | the answer |
| `adopted` | an event he took as his label | yes |
| `example` | one pair of files he answered about, which duplicates are learned from | the pair, its signs, the answer |
| `journal` | the journal itself | `whole`: everything of the archive is written down (section 7) |
| `decision` | one decision with what was on the screen, which the archive learns from | the whole record |
| `act` | one line of the «Журнал» page | the whole record |
| `doc` | a small file of the service folder: a label's note, a slice, a story's answers | each field of its head and the text, each by itself |

- **By hand is the base, automatic is built on it** (the user, 2026-12-24: «ручні дії, вони являються базовим рівнем,
  а автоматичні надбудовою»; the same as decisions.md, "His labels first"; [layers.md](layers.md)). The journal holds what people did, and
  nothing the archive worked out. So a database made again, or two journals merged, get his answers first; the
  automatic results are then worked out over them. They work with no answer at all, and are worked out again
  when an answer comes later, from this device or another.
- **Labels the archive makes by itself** (camera, colour, year, proposals) are not written down; every device works
  them out again. A label of this sort is written once he says something about it.
- **Not written down:** what is read from files again (text, faces, descriptions, previews), the settings of a device
  (models, theme, battery, «Ховати 18+», which is on by default), how often a label was opened.
- `Нотатки`, `Диктування` and `Розповіді` are ordinary files of the space and are `item`s too.

### The trash empties itself

Since 2026-12-25 (decisions.md, "The trash empties itself"). An erased file's `item` gets `gone`, and `bin` and `lies` are
taken off it, in one entry with `by: null` and `auto: true`. So a deletion of his and an erase by Скриня are never mixed up: the first has
him as its author and says `bin`, the second has no author. What he said of the file stays, as for a missing one.
On another device the entry erases nothing; a file that leaves its `.trash` (some program copied the folder) is
noticed there by its own look, and the setting is each device's own.

### Changes made outside Скриня

The folder is the source of truth (1.1), so Скриня now looks at it: when the space opens, when he comes back to the
window, and every few minutes while it is open. It walks the names, sizes and times, and reads only what
changed. *(Until now nothing noticed such changes: a file renamed by hand turned into a broken picture.)*

| Found in the folder | What Скриня does |
|---|---|
| the same content under another name or in another folder | the file is renamed or moved in Скриня too; its labels stay |
| other content under the same name | the new content takes the place; **his labels, date and answers go along** (default, open in 2.2 (2)); the hash of the old content stays in the journal |
| a file that was not there | it is added, with no author: nobody brought it through Скриня (2026-12-16) |
| a file is missing | it leaves the pages; **its labels are kept with no time limit** (default, open in 2.2 (1); a few bytes each), and all of it comes back when the same content comes back |

- A file is called missing only when its folder can be read and it is still missing a few seconds later. When the
  folder of the originals is not there, or is suddenly empty (a disk that is not connected), nothing is concluded.
- A file still being written (changed in the last seconds) waits for the next look, and a missing file of the same size
  waits with it: it may be the same one, moved.
- A folder that takes long to walk is looked at less often (at most a fiftieth of the time).
- Скриня changes nothing in the folder because of a look. A missing file is never brought back by Скриня (2.2 (4)).
- With one device there is nothing to ask about a missing file. The question of 2.2 (4), "only here or everywhere",
  belongs to the step that carries files between devices, and so does a guard there against passing on a mass
  disappearance. How that guard should work: [decisions.md](decisions.md), "A brake on mass changes" (2026-12-30, planned).

## 5. How two journals become one picture

1. **Fields.** Each field of each thing holds the value with the largest `c`; of two equal ones, the one from the
   device with the larger id. So different fields changed on two devices both stay, and the same field takes the
   newer value. The older value stays in the journal with its author.
2. **Gone.** A thing is gone when a `del` covers everything said about it: the entries its own device had written and
   those it had `seen`. One entry it had not seen is enough for the thing to come back whole. This is "an edit beats
   a delete" (1.14) and "labels merge": a label put on a file on one device survives its removal on another that did
   not know of it.
3. **Merged labels.** A label merged into another passes on what is still said about it: a file that got the old label
   on a second device, apart from the merge, has the label it was merged into, and so do its other words (aliases).
   A merge taken back gives them all up again. Labels merged both ways on two devices leave the one with the smaller
   id. When "part of" said on two devices goes round in a circle, the oldest word in the circle gives way.

Nothing here depends on the order in which journals arrive, nor on how often the same one is read.

- **The same label typed on two devices.** One word typed twice on one device is one label, so it is one on two
  devices as well: the label written first stays, the other goes `into` it. This happens only for his own labels of
  the same name and place; labels of different names are never joined without him. When the same name came from
  renaming two different labels, both stay, the later one as «Назва (2)», and joining them is offered like any two
  labels.
- **Labels the archive made** have another id on each device. The id in the journal wins; the device's own copy takes
  that id.
- **Two edits of one file.** The `file` field takes the newer content; the older hash stays in the journal. Bringing
  the older bytes back with one click needs a keeper that has them, on the step that carries files.
- *Open, to ask him when two devices really work:* for two edits made apart, "larger `c`" can be the one made earlier
  by the clock. Both numbers are in every entry, so the rule can become finer with no change of format.

**What merging does on this device.** The database takes the new labels, answers, people and dates at once;
then all labels and answers are compared with the journal once more, and whatever still differs is brought to it. The
folder is not touched: a file renamed elsewhere keeps its place here until its bytes are carried. A file the journal
knows and this device does not have waits with its labels, and is shown when it appears in the folder. A folder that
is behind the journal (it was copied before the last changes were carried) is taken as it is: a file lying where it
lay before, or not yet in the bin, says nothing new and undoes nobody's change.

## 6. The database

- In the space's database on the device, beside the archive's own schema and without changing it: `log_own` (every line this device
  wrote), `log_state` (each thing: for each field the last value of every device that wrote it, and what its
  deletions had seen), `log_into` (labels that went into others), `log_lanes` (whose journals, how far read),
  `log_items` (the places of files as this device has them), `log_disk` (sizes and times the last look saw),
  `log_rows`, `log_meta`.
- **Writing.** Triggers of the writing connection note which things a transaction touched. Before it commits,
  each is compared with `log_state`; the difference becomes entries, in the same transaction. So a change
  and its entry are saved together or not at all. The lines go to the files a moment later on a thread of their own:
  the window never waits for them. When Скриня starts, lines that did not get into the files are added.
- **Batches** are numbered by the clock's milliseconds from now on, so two devices never give one number to two
  batches.
- **A check at every start** compares everything with the journal in the background, so a change made by the command
  line or an older version gets in too.
- **A database made again.** A folder with journals and no database on the device (another computer, Windows
  installed anew, a backup) gets one from the journals: labels, answers, people and dates are there at once; the
  background work reads the files again. The path and size of a file are enough to recognise it; other files are
  recognised by their content.
- **Own journal and database that disagree.**
  - The file is behind the database (a crash, a restored folder): the missing lines are added.
  - The file is ahead (the device's data restored from a backup): its entries are read like another device's.
  - Both went on apart (a copy of the whole computer): this device goes on under a new writer id, its
    unwritten entries go with it.

## 7. Moving an existing archive

1. It happens by itself in the background after the update; he can work meanwhile. Everything in the database that the
   journal does not have yet is written in small steps, so stopping at any point only means going on at the next
   start.
2. At the end an entry says that the journal is whole. Then Скриня reads the journal back **from the files**, puts the
   picture together from them alone and compares it with the database.
3. Only when they are the same does the copy of his labels made on 2026-12-24 (`.skrynia/saved/`) go: the journal
   replaces it. If they are not, the copy stays and keeps following his changes, and the check runs again at the next
   start.
- Until step 2 is done, a database is made again from that copy, not from an unfinished journal.

## 8. Size and speed

Measured by the test `large_archive` in `rust/crates/skrynia-app-core/tests/changes.rs`:

| 100 000 files, each with a label (2026-12-25, 4 cores, an SSD) | |
|---|---|
| The whole archive written down the first time and put into the files | 5 s |
| The check at a start when nothing is new | 5 s |
| Everything read back from the files and compared | 3 s |
| A database made again from the journal | 6 s |
| The journal's files | 45 MB |

All of it runs in the background except making the database again from the journal, which happens once on a computer
new to the space.

## 9. Checks

In `rust/crates/skrynia-app-core/tests/changes.rs`, comparing the tables themselves and not the journal's own view:

- Every entry of section 4 made through the real actions of the window, then the database made again from the
  journal and compared.
- Two devices change the same space apart, exchange journals in both orders and end with the same picture; after that
  neither writes anything more.
- Random changes on three devices with random exchanges: the same picture everywhere.
- Cut off at any point, a damaged last line, a missing part, a restored older database, a copied computer.
