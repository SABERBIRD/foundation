# Two layers: what he said, and what the archive works out

The rule, where every kind of data stands today, and what is still to be separated. Checked against the code on
2026-12-25; the tests are in `rust/crates/skrynia-app-core/tests/layers.rs`.

## 1. The rule

The user, 2026-12-24: «автоматично може працювати, якщо навіть відповіді користувача нема, але якщо відповідь
користувача все-таки є, або він додасть її пізніше, то відповідь користувача повинна слугувати базою для автоматичних
дій… зберігаються автоматичні відповіді, дії, всякі там дані графіку, це все окремо, автоматичні і ручні. Але ручні дії,
вони являються базовим рівнем, а автоматичні надбудовою.» (The same as «His labels first», decisions.md, 2026-12-14, for
everything and not only for labels.)

1. **With no answer the archive works by itself.** Nothing waits for him.
2. **An answer is the base.** What the archive works out about the same thing gives way to it, and what is built on
   that thing (the month label of a date, groups, proposals) is built on his answer.
3. **It does not matter when he answers.** An answer given after the archive's work, or on another device, leads to the
   same picture as one given before it.
4. **The archive's work never changes an answer**, however often it runs. Only he does.
5. **The two are kept apart**: the archive's layer can be thrown away and made again, and nothing of his is lost.

**What this replaces.** Until 2026-12-14 the design said the opposite: his statements lay over the graphs as one more
weighed vote, which the graphs could outvote. What is left of that is one number, and it is the archive's own: how
far an answer about one file spreads to *other*, similar files (`suggest::learn_trust`). On the file he answered
about, his answer stands whatever that number is.

## 2. Where everything stands

"Apart" means that rule 5 holds: his word has a place where nothing automatic is written.

| What | His | The archive's | Apart? |
|---|---|---|---|
| Labels on files | `user_labels`: «так» / «точно ні» | the other rows of `file_labels`, `label_suggestions` | **yes** (schema 10) |
| His own labels, their aliases, his name for a shared label, links he drew | `labels` with a role of his, `label_aliases`, `personal_label_names`, `label_links` with source `user` | labels of the archive (`labels` with other roles), `label_links` with source `archive` | yes, row by row |
| Folders and names of files, the bin | the folder itself; `locations`, `trashed_at` | found missing from the folder: `trashed_at` too, told apart by `extra.gone` | **mixed**: one column says "he put it in the bin" and "it is not in the folder" |
| Date | `files.extra.date_user` | `extra.date_exif`, `extra.date_filename` and the rest of `extra` | **mixed**: one JSON; `taken_at` and `date_source` hold whichever of the two is in force |
| «Чутливе» of a file | `files.extra.sensitive_user` | found in the text | **mixed**: `files.sensitive` holds whichever is in force |
| «Лишити», "I chose another copy" | `files.extra.keep`, `extra.dedupe` | in old archives `extra.dedupe` was also written by the program that removed copies | **mixed** |
| What a label is: renamed, hidden, 18+, sensitive, its kind, «Так, проєкт» | `labels.properties`: `renamed`, `hidden`, `nsfw`, `sensitive`, `kind`, `sure` | `labels.properties`: `start`, `end`, `size`, `confidence`, `last_batch`, `learn`, `project_root`, and `kind` for a project | **mixed**: one JSON; a new name takes the place of the archive's |
| People: whose face it is | `faces` inside the properties of his row in `file_labels`; `meta.face_decisions` ("not this person", "two people") | `results` (faces found), `meta.face_groups` | **mixed**: his faces lie in the table the archive writes to |
| Memberships after a merge of an automatic label into another | he merged the labels, but did not look at each file | rows marked with source `user` and attribution `archive` | **mixed**: the archive's guess under his name |
| His «Так / Ні» to questions (different labels, not duplicates, keep them all, not a project, keep the label whole, files that belong together…) | `meta`: `labels_distinct`, `dismissed_events`, `dups_different`, `dups_keep_all`, `pair_answers`, `not_projects`, `label_checks_kept`, `label_checks_split_no`, `label_checks_answers`, `named_series:*`, `dismissed_finding:*` | `meta`: `fusion_*`, `label_checks`, `label_suggestion_reasons`, `clip_kinds` | separate rows of **one table**; nothing but the key says whose a row is |
| What duplicates learned from | the examples in `.skrynia/dups/learning.json` | the learned weights in the same file | **mixed**: one file |
| Record of decisions | `decisions` (with what was on the screen) | `decision_proposals` | yes |
| Notes, dictation, stories, slices, the text of a label | files in the space | nothing is written into them after they are made | yes |
| Text in pictures and speech, descriptions, looks, previews, copies found, groups | — | `results`, `embeddings`, `search`, the cache | yes, only the archive's |
| Settings of the device | files of the device; one row of `meta` (work on battery) | what the device check measured, in files of its own | yes |

