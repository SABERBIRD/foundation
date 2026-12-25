# Fusion of many graphs — design proposal (2026-12-08, for discussion)

> **His answers are the base, not a layer over the graphs (2026-12-14, repeated by him 2026-12-24).** Where this document
> still says that a statement of his is weighed, is one more vote or can be outvoted, it is history: such places are marked
> below. The rule and where each kind of data stands: [layers.md](layers.md); decisions.md, «His labels first».

Status: **research + proposal, not implemented.** Written after the first real run of the v4 experiment
(4617 photos). The user decided that the experiment is not tuned further; the product moves to the
architecture already recorded in `docs/decisions.md` ("Fusion of separate graphs; nothing is absolute",
"File context = separate graphs; many graphs, but cheap") and `docs/self-organizing.md` ("More data must
make it sharper"). This document says *how* to build it.

## The user's requirements (2026-12-08, in his words, condensed)

- Many graphs, each answering one narrow question about a pair of files: date, place, background, thing,
  people, colours, faces, format, storage, path, path + name, name alone …
- No graph is ever 100 % sure, neither "yes" nor "no". One graph that is very sure must not outvote fifty
  graphs that say "rather not". Like asking a hundred people: each is a bit wrong, the average is right.
- First the graphs that need no AI: what is known about a file before processing (size, name, where it
  lay, dates, camera, …).
- People: not one graph per person. One graph "is there a person / a name in this file" (photo: a face;
  text: names, surnames, positions). Which person exactly is decided afterwards by the people models,
  only on the files this graph points to.
- No graph is trusted on its own — only the fused graph. The system learns from its own guesses (tries,
  checks, corrects), because nobody can check thousands of files by hand.
- The user's corrections are **not** a separate graph: he can say something about a date, a place, a colour,
  anything. **What he said is the base the graphs are built on**: it stands as he said it, and the graphs start from it.
  With nothing said the graphs work by themselves; something said later becomes their base from then on.
  *(Turned round by him 2026-12-14 and 2026-12-24. The first wording, 2026-12-08: a layer over the existing graphs,
  "weighed, not obeyed", with a learned trust and only names final.)*
- Groups do not jump. Import places new files (into an existing group, a new one, or as a link that joins
  two groups); it never rebuilds everything. A rebuild is rare (a big change of one part of the archive, or
  on request) and remembers the old groups.
- Search answers now. Waiting after an import is fine; waiting for a search is not.

## What the research says, and what we take

**1. Adding up graphs: Fellegi–Sunter record linkage.** The standard model for "do these two records
belong together" from many fields. Each field (here: each graph) gives a level of agreement; each level
has two probabilities, *m* = how often it is seen for pairs that do belong together, *u* = how often for
pairs that do not. Its vote is the match weight log(m / u); the votes are added, and the sum gives the
probability. Used by national statistics offices; Splink is a modern open implementation.
→ Each graph returns a **level**, not a verdict ("same camera, 40 s apart", "different folder",
"no GPS on one of them"). The vote of a level is log(m/u).
→ **"Don't know" is a level with vote 0** (missing GPS, no date): it does not push either way.
→ **No 100 %**: m and u are kept inside [0.001, 0.999], so a single vote is at most about ±7 (in natural
log units). Fifty graphs saying "rather not" (−0.4 each = −20) outvote one sure graph. This is exactly
the user's "hundred people" rule, and it is a property of the arithmetic, not a special rule.

**2. Learning how much each graph is worth, without anyone marking files: EM.** Winkler (US Census)
showed how to estimate m and u from the data itself by the EM algorithm: guess which pairs belong
together → count how often each level occurs among them (m) and among the rest (u) → re-score → repeat.
Splink recommends estimating u from random pairs (almost all random pairs do not belong together), which
anchors EM and makes it converge. → This is the "system teaches itself from its own guesses": weights
are learned per archive (someone who sorts into folders gets a strong folder graph; someone who dumps
everything in one folder gets a useless one, automatically). Bounded: stop when the weights move less
than ε or after a fixed number of rounds.

**3. Graphs that copy each other are not a hundred independent people.** Fellegi–Sunter assumes the
fields are independent given the true answer. When two fields are correlated (folder and full path;
two look models), counting both overestimates the evidence — the medical-registry study cited by PMC
found the combined weight noticeably inflated when two correlated variables both agree. Snorkel faces the
same with labelling functions and models their correlation.
→ Graphs are grouped into **families** of things that are not independent (file location: folder,
full path, folder words; look: CLIP, DINO whole frame; time: EXIF, name date, mtime). A family votes
**once** (its combined level), families are added. Correlation between families is checked on the
archive (a later refinement: Snorkel-style learned dependencies).

**4. Merging different similarity graphs: Similarity Network Fusion (SNF).** For graphs that are
themselves similarities between files (look, background, thing), SNF (Wang et al., Nature Methods 2014)
builds one network per data type and fuses them by exchanging neighbourhoods, so a link supported by
several networks is reinforced and a link from one noisy network fades. → Used *inside* the look family
to turn several vector views into one level; the Fellegi–Sunter sum stays the overall rule (it
handles "don't know" and gives probabilities).

**5. The user as a voter with a learned reliability: Dawid–Skene.** The classic crowd-sourcing model
(1979) estimates, by EM, how reliable each annotator is and the true label at the same time, without a
gold standard; later work estimates reliability per instance (an annotator reliable in one domain may
be unreliable in another). → *(Superseded 2026-12-14: a statement of his is the base and is never outvoted. The learned
number is used for one thing only: how far an answer spreads to other, similar files.)* First idea: a user statement ("these are 5 September") is one more vote **on the graph
it is about** (time), with a weight learned from how often this user's statements agree with the
strong consensus of the other graphs. Per user and per kind of statement (dates vs. people). Starts high
(≈ 90 %), moves with evidence. When outvoted, the file shows «?» with the reason — never a silent
overrule. Names given by the user are not statements about data and are never voted on.

**6. From probabilities to groups without chains.** The naive rule — join every pair above a threshold
and take connected components (transitive closure) — chains: (a,b) and (b,c) match, (a,c) clearly does
not, and all three still end up together. Entity-resolution practice replaces it with clustering that
looks at all pairs (correlation clustering, cluster editing). Seen on our real data: one "shoot" of 1205
saved pictures, one "thing" of exactly the size cap. → Grouping looks at all pairs inside a group:
`patches.strict_groups` (every pair passes — for things, labels) and `patches.split_chains` (pairs pass
on average — for sessions). Both are in the repository with tests.

**7. Groups that do not jump: incremental record linkage + stable ids.** Gruenheid, Dong & Srivastava
(VLDB 2014): new records are not only put into an existing cluster or a new one — the new evidence may
also show that an existing cluster should be merged, split, or a record moved; only the touched clusters
are re-examined, and the result matches what a full rerun would give. Stable identifiers across reruns
are done in industry by matching old and new clusters by shared members (maximum matching, e.g. the
Hungarian algorithm); unmatched new clusters get new ids. → Exactly "After the experiment: groups that
live" in `docs/self-organizing.md`, now with known methods.

**8. Fast search.** Vector search at archive scale uses approximate nearest-neighbour indexes (HNSW,
via hnswlib; SQLite extensions exist that embed it); text search uses the database's full-text index.
→ Search reads indexes and the stored groups; it never waits for grouping. Grouping runs in the
background after an import.

## Three tiers of facts (user, 2026-12-08)

Facts come in three tiers by cost, and the fused graph uses each tier as soon as it exists:
1. **Metadata** — already in the file or the file system, read at import: size, format, dates, camera,
   settings, GPS, path, folder, name, document properties. Instant.
2. **Computed without AI** — not stored in the file, but a simple algorithm finds it quickly: SHA-256
   (byte-identical copy), dHash (the same picture resized / recompressed / sent through a messenger),
   average and accent colours, brightness, contrast, sharpness, aspect; for documents page count, text
   length, language. Seconds for the whole archive; available long before AI.
3. **AI** — CLIP, DINO maps, background / subject, faces, descriptions. Slow, in the background.
Any new fact that needs no model belongs to tier 2 and should be added there, not waited for from AI.

## Proposed design

**Files and facts.** At import (no AI): size, format, resolution, orientation, SHA-256, dHash, every
date candidate (EXIF, name, folder name, mtime, document metadata), camera make / model / serial, lens and
settings, GPS, full path, folder, folder words, file name, name pattern and sequence number. Later, once
per file: CLIP, DINO maps, background / subject vectors, "person present" (face or name in text), text.
Stored once; graphs only compare stored values.

**Graphs.** One small module per graph with two functions: `candidates(file)` — cheap blocking (same
camera within a day, same folder, same dHash bucket, k nearest in a vector index, same GPS cell), and
`level(a, b)` — the level for a pair, or "unknown". Families as in point 3.

**Questions.** The same graphs answer different questions with different weights: "same session",
"same thing", "same place", "same person". Each question has its own m / u table learned by EM (time
matters for a session, hardly for a thing). The first question to build is **same session**.

**Fusion.** P(together) = sigmoid(prior + Σ over families of log(m/u) of the family's level), with
m, u clamped (no 100 %). Stored per candidate pair, not as an n × n matrix.

**Learning.** EM per question and archive; u anchored by random pairs; bounded rounds. Re-learned in the
background after big imports, versioned (a change of weights is visible in the journal).

**His answers come first.** They are kept apart from everything computed here and are its input: the graphs read his date
instead of the file's, his labels are examples to learn from and the anchors proposals start from, and a pair or group he
answered about is not decided again. *(2026-12-14; before: "statements are votes with learned trust".)*

**Groups.** Built from pair probabilities without chains (point 6); stable ids by overlap matching;
new files placed incrementally; touched groups re-checked for merge / split / move; full rebuild only on
request or a large change of the touched groups, with the stop rules already written in
`docs/self-organizing.md`.

## Implemented: the question "taken in one go?" (2026-12-08)

`skrynia/facts.py` (one record of tier 1–2 facts per file), `skrynia/graphs.py` (graphs with levels,
candidate pairs by rule), `skrynia/fusion.py` (learning, scoring, groups), page `/fusion` («Графи»: the
learned votes and the events; nothing replaces the old events yet), `tests/bench_fusion.py` (synthetic
archive with the real traps), `tests/test_fusion.py`.

Graphs: time (same camera / different cameras / weak date, by gap), where it lay (same folder with
neighbouring numbers / same folder / sibling folder / other), the same picture, GPS, colours, format and
size. The camera alone is NOT a graph: it is inside time, and as a separate graph it made EM split "photos
from the Canon" from "the rest" (two graphs copying each other, point 3).

How the weights are learned — what failed and what works (synthetic archive, 5614 files, 700 events):
- plain EM on candidate pairs with u from random pairs: every candidate "together" (prior 0.98) — the
  candidates were chosen by time and folder, so they agree on them;
- EM with m and u both learned on the candidates: split by camera instead of by event;
- **works** (Splink's procedure): u from random pairs, fixed; m by EM in sessions, one per blocking rule
  (pairs chosen by time teach every graph except time, and so on), estimates averaged across sessions;
  m starts from co-training seeds (same camera within a minute teaches the other graphs; same folder with
  neighbouring numbers teaches time); prior for any two files = expected pairs together / all pairs.
  Result: pair precision 0.996, recall 0.81, largest event 40 (true largest 40), the dump folder stays
  apart; 26 874 files in 6 s.
- "The same picture" cannot be learned (a messenger copy has another date and folder, so it never appears
  among the pairs the others teach on); it has a stated vote +6 (`Picture.unseen`) until the archive shows
  enough such pairs.

First run on the user's archive (2026-12-08, 5028 files): 306 events (largest 87), 2988 single files; 89 % of
the new pairs are together in the old events too, the old events hold ~11× more pairs (new = mostly finer).
The user: fine as a timeline; one-day sets (a 41-file shoot) found whole; big shoots split into pieces
(18 + 33 + 9 + 25 + …; a jubilee 87 + 19 + 12 + …); a bag shot half a year apart is not joined — expected
without AI graphs. Learned votes partly inverted (see docs/decisions.md, "Open, not decided"). Added:
an event page `/fusion?ev=K` with all files, "why together" and "why apart" from its neighbours
(`fusion.explain`, `Model.from_table`).

"Why apart" on the jubilee and the 2020-12-26 shoot: pieces of the same folder at 45–48 % (just under
0.5), almost every pair "different cameras" — files without a camera in EXIF were counted as different
cameras. Fixed (level «камера невідома»). Added the graph «вигляд» (CLIP image vectors; levels calibrated by
rarity among random pairs; candidates: 8 most alike within a week). Synthetic archive with a camera-less
photographer's shoot split over folders: recall 0.72 → 0.97, precision 0.995 → 0.999 (BENCH_LOOK=0 / 1).
Vision descriptions are NOT a graph yet: they were written with context (event name, neighbours), which
would re-count folder and old events (point 3).

Next: the user's run with «вигляд»; research the inverted votes if they remain; then parts inside an event
(the event's own pause rhythm), stable ids, incremental placement, and switching «Події» to these.

## Order of work (proposal)

1. Facts without AI at import, in one table (part exists: dates, camera, GPS, dHash, folder).
2. Graph modules for these facts + candidate pairs.
3. Fusion with EM for the question "same session"; compare with today's events on the user's archive.
4. Groups with stable ids and incremental placement; the page «Зйомки».
5. AI graphs (look, background, thing, person present), the questions "same thing / place".
6. His answers as the base of all of it ([layers.md](layers.md)); then people (who exactly) on the files the person graph points to.

## Idea: a JEPA model as one more voter and as a judge on doubtful cases (user, 2026-12-08)

The user heard of "JEV" — VL-JEPA (Meta FAIR, ICLR 2026, arXiv 2512.10942): a vision-language model that
predicts an embedding of the answer instead of generating text; its embedding space supports open-vocabulary
classification and retrieval directly, text is decoded only when needed. For us:
- **a voter**, like CLIP: "which branch / label fits this file" scored as similarity to candidate answers —
  one more graph with a learned weight, never a verdict (its scores are similarities, not calibrated
  probabilities);
- **a judge with context** where the fused graph stays undecided (merge these two labels or keep both? which
  branch?): the question goes with what the archive already knows — example files of both labels, how much
  they overlap, which graphs agree — not as bare label names. Its answer is again a vote, not a decision.
- Check before use: are there weights small enough for the GTX 1070 (8 GB), license, speed per file.

## Open questions for the user

*(Answered: the first question was "same session"; events are built from the fused graphs; "event" is an ordinary label — decisions.md.)*

- Start with the question "same session" (зйомка)? It needs only facts without AI.
- ~~dHash and SHA~~ — answered: tier 2 (computed without AI).
- "Event → session + labels" (`docs/decisions.md`, 2026-12-08) is still a proposal: is it accepted?

## Sources

Fellegi & Sunter 1969; Winkler, *Using the EM algorithm for weight computation in the Fellegi–Sunter
model*, US Census RR2000/05; Splink documentation (moj-analytical-services.github.io/splink); studies of
the conditional-independence assumption (PMC3766252, PMC2528043); Ratner et al., *Snorkel*, VLDB 2017;
Wang et al., *Similarity Network Fusion*, Nature Methods 2014; Dawid & Skene 1979, Raykar et al. JMLR
2010, Li et al. 2019 (per-instance reliability); Gruenheid, Dong & Srivastava, *Incremental Record
Linkage*, PVLDB 7(9) 2014; stable cluster identifiers by maximum matching (US patent 10503696);
Malkov & Yashunin 2018 (HNSW).

## Stage 3 outing review (2026-12-11)

In «Графи», choose «Перевірити події за сукупністю графів» to compare the candidate with
the current Events page. The candidate has one event level. The current view still shows its
outings and parts for comparison.

- **Time.** The archive-fitted Gaussian mixture of reliable consecutive gaps identifies the long
  mode. Above the fitted boundary, the time graph uses one long-gap level. Its within-outing
  likelihood is capped by the fitted survival probability among the shorter modes, with the
  existing numerical floor. Its chance likelihood still comes from random pairs. The other time
  levels keep their learned relative proportions. All graphs contribute for a pair across a long gap.
- **Large groups.** The exact average-link pass computes missing scores in rows and stores
  condensed distances. Above the existing 2,500-file cap, deterministic square-root sampling
  bounds the anchor checks. Files are placed by average score against the anchor groups.
  Mixed buckets and outliers are checked recursively. This estimates average linkage with bounded
  memory.
- **Identity and imports.** Matching maximizes shared pictures across eligible label and group
  pairs. The existing 30% overlap eligibility rule includes picture versions and rejected
  membership history. An unmatched named top-level event keeps its UUID as an ordinary label.
  The review after import can reuse saved weights and unchanged groups. It checks changed facts
  and groups reached by strong candidate links. Incremental CLIP lookup starts from affected
  files. The **Перерахувати** control relearns and recomputes the full result.
- **Candidate signals.** Import batch plus folder, people presence, and brightness plus sharpness
  are measured without voting. The diagnostics report Cramér's V and known pair counts.
  Brightness and sharpness use archive-scaled differences and quartile boundaries. Brightness
  in older files is unknown until the new reader processes them. The optional local people probe
  uses OpenCV 4's built-in HOG detector on cached previews and stores presence only. The
  benchmark uses synthetic presence.
- **Retired heuristics.** Runtime events no longer include the original tight-folder,
  same-day, or visual-pause rules. A test fixture generator retains them to reproduce older
  archive states.

Synthetic comparison from `python -m tests.bench_fusion --outings`. Pair scores include
contamination across scenarios. The run used 7,010 files and 91,441 candidate pairs.

| Scenario | Current parts P / R / largest | Current outings P / R / largest | Fused outing P / R / largest |
| --- | --- | --- | --- |
| Continuous body camera, 5 scenes | 1.000 / 1.000 / 180 | 0.199 / 1.000 / 900 | 1.000 / 1.000 / 180 |
| Same café, 5 visits | 0.191 / 1.000 / 90 | 0.191 / 1.000 / 90 | 1.000 / 1.000 / 18 |
| Existing archive traps | 0.997 / 0.970 / 59 | 0.997 / 0.970 / 59 | 0.997 / 0.970 / 59 |

In the expanded fixture, the arrival probe had V = 0.993 against time, the people probe had
V = 0.410 against colours, and the quality probe had V = 0.458 against time. These values
reflect the synthetic setup. The archive comparison will decide whether any of these signals
should vote and whether sub-events help on real shoots. Full CLIP candidate discovery still
uses exact matrix search with quadratic worst-case work. A 100,000-file run and a personal
archive comparison are pending.

The standalone 5,945-file benchmark retained 0.999 precision, 0.970 recall and a largest
group of 59. Its current grouping pass, including candidate discovery and training, took
3.6 seconds in the test environment. At 100,000 embeddings a full exact candidate pass can
evaluate roughly 10 billion directed cosine scores. The incremental visual pass instead
compares each affected file against the archive. The OpenCV probe and review cache were
also checked on the migrated 80-file fixture, with presence measurements for 58 previews.

## Stage 4 same-thing review (2026-12-11)

In «Графи», choose «Перевірити, де знята та сама річ». Results span dates and link to a
group explanation with the average vote of each graph. The cache and weights belong to
this question. Event grouping and file-label assignments have their own workflows.

- **Candidates.** Exact CLIP neighbours can come from any date. Reuse the eight-neighbour
  budget of the outing question, then add candidates from same-frame fingerprints and
  narrow user labels. Spread each label's candidate edges through its members instead of
  enumerating all pairs. Bound each visual score batch to about one million entries.
- **Votes.** Reuse time, location, picture, GPS, colour, format, visual appearance and
  picture kind. Train question-specific weights. Frame differences alone are neutral for
  object identity. The proposed stage 3 graphs remain in diagnostics until they can be
  checked for dependence on the actual archive. Faces can contribute in a later stage.
- **Shared labels.** Only positive set and confirmed memberships belonging to the current
  user count. A rejection removes that membership from the evidence. Prefer a child over
  a shared ancestor, then prefer the rarest remaining label. Its chance level is the
  probability that two distinct reviewed files both carry it. This uses two-bit rarity
  steps. A shared level up to one chance in sixteen can generate candidates and positive
  training examples. A large import of unreviewed files cannot make a broad label rare.
  Missing agreement leaves this graph silent, and broad agreement cannot refute identity.
- **Learning.** Reserve narrow-label and same-frame examples independently of visual
  selection. An EM session omits its blocking graph's vote. It also excludes a graph's own
  pairs from updates in other sessions even when candidate sources overlap. Known matches
  are removed from the random control sample for appearance. Learn the appearance cut
  from the largest difference between reference sensitivity and the random false-positive
  rate. For the grouping score cut, evaluate reference and control pairs with the seed
  votes set aside. Prefer marked objects over same-frame copies for that calibration.
  Use the established 20-example floor for calibration, with the existing 0.5 grouping
  cut as fallback.
- **Scope and performance.** The view excludes sensitive files. The search is exact
  and its work grows quadratically with the number of embedded files. The score batch
  cap bounds memory for the cosine matrix. The archive's actual workload will determine
  when an approximate index is needed.

Synthetic results from `python -m tests.bench_things` and its `--mixed` run. The two shoots
are seven months apart. The two similar variants share a prototype appearance and have no
same-frame seeds. The mixed run adds 5,945 files from the outing fixture as background.
Precision and recall for the mixed run are measured on pairs involving the test products.

| Run | Files | Candidates | Pair precision | Pair recall | Recovered full products |
| --- | ---: | ---: | ---: | ---: | ---: |
| Products only | 360 | 1,573 | 1.000 | 0.985 | 35 of 36 |
| With archive background | 6,305 | 30,866 | 1.000 | 1.000 | 36 of 36 |

Both variants remained in separate ten-file groups across the two dates in both runs.
On the isolated fixture the unmarked products had 1.000 precision and 0.954 recall.
The actual collection and embedding model still need evaluation on the personal archive.

## Interactive graph map (2026-12-11)

Open **Графи → Карта графів**. The map can show an individual graph, «Одна зйомка»,
«Та сама річ», or «Усі графи». The layout selector can use any of them or follow the
graph used for display. Changing display only keeps the coordinates. Drag and zoom to
explore, or use the zoom and reset controls. The canvas also supports arrow keys and Enter.

- **Layout.** Strong positive edges from the layout graph attract files. The map keeps up
  to the established eight strongest local candidates per file as a symmetric union, then
  projects weighted shortest-path distances to landmarks in each connected component.
  Unconnected components and individual files have their own space. Negative connections
  are visible in the display and do not attract points. Coordinate distances are an
  approximation of relationships. A selected pair displays its actual evidence.
- **Colour and links.** The overview averages known scores from the sparse set of checked
  connections at each file. The displayed lines sample the strongest links when the archive
  is large. Selecting an anchor evaluates its pair with every other visible file, including
  pairs outside the overview. A second file or a line opens the measurements and votes.
  Map values run from −99 to +99. Scores from −11 to +11 share one neutral colour. The palette
  steps at magnitudes 12 and 60 and shades continuously within the coloured bands. A separate
  grey swatch indicates missing data. These visual breaks help scan a dense map and leave the
  scores and layout calculation unchanged. For an individual graph this is the graph's ordered measurement scale. Appearance exposes
  cosine similarity directly. For a question graph zero is its learned grouping cut, or the
  existing 0.5 cut for «Одна зйомка».
- **Joint view.** Average normalized measurements and each question's learned votes within
  each evidence family. Then average the available families. For example, GPS has one family
  contribution even though both questions use it. Question priors are shown through their
  respective question scores. This is a map for review and has no production grouping rule.
- **Previews.** Hover or tap for an image preview or a cached document excerpt. The panel
  can open either the file card or the original. The map and its preview endpoint exclude
  sensitive files, files hidden from browsing, and trashed files.
- **Calculation.** The map learns the question models on the visible archive and caches
  them with the sparse pair scores and requested layouts. It fits on the first view and
  after a completed archive recount or a recorded label decision. It reuses one exact visual
  neighbour search between both questions. The initial visual search retains its existing
  quadratic work in the number of embedded files. Layout and anchor changes reuse the cache.

The map reads existing facts and requires no schema change or file reprocessing.

## Stage 5 label review and propagation (2026-12-11)

- An explicit assignment or confirmation contributes a positive anchor. An explicit rejection contributes a
  negative anchor. The worker uses the candidate pairs and learned boundary of «Та сама річ». For this pass,
  it omits the direct shared-label vote from the pair score because the label is already the propagated
  evidence. Each anchor contributes through its strongest path of up to two edges. The worker combines
  signed contributions and divides by one plus their total absolute weight. A manual answer always resolves
  that file and label.
- The binary Dawid–Skene update starts with nine agreeing pseudo-observations out of ten. It compares each
  new answer to the saved pre-answer membership probability. Confirmed linked labels share observations
  in proportion to link strength. A separate add-one acceptance estimate for each proposal direction scales
  the combined score. Proposal confidence has a ceiling one percentage point below estimated user trust.
  This number belongs to the archive: it says how far an answer spreads to other files, never whether the answer
  holds on its own file ([layers.md](layers.md)).
- «Невпевнено» shows a batch of at most three learned membership questions per browser session. The worker
  ranks candidates by uncertainty and the weight of further connections to unresolved files. A proposal whose
  confidence rounds to zero on the 99-point scale is skipped. The batch stays fixed when an answer is recorded.
  Each question shows the strongest available examples and whether they support or oppose the label. The saved
  evidence and answer can later be used to measure expected precision by confidence. Adding and removing
  memberships through propagation requires review until that calibration is available.
- Verified positive memberships imply broader labels through positive directed links. The worker tracks the
  source labels and their derived memberships for search and under «Показати ще мітки» on the file card. It
  stops at explicitly rejected targets. A derived membership never acts as another training example.
- Schema 6 marks old assignments as historical on the first upgrade, keeps them available for browsing and
  search, and excludes their attribution and decision history from the new learning. The file card allows
  explicit confirmation of historical memberships. See [the migration decision](decisions.md#stage-5-approved-2026-12-11)
  for the removal condition. The former automatic label spreading and label merges are out of the worker path.

On the synthetic product fixture, 69 held-out memberships across 23 labels were all proposed correctly in
0.20 s on 360 files and 2.21 s with a 6,305-file mixed collection. The mixed same-thing benchmark recovered all
36 product groups (pair precision and recall 1.000). The outing benchmark retained pair precision 0.978 and
recall 0.986 on 7,010 files. These runs measure fixtures. Acceptance, precision by confidence and changes to
existing labels on the user's archive require a review of that archive. The exact visual neighbour search
has quadratic worst-case work in the number of embedded files. At 100,000 embedded files that part can require
about 250 times the pair comparisons of 6,305 embedded files.

### Stage 6 series of outings

The comparison unit is one fused Stage 3 outing. Each visit contributes one vote per
signal regardless of its file count. For visual evidence, use the cosine between
normalised mean image embeddings (the centroid method described in the Stanford
[Introduction to Information Retrieval](https://nlp.stanford.edu/IR-book/html/htmledition/rocchio-classification-1.html)).
A median position and labels present on at least half of the visit's visible frames
summarise place and explicit user evidence. Missing measurements abstain.

Use the median local date for weekday, day of month, anniversary, month/season and year.
Only reliable capture clocks contribute to hour of day. Compare hours across midnight.
Each calendar comparison learns its own smoothed likelihood ratio from content-matched
visits and sampled background pairs. Bound their combined contribution to limit correlated votes. Calendar agreement can corroborate a content match. A shared year
or a routine capture time alone is insufficient. Require every pair in a proposed
series to qualify (the complete-link criterion, [SciPy linkage](https://docs.scipy.org/doc/scipy/reference/generated/scipy.cluster.hierarchy.linkage.html)).
This keeps an intermediate visit from joining two unrelated subjects by a chain.

Initial operating points for real-archive review:

- Half the visit's frames must carry a user label to describe the visit. Use only its
  rarest shared label and discount it by the fraction of other visits that carry it.
- The existing 300 m GPS level accommodates local capture error. Cosine 0.83 admits
  visually similar centroids for corroboration. The standalone appearance cutoff of
  0.95 reserves single-signal proposals for nearly coincident centroids.
- Location contributes 0.75, below the 0.95 proposal cutoff, since different activities
  can share a building. Combined calendar support is capped at 0.4 so a schedule alone
  cannot propose a series. An explicit label with rarity at least 0.95 can qualify alone.
- Adjacent hours count together to accommodate visits near an hour boundary. Up to 10,000
  background pairs bound calibration cost. One pseudo-observation for each background
  outcome and four background-weighted observations for content anchors temper sparse counts.
- Spatial indexes restrict pair enumeration to nearby centroids. Dense archives where most
  visits share a location can still produce quadratic candidate counts. Scale and accuracy
  on the personal archive remain to be measured.
