# Plan: many graphs judge the data, then key labels are placed

> **His answers are the base, not a layer over the graphs (2026-12-14, repeated by him 2026-12-24)**: [layers.md](layers.md).
> The places below that said the opposite are corrected and marked.

Status: **draft, 2026-12-11, written for the agent that will implement it. Every stage starts only after the
user's explicit "yes" to that stage.** Written from `docs/decisions.md` (especially "Answers to the documentation
review (2026-12-09 evening)" and every entry after it), `docs/fusion-graph.md`, the code at commit `d15cd14`, and the
user's worked example "a body camera and a café" (decisions.md).

## 0. Before anything

Read, in this order: `HANDOFF.md` → «START HERE» (including the list "Code ≠ decisions"); `docs/decisions.md` from
"Answers to the documentation review" to the end; `docs/fusion-graph.md`; this plan. Older entries marked
"Superseded" are history.

How to work with the user (from HANDOFF, binding):
- **Research → discussion → code.** Each stage below begins with a short written proposal to the user (in
  Ukrainian, plain and complete, with his own examples); code only after his yes. Never "just try" weights.
- **No hand-set threshold without a stated reason.** Every number either is learned from his archive, or is a
  stated choice with its reason written next to it (like `Picture.unseen`) and listed in the stage report.
- **Every decision of his goes into `docs/decisions.md` at once** (English). Reports to him in Ukrainian.
- **No graph is absolute**: no vote is ±1 (−0.99 … +0.99). **What he said is**: «так» or «точно ні», the base the
  graphs start from *(2026-12-14; before: "his statements weigh most but are weighed too")*;
  algorithms never act in his name; merge / split of labels only as questions (2–3 per session).
- After each pushed change give him the update command from HANDOFF with the full SHA, and say whether
  `process --all --queue-only` is needed.
- Tests before every push: `python -m unittest tests.test_core tests.test_clip tests.test_vision tests.test_labels
  tests.test_patches tests.test_fusion tests.test_folders`; fusion changes also `python -m tests.bench_fusion`.
- Hardware: his PC has a GTX 1070 (8 GB); archive ~5000 files now, must stay roughly linear to 100 000.

## 1. The target picture (what exists at the end)

```
what he said: labels, dates, people, answers                     the base; kept apart, may be empty
   ↓ comes before anything the archive finds
facts (3 tiers: metadata · computed without AI · AI)            facts.py
   → graphs: each says a LEVEL for a pair of files, or "don't know"  graphs.py
   → questions, each with its own learned weights:                    fusion.py
        "one outing" (exists) · "the same thing" · "a series"
   → groups without chains, stable ids                               fusion.groups + new matching
   → labels: one kind of label; the archive proposes (low weight),
     the user says yes / no (this goes into the base), every answer
     moves the same label on neighbouring files                       new labels core
   → links between labels: strength + optional direction              new table
   → display: a few wide slices, main labels on the card              tree.py → slices
```

Principles the code must keep:
1. A graph returns a level, never a verdict; "don't know" is no vote; the weight of a level is learned on this
   archive (Fellegi–Sunter, EM as in `fusion.learn`).
2. Graphs that copy each other vote once (families). Every new graph is checked for correlation with the
   existing ones on the bench and on his archive before it is turned on.
3. A question decides which graphs take part: the calendar graphs vote only in "series"; time weighs a lot in
   "one outing" and almost nothing in "the same thing".
4. Time is one vote among many — never a first cut (the body camera has no pauses).
5. The user's statements are the base under the graphs: kept apart, never changed or outvoted by them, and read by
   them as given. With none the graphs work alone; one added later is their base from then on. *(2026-12-14 and
   2026-12-24; before: "a layer over the graphs, not absolute".)* The trust learned per area (Dawid–Skene) only says how
   far an answer spreads to other files.

## 2. Stages

Each stage: goal · what to change · tests and measures · what to show the user · stop point.

### Stage 1 — stop losing his decisions; record them with context

Goal: the running mechanism stops damaging his labels, and from now on every decision of his is data.
1. Remove the fallback to `events.regroup` in `process.finish`. If `regroup_fused` fails: write the error to the
   journal and to the worker's visible status, leave «Події» as they are. The worker's `finish(con, lambda *_:
   None)` must not swallow it. (Keep the old module only until stage 3 retires it.)
2. His "no" survives: in `events._sync` an existing event whose files he all removed is still matched (by the
   files he removed — they are its history), not skipped; `drop_empty_events` keeps his sign −1 rows (a label
   with only "no" rows is a tombstone: not shown, never rebuilt for the same group). His "no" covers all versions
   of a picture (`events._versions`).
