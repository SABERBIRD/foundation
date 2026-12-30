# Two layers: what he said, and what the archive works out

The rule, where every kind of data stands, and how it is kept so. Everything he says is stored apart since schema 11
(2026-12-25, after his «Так» to the plan in section 4). The tests are in `rust/crates/skrynia-app-core/tests/layers.rs`.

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

Point 4 is part of the base rule of the whole program, "Скриня сама не змінює даних користувача" ([architecture.md](architecture.md)).

**What this replaces.** Until 2026-12-14 the design said the opposite: his statements lay over the graphs as one more
weighed vote, which the graphs could outvote. What is left of that is one number, and it is the archive's own: how
far an answer about one file spreads to *other*, similar files (`suggest::learn_trust`). On the file he answered
about, his answer stands whatever that number is.

## 2. Where everything stands

"Apart" means that rule 5 holds: his word has a place where nothing automatic is written.

| What | His | The archive's |
|---|---|---|
| Labels on files | `user_labels`: «так» / «точно ні», and what he said it with | the other rows of `file_labels`, `label_suggestions` |
| People: whose face it is | `user_faces`: a face, a label, a file; "not this person" and "two people" are answers (`face_decisions`) | `results` (faces found), `meta.face_groups` |
| Date, «Чутливе», «лишити», "I chose another copy" | `user_facts` | `files.extra`: `date_exif`, `date_filename` and the rest; «Чутливе» found in the text |
| What a label is: its name, hidden, 18+, sensitive, kind, «Так, проєкт» | `user_label_facts` | `labels.properties` (`start`, `end`, `size`, `confidence`, `learn`…); its own name and kind of a label he named otherwise wait in `label_guesses` |
| His own labels, their aliases, his name for a shared label, links he drew | `labels` with a role of his, `label_aliases`, `personal_label_names`, `label_links` with source `user` | labels of the archive (`labels` with other roles), `label_links` with source `archive`: told apart row by row |
| The bin | `trashed_at`, `trash_from`: he put it there, when, and from where | — |
| Not in the folder any more | — | `gone_at`, `became`: when it was found missing or erased, and what took its place |
| Memberships after a merge of an automatic label into another | that he merged the labels: `user_carried` with `who='archive'` | the files are the archive's guess in his label until he says «так» |
| Marks of old archives of which nobody knows who made them | `user_carried` with `who='historical'` | — |
| His answers to questions (different labels, not duplicates, keep them all, not a project, files that belong together…) | `user_answers`: one row an answer, with when he gave it | `meta`: `fusion_*`, `label_checks`, `label_suggestion_reasons`, `clip_kinds` |
| What duplicates learned from | `user_answers` (`dups_example`) | the learned weights, `meta.dups_weights` |
| Record of decisions | `decisions` (with what was on the screen) | `decision_proposals` |
| Notes, dictation, stories, slices, the text of a label | files in the space | nothing is written into them after they are made |
| The last text of a story, for when an older copy is saved over it (`.skrynia/stories/text`) | his corrections, as he saved them | the text as it was heard, until he edits it |
| Text in pictures and speech, descriptions, looks, previews, copies found, groups | — | `results`, `embeddings`, `search`, the cache |
| Settings of the device | files of the device; rows of `meta` (work on battery, the bin) | what the device check measured, in files of its own |

What is written once when a file is added (where it came from, its size and type, whose space it was added to) is neither: it is
a record of what happened, and nothing works it out again.

**What pages read is a copy.** A date, «Чутливе», a label's name or a label on a file is read from one place, as before:
`files.taken_at`, `files.sensitive`, `labels`, `file_labels`. There lies "his, or else the archive's", and the database
itself holds it so (the triggers of `rust/schema/v11.sql`): when anything writes over his word, the word is put back, and
what was written is kept as the archive's own. When he takes his word away, the archive's is there again.

**Rules for whoever writes the code**
- His word is written only through `skrynia_store::said` and `skrynia_store::answers` (and `labels::assign` for a label on a
  file), and only when a person did it, or the journal brings it from another device.
- What the archive works out never goes into a `user_…` table, and a new kind of his data never goes into `extra`,
  `properties` or `meta`.
- A new kind of data of either layer is added to the test of section 3 that throws the archive's layer away.

**Outside the database** the journal ([journal.md](journal.md)) writes his words into the space (`own`) and nothing the
archive worked out, and the database can be made again from it. A membership carried by a merge is there marked as the
archive's (`as: archive`).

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

The second and third of the lost answers came from the storage: his faces lay inside a row that other code writes. Since
schema 11 they cannot.

**The proof of rule 5** (`all_the_archive_worked_out_can_be_thrown_away`): he says one of each thing he can say; then every
table and column of the archive's layer is emptied, the labels it made of which he said nothing are deleted, and names are
written over. His words are whole and in force at once, and after the archive's work the picture is the same to the row. On its
first run it found a fault nobody had seen: a project he had given another name came back under its old name as a second
label. Fixed: the archive finds a label it made by what it made it for, whatever he calls it now.

Not checked: his real archive, and real recognition models (the tests give made-up faces and looks).

## 4. The rest of his words in places of their own (schema 11)

**Built 2026-12-25**, after his «Так» to «Рознести решту?». Nothing changes in how he works or in what he sees. As with schema
10, his archive changes only through «Оновити архів», after a full copy of its database.

The way is the one that already worked for labels: a table only he writes, and what pages read becomes a copy.

1. **People**: `user_faces`. "Not this person" and "two people" went to the answers, where each is a row of its own.
2. **Facts of a file**: `user_facts`. "Not in the folder" left `trashed_at` for `gone_at`: a file that went missing is
   never counted, sized or erased as one he put in the bin.
3. **Facts of a label**: `user_label_facts`, with the archive's own under them in `label_guesses`.
4. **Answers**: `user_answers` in place of lists in `meta`, and the examples for duplicates in place of
   `.skrynia/dups/learning.json`. That file is read once and left where it is. The learned weights are learned again.
5. **Merges**: `user_carried`. What he sees stays as it was: the files are in the label.
6. **The proof**: section 3.

**What the update does with an archive.** Every word goes to its new place with its time; nothing is thrown away.
- The days a file has been in the bin go on: `trashed_at` is not touched. A file that had been found missing got one time for
  both columns, and that is how it is told apart: it leaves the bin. One that was erased from the bin keeps both times.
- What the archive had called a label before he renamed it is not known any more; it is known again when the archive names
  the label the next time.
- Long lists of answers used to forget their oldest (the 501st «Це не подія», the 2001st pair of different labels). The
  journal has them all, and they come back once.
- Taking back a merge made before the update works as before.

**Checked** on an archive made by the version before, with a bit of everything he can do: after the update the journal finds
nothing new to say, the picture made from the journal is the same, the bin and its dates are the same. Not checked: his
real archive.

The journal's format did not change: it already named each of these things by itself (`fact`, `label`, `mark`, `answer`,
`example`).