**Outside the database it is already apart.** The journal ([journal.md](journal.md)) writes his words into the
space (`own`) and nothing the archive worked out, and the database can be made again from it. Two exceptions come from the
mixed rows above: memberships carried by a merge (`as: archive`) and `extra.dedupe` of old archives.

## 3. How it behaves

Checked by tests, each with the archive's whole work run before and after: files read again from the start, duplicates,
groups, label checks, suggestions.

| Checked | Result |
|---|---|
| With no answer: dates, months, «Чутливе», projects are found, nothing is written as his word, a second run gives the same | holds |
| Labels, dates, «Чутливе», named faces: the same picture whether he answered before or after the work | holds |
| Nothing he said changes after two more runs | holds |
| His date is in force at once, the month follows it, the archive's own date is kept and comes back when he takes his away | holds |
| Proposals start from his labels, also ones put on later; files he answered about are not asked about again | holds |
| «Це просто папка» | **was lost**: the answer was stored, but nothing read it, and the project came back with the next reading of its files. Fixed, also when the answer comes from another device |
| A named face, when the same label is then put on the file by hand, taken off and brought back, or told in a story | **was lost**: the row was written over. Fixed |
| Named faces when their label is merged into another | **were lost**. Fixed for both ways to merge |
| «Це не подія» about the very same files | could be **outvoted** after many «Ні». Fixed: about those files his word stands |
| The period of a label made from its files | **ignored his dates** when others were there. Fixed |

The second and third of the lost answers come from the storage: his faces lie inside a row that other code writes.

Not checked: his real archive, and real recognition models (the tests give made-up faces and looks).

## 4. Plan: the rest of his words into places of their own

**Proposed 2026-12-25, waits for his yes.** Nothing changes in how he works or in what he sees. As with schema 10, his
archive changes only through «Оновити архів», after a full copy of its database.

The way is the one that already works for labels: a table only he writes, and what pages read (`taken_at`, `sensitive`,
the name of a label) becomes a copy which the database itself keeps equal to "his, or else the archive's".

1. **People.** `user_faces`: a file, a box, a label, «так» or «не ця людина»; and pairs "two different people". First,
   because this is where answers were lost.
2. **Facts of a file.** `user_facts`: date, «Чутливе», «лишити», the copy he chose. The archive's own values
   (`date_exif`…) stay in `extra`. "Not in the folder" leaves `trashed_at` for a column of its own.
3. **Facts of a label.** `user_label_facts`: name, hidden, 18+, sensitive, kind, «так, проєкт». The archive keeps its name of
   a label beside his, so taking his away brings it back.
4. **Answers.** `user_answers`: what was asked, about what, the answer, when; one row an answer in place of lists in
   `meta`. The examples for duplicates go there too, and the learned weights go to the device, since they can be learned again.
5. **Merges.** Files that an automatic label brings into his label stay the archive's guesses there, until he says «так».
   What he sees stays as it is now: they are in the label.
6. **The proof.** A test throws away every table of the archive's layer, runs the work again and compares: the same picture,
   and nothing of his gone. From then on a new kind of data cannot be mixed in unnoticed.

The journal's format does not change: it already names each of these things by itself (`fact`, `label`, `mark`, `answer`,
`example`). Each step is a separate change that leaves the program working.