3. Stop writing the `part_of` parent as `source='user'` (`web.py`, mark). The parent becomes the archive's derived
   knowledge (until stage 2 gives it a proper source, write it with `source='model', model='derived'`).
4. Decision log: a table `decisions` (append-only): who, when, action (set, confirm, reject, remove, merge,
   split, rename, link, direction), targets (files, labels), whether it answered a proposal, the archive's
   confidence before the answer, a snapshot of the graphs' votes for the files concerned (for a file–label
   answer: the label's score on that file and the top contributions; for an event answer: `fusion.explain` of
   the file against the event), model versions (fusion weights version, CLIP model name), and the proposals
   shown in that session and left unanswered. The proposal's row is no longer the only place its confidence
   lives.
Tests: an emptied event is not refilled after a regroup; his "no" survives a regroup and covers the versions;
the fallback cannot run; every mark / unmark / merge / rename writes a `decisions` row with context.
Show him: on his archive, before / after on the events he emptied (he named examples: removed 20 → 20 came).
Stop: his yes before stage 2.

### Stage 2 — one kind of label, links, sources (schema migration)

The pre-stage-6 correction moves all live writes to the UUID tables in schema 8. Migration verifies
the previous projections before removing their backing tables. Integer identifiers remain readable for
historical links. The previous review and its thirteen corrections are documented in [HANDOFF](../HANDOFF.md#code-review-corrections-before-stage-6).

Goal: the data model of the decisions. **Irreversible step: make a dated copy of `archive.db` first and keep it;
ask him before migrating his archive.**
1. `labels`: global id (UUID), name, author, level **shared / own** (default for a new label is open — ask him;
   proposed: shared in a shared space, own in the personal one), properties `sensitive`, `nsfw`, created / updated.
   No `type` for user labels; service labels (Метадані, Невпевнено, Чутливе) stay as service.
2. `label_links`: from, to, strength, direction (none / from→to), source (archive / user), confirmed, updated.
   Migrated from `parent_id` (facets, sub-events) and `extra.part_of` (his sub-labels, direction child → parent,
   source user). `tree.py` reads only links + sizes + his use.
3. `file_labels`: + user id; `source` ∈ set / confirmed / proposal / derived / service; `value` −0.99 … +0.99
   instead of `sign` + `solid` (his × = a negative statement; since schema 10 his «так» / «точно ні» are kept apart in `user_labels`
   and are absolute); `confidence` of a proposal kept after
   his answer (in `decisions`).
4. Indexes for search (decisions.md, "Fast label search"): normalised name key (lower case, transliterated by
   sound) and FTS5 trigram; links indexed on both ends.
5. Migration keeps every statement of his: map old integer ids → UUIDs in journal, meta, `dismissed_events`;
   old events become ordinary labels (an outing label carries its dates in properties, not a type); typed kinds
   («людина», «виріб» …) become his links to the wide labels «Люди», «Вироби» … (source user).
Tests: a fixture archive migrated → the same files carry the same labels for him; every user row survives with
its meaning; journal entries resolve; counts reported.
Show him: the migration report on a copy of his archive before running it on the real one.
Stop: his yes to run on the real archive.

### Stage 3 — events from all graphs together (the body camera)

The review mode and synthetic measurements are in [Stage 3 outing review](fusion-graph.md#stage-3-outing-review-2026-12-11).
Real archive comparison and approval of the switch are still pending.

Goal: an event is found by all graphs; time is one vote. Retire the old `events.regroup` and its constants.
1. Bench first: extend `tests/bench_fusion.py` with (a) a body camera — a photo every 2 minutes for several days,
   scenes that differ by colour (night dark / forest green / city grey / balloons / mourning black), by GPS and by
   "people present"; (b) a café visited every few days among many other pictures (same GPS, rare dominant colour,
   same look). Known truth: the camera stream splits into its scenes; café visits are separate events (they belong
   to a series, stage 6).
2. Measure today's two levels (`fusion.groups` parts + `fusion.sessions` rhythm) on it. The rhythm step is a
   time-first cut; on the body camera it must fail — show by numbers. *(Done 2026-12-23: the rhythm step is removed, every
   part stands alone; see decisions.md, "Three grouping fixes from the clustering comparison".)*
3. Proposal (research first, write it for him): outings from the "one outing" question alone (time weighted as
   learned, no first cut); parts inside an outing from the same question at its own scale, or not at all if the
   archive shows no need. Fix `fusion.groups` for components above `max_full` (split them by the same average-link
   rule on a sample / recursively, never keep them whole unchecked).
4. More graphs for this question, each checked for correlation first: "people present" (a person detector, tier 3),
   "arrived together" (same import batch and source folder — likely the location family), sharpness / brightness
   (tier 2, night vs day).
5. Stable ids: match new groups to old ones by shared files (maximum matching); a matched group keeps its label,
   names and his statements; only touched groups are re-examined after an import (Gruenheid et al.).
Tests: bench body camera and café pass with measured pair precision / recall; the existing bench does not get
worse; his statements survive a rebuild.
Show him: the bench numbers and his archive before / after (the events he complained about: too fine, 2–5 files).
Stop: his yes to switch «Події».

### Stage 4 — the question "the same thing"

The review, candidate learning rules, and synthetic results are in
[Stage 4 same-thing review](fusion-graph.md#stage-4-same-thing-review-2026-12-11).
Comparison on the personal archive is pending.

Goal: files of the same thing (the bag «Шрайк», the same café, the same person) are recognised across months.
1. A second `Question` in `fusion` with its own weights: graphs look (CLIP, no time window), same picture, colours,
   what it is, place (GPS), later faces / person present, and **«спільні мітки»** — ONE graph whose level is the
   narrowest label both files carry among his set / confirmed labels, with the rarity adjustment (decisions.md
   2026-12-09). Time weighs as learned (expected near 0).
2. Candidates: k nearest by look without a time window (exact search now; an HNSW index only when it gets slow),
   files sharing a narrow label of his, same-picture buckets.
3. Learning: EM as in `fusion.learn`; never teach a graph on pairs it chose itself; seeds: pairs sharing a narrow
   label of his (teach the other graphs), same picture.
Tests: bench with "things" photographed months apart (bag in May and December) found; nested labels do not count
twice; a graph is not taught on its own pairs.
Show him: examples on his archive — bags months apart now together under "same thing".
Stop: his yes.

### Interactive graph map — separate change before stage 5

The map supports independent 2D layout and display choices, an archive-wide summary and
per-file explanations. See [Interactive graph map](fusion-graph.md#interactive-graph-map-2026-12-11).

### Stage 5 — key labels: proposals, his answers, spreading to neighbours

Goal: the archive places labels by itself as low-weight proposals; his yes / no stands on its file and moves the same
label on neighbouring files; key labels end up on the files with few questions.
1. Score of label L on file f = propagation over the "same thing" graph from his statements on L (+ set /
   confirmed, − rejected), e.g. the harmonic function / label propagation (Zhu, Ghahramani & Lafferty 2003) or
   personalised PageRank; his examples stay the anchor (unconfirmed proposals weigh little).
2. How far his answers spread, per area (not whether they hold: on the file he answered about they always do): Dawid–Skene, starting as pseudo-counts (~10 statements, 9 held — decided), area = the
   label and its strongly linked labels (pool when data is thin). The archive's confidence on L is capped below
   his learned trust there ("he is at 90 → the archive at most 89").
3. Learning from his answers on its proposals, per area: acceptance rate moves how bold the archive is.
4. What to ask: the files where one answer moves most (uncertainty / expected information); at most 2–3 such
   questions per session; an answered one is not replaced by the next; asked about a few more files until the
   boundary is clear, then no more. Confidence near 0 → no longer proposed. Showing a label without ✓ / ✗ (very
   sure) and highlighting "probably remove" need a decision rule — **propose it to him from his own recorded
   answers (expected precision at each confidence), do not pick a number**; until then always ask.
5. Removal of a label from a file by the archive: only as a question for now.
6. Derived labels: a file labelled «Шрайк червоний» carries «Шрайк», «Cube», «byLEUS» as `derived` through the
   links with direction; derived rows never vote (no double counting); the card shows the main labels and
   «Показати ще мітки».
7. Retire `checks.py` thresholds and `labelops.auto_merge_same_names` / `auto_tidy` / `review` auto-merges.
Tests: one "no" lowers the same label on neighbours; «Таня» rejected + «Таня фотограф» set on a folder file → on
the folder's other files «Таня» drops and «Таня фотограф» rises; nothing written in his name; no proposal shown
beyond the session limit.

Implementation: [Label review and propagation](fusion-graph.md#stage-5-label-review-and-propagation-2026-12-11).
The [temporary provenance migration](decisions.md#stage-5-approved-2026-12-11) establishes a clean starting
point for this development archive. Review on the user's archive and calibration from its new answers are pending.

Show him: the proposals on his archive for a few of his labels, with "why".
Stop: his yes.

### Before stage 6 — a single page for discoveries (2026-12-11)

The home page shows recently found or applied labels across kinds. Compare the visible file counts,
sample images from across a group, then open every member. Sort by size to spot both missing members
and unrelated files grouped together. Saved experimental findings and same-thing proposals can be
named as ordinary labels. The worker refreshes current findings; manual runs are diagnostic tools.
Series will use the same page and label actions when stage 6 supplies them.

### Stage 6 — the question "a series" (the café)

Implemented on 2026-12-11. The worker and the processing command build proposals from the
Stage 3 fused outings. The archive home shows each visit separately and names the visible
files together. The 7,010-file benchmark found one series containing the five café visits
and all 90 expected files. The unrelated-visit control produced zero proposals in its regression
test. Real archive review is pending. See [aggregation and scoring](fusion-graph.md#stage-6-series-of-outings).

Goal: separate outings that belong together (the café every few days, yearly family gatherings, the same product
in May and December) are proposed as a series.

On «Знахідки», open the proposed series to see its file count, previews and the separate visits it covers.
For example, the café photos from three dates should still make sense as three visits when viewed together.
Giving the series a name turns it into an ordinary label. Reviewing a series leaves every file in place.

1. Calendar graphs, voting ONLY here: hour of day (circular, only clocks that know the moment), day of week, day of
   month, same date across years, month / season, year; plus look, place, «спільні мітки», faces later.
2. Unit = outings (stage 3), not files: a pair of outings gets levels from their files (e.g. share of alike files,
   distance of centroids) — research the aggregation and write it down before coding.
3. A series is a proposal; named by him it is an ordinary label.
Tests: bench café visits found as one series; a random set of outings is not.
Stop: his yes.

### Stage 7 — operations on labels as questions

Goal: merge, split, duplicate, removal — proposed, never done by themselves.
For example, review whether «Шрайк» and «Shrike» name the same product or two different variants.
Before implementation, resolve the exception in point 1 for a label fully contained in another label.
1. Merge candidates: overlap of files, link strength, names alike (normalised key, trigram, Levenshtein), «Шрайк» =
   «Shrike» by sound. Overlap alone never merges (two Shrike variants share photos with both bags). Naming rule:
   a small label entirely inside a big one → merged quietly with the big one's name; otherwise ask with the big
   one's name preselected (he may type his own).
2. Split candidates: the shape of a label's files on the graphs — scattered with no pattern (maybe junk, or the
   archive looks from the wrong side), two separate clumps (maybe two labels, or kept together on purpose).
   Research a measure (e.g. modularity or silhouette of the label's files on the "same thing" graph) and propose.
3. Removal of a label (three outcomes, decided): unrelated files → a "not together" vote; mostly covered by another
   label → a duplicate, the rest proposed to that label; related but uncovered → his name goes, the archive keeps
   the knowledge hidden.
4. Two users' labels on the same files are kept apart («ваза» / «тьотя»); the archive learns from later files.
Stop: his yes.

### Later (not in this plan's scope, recorded so nothing is lost)

Faces / people (the face model looks into files of labels linked to «Люди»; no face found is evidence too);
a language model as a voter for the meaning of names and captions; a JEPA judge on doubtful cases
(fusion-graph.md); slices of the start page from size + how the archive divides under a slice + his clicks;
spaces and visibility (decisions 2026-12-10); a trained model instead of the weighted sum only when the
archive's own tests show the sum is not enough.

## 3. Measures (every stage reports them)

- Bench (`tests/bench_fusion.py`): pair precision / recall, largest group, per scenario (body camera, café,
  things months apart, the old traps).
- His archive: number of events and their sizes, agreement with the previous run (`fusion.compare`), the groups
  he complained about.
- From the decision log: acceptance rate of proposals per area, how many questions per session, how often his
  "no" is contradicted later (must be 0 without new evidence).
- Speed: full recount on ~5000 files, and an estimate for 100 000.

## 4. Open questions to put to him at the right stage

1. Default level of a new label (stage 2).
2. The rule for "show without ✓ / ✗" and "highlight to remove" (stage 5) — from his recorded answers.
3. Parts inside an outing: still needed? (stage 3, after the bench numbers).
4. How outings are compared in the series question (stage 6).
5. What earns a slice the start page — measure (later).
