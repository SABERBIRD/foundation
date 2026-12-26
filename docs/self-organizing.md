# Self-organizing labels (design, 2026-12-08)

> **Status (2026-12-09):** history of the experiment (frozen). The first draft (three crops) and "Phases" were rejected; user decisions were weighed votes for a while and since 2026-12-14 are the base everything automatic is built on ([layers.md](layers.md)); "Події → Зйомки" is replaced by "only labels". Current decisions: `docs/decisions.md` (end of file).

User's request (cornerstone): "I dump everything in, come back later and see it beautifully split, so that I have no wish to split or join anything myself." Tuning thresholds per signal (dates now, colours next) is a dead end. The system must decide by itself where to split and where to join, from relations between files, not from one file at a time.

Problems seen on real data (2 Aug 2022, byLEUS):
- five "events" of 2–3 frames each, the same grey wooden background, near-identical framing, different names — over-split;
- the same background was used for many shoots over months — a strong signal that is not used at all;
- names from the model differ slightly for the same thing ("Продукт byLEUS", "Кожухи для окулярів", "Коллекция очков").

## Idea: many hidden labels, few visible ones

1. **Three views of every photo** (CLIP, no new model): the whole frame, the *background* (frame with the centre masked) and the *subject* (centre crop). Three embeddings per photo. Import may be slow; search must stay fast.
2. **Hidden clusters per view.** Each view is clustered into a tree (agglomerative, cosine): leaves are single photos, the root is everything. Every tree node is a candidate *hidden* label ("this exact grey wooden background", "this bag", "this kind of scene"). Hidden labels are never shown directly; they are the system's knowledge.
3. **Automatic granularity** — no fixed thresholds. A tree node is kept when it is *stable* (it exists over a wide range of similarity levels, HDBSCAN-style "excess of mass") and *distinct* from its siblings. Siblings that are about as similar to each other as their own members are (the five 2-frame "events" above) are merged into their parent. Very loose nodes (the whole archive) are dropped.
4. **Interpretation by statistics of a kept cluster**, not by rules about one file:
   - background cluster that recurs on many dates → *place/studio* (hidden by default; e.g. the grey wooden background; also "the family house where everyone meets every year for 20 years");
   - subject cluster that appears on different backgrounds/dates → *product / person / thing*;
   - photos sharing a background cluster *and* close in time (relative to how often that background is used) → *shoot* (event); subject clusters inside a shoot → its sub-events;
   - a group that is only time-close but visually unrelated → stays a day/event without sub-events.
   The time scale is relative too: "close" for a studio used weekly is a day; for a house visited yearly it is the visit.
5. **Names are given per cluster, not per photo**: the vision/text model sees 3–6 representative frames of a cluster plus the names of its parent and siblings, and must produce a name that is *distinct from the siblings* ("Чорна сумка з заклепками" vs "Бордова сумка з заклепками", not "Продукт byLEUS" five times). One call per visible cluster — cheaper than per-photo descriptions.
6. **Self-check loop with a natural stop**: after new files or a user action, only the affected branches of the trees are recomputed; if nothing visible changes, the system stops. User decisions (× on a label, "Ні, просто папка", renames, "це різні") are constraints for the next run (cannot-link / must-link), never overwritten.
7. **Safe rollout**: the new engine runs side by side and fills a preview page "Як би згрупувала нова система" (old vs new, per day/shoot). The user switches when the preview looks right; the old events stay until then.

## Revised plan after discussion (2026-12-08)

User's corrections to the first draft:
- **No assumptions about composition.** The product can be anywhere, any size, any light (own shots in many styles, shots by other photographers, city walks where the bag is a small red spot on a person, dark evening frames where bag and street merge). Crops "centre = subject, border = background" are rejected.
- **Not N model passes per photo.** Coarse-to-fine: cheap pass on everything, expensive models only on representatives of sets, and only in the directions the coarse pass points to.
- **Open set.** A file that fits no existing group must not get a random label: it waits as "not grouped yet" until similar files arrive, then a new group appears and only then is named.
- **Sets ("коробочки").** Group files by what is already known (time, folder, look), run the heavy model on 1–3 representatives, spread their labels to the set if the members really match, split the set if they do not.

### Levels

- **Level 0 — every file, cheap, one pass.** Existing signals (date, folder, camera…) + one DINOv2 pass that gives a vector for the whole frame *and* a vector for every 14×14 px patch ("patch map"). Faces later (one detector pass finds all faces).
- **Level 1 — sets, no model.** Background vs subject without geometry: inside each photo, patches split into segments by their own similarity; the segment whose patches recur on many photos across many days is the *background/place*, the rarer one is the *subject*. Places = clusters of background vectors (with how many days they span); things = clusters of subject vectors (with on how many different backgrounds they appear); sets = same day × same place, sub-sets by subject. Clustering: HDBSCAN (stability-based "excess of mass" selection = automatic granularity; points that fit nowhere stay unassigned until enough similar ones arrive).
- **Level 2 — representatives only.** One heavy call per set on 1–3 diverse frames (qwen2.5vl JSON, later possibly Florence-2 / RAM++): objects with regions, people, place type, background, text/price. Labels with a region are carried to set members by comparing patch vectors — no model call; members that do not match leave the set and become representatives themselves.
- **Level 3 — narrow models where level 2 points**: face embeddings where people were found, OCR where text/prices were found.
- **Visible labels** — stable and sibling-distinct clusters only; names per cluster, contrasting siblings.

### Step 1 — experiment (now)

No change to existing labels. The user installs `timm` and `scikit-learn` (DINOv2-small, ~90 MB, downloads on first run; works on CPU) and runs one command that computes the patch maps in the background. A new page «Експеримент: що знайшлось» shows, on the user's real photos: recurring backgrounds/places (photos, days, date range), things that move between backgrounds, and sets (same day × same place, split by subject) next to the current event count. The user judges whether the grouping is right before any redesign. Code: `skrynia/patches.py` (model, storage, analysis), page `/experiment`, CLI `patches`.

### Experiment v1 → v2 (user's verdict, 2026-12-08, 1835 real photos)

v1 results: backgrounds "relatively OK" except one catch-all "place" holding a third of the archive and one shoot split into several "places" (angles of the same table); two ends of Kharkiv merged (it is the *look* of the background, not GPS). Things were bad: the subject/background rule "rarer = subject" **inverted** on a product-heavy archive (the same red bag on gravel, grass and rock became 9 "things", each actually a background; a person in a light jacket became a "thing"; "thing 38" swallowed every white table); front/back of one bag split.

v2 changes: subject = **TokenCut** foreground (normalized cut on the photo's own patch graph, Wang et al. CVPR 2022) — no frequency or position rule; loose catch-all clusters are re-clustered (`split_loose`, spread > 1.6× median); a set is a **shoot day** with things as parts and backgrounds as tags; "place" renamed "background". On synthetic data with known answers (12 backgrounds, 150 things, 1835 photos): v1 23 / 94, v2 12 / 147, 9 s.

User's answer: a thing is the **model** (he thinks and labels in model names); variants (black, white, purple with eyes, with cats…) go under it.

v3: a second DINOv2 pass on a **black-and-white copy** (`patches_gray`, `<id>.g.npz`) — without colour the features see cut, seams, shape → **models**; colour clusters inside a model → **variants**. **Shoot context**: clusters whose frames alternate within 3 min at least twice on one day merge (front/back of one bag); backgrounds likewise within 10 min or within 300 m by GPS (one place, two angles — the user's place 71 vs 32). Only clusters living mostly on that day are merged, so long-lived models/studios shot side by side are not glued. Synthetic check (40 models, 150 variants, 12 backgrounds, 1835 photos): 50 / 157 / 12, 10 s.

v3.1 (user feedback): **weak times are a hypothesis** — pairs of frames close by file mtime / name count (half weight) only if the other signals agree (same background to join things, same thing to join backgrounds). «Перерахувати» runs in a background thread; the page shows «Рахую…» and refreshes itself. Things/backgrounds that occur only on one day are shown as «лише з цієї зйомки», not as «—» (a cluster needs repeats to exist). B/W pass: it removes hue only, not brightness, so dark-on-dark frames are not made worse; it helps where one model is made in several colours.

v3.2 (user feedback on v2/v3, 1835 → 5300 photos): one background held 240 of 1800 photos and one "thing" 1310 of 1835. Causes and fixes: the patch-prototype bar used the *worst* member (one weak frame lowered it until the thing matched almost everything and then absorbed neighbours) → now the *median* member, absorbing needs ≥ 70% of frames; any cluster with > 5% of all photos is re-clustered (`BIG_SHARE`). A whole weak-dated "day" (copy date) moves to the reliably dated shoot most of its checkable frames match by background + thing (the boat trip split into 2019-08-10 and 2020-01-05). The page no longer refreshes itself every 4 s (it flickered): it polls `/experiment_status` and reloads once. Memory: patch maps kept as float16. Synthetic 5300 photos (30 backgrounds, 100 models): 30 backgrounds (largest = its true share), 109 models, no snowball, ~35 s, 1.2 GB RAM.

Note: people are "things" for now (whatever stands out in the frame — at a jubilee, the guests); faces will move to «Хто» later.

### Next: one evidence graph instead of special rules (user, 2026-12-08)

The user rejected per-signal rules (weak date joins strong date, shoot-alternation links): "it should understand by itself that everything is identical — people, clothes, water, boat". Design: frames = nodes; edges from every signal with weights (same/near-duplicate photo ≫ whole-frame similarity, same background, same model/variant, same folder, time and GPS proximity); communities of the graph = shoots / things / places at automatically chosen granularity (stability, sibling distinctness). Shared or near-identical frames make two groups merge by density of edges, not by a rule. User decisions become cannot-link / must-link edges. Done in v4 (below): `_link_by_shoot` and the weak-day move are gone.

### v4 — evidence graph, no snowball, cached per-frame work (2026-12-08)

Real run before v4: 3627 photos → 2 things, 224 s; later 4600 → 20 things, ~200 s. A synthetic archive with a known answer (`python -m tests.bench_patches`: leather bags that all look alike, studios reused for months, front/back alternating, colour variants, a boat trip copied with a weak date, website sets with only a copy date) reproduced the collapse on the v3 code (8 things, one of 803/1519 frames when subject vectors are weak). Causes found and removed:
- `merge_indistinct` merged the closest pair, recomputed, repeated: each merge made a cluster looser, a looser cluster passed the test against more neighbours → snowball; it also glued back what `split_loose` had just split. Now one pass, mutual nearest pairs only, on the clusters as they are, never above `BIG_SHARE`.
- Prototype containment used the single best of 256 patches (almost any leather bag "contains" any other) and absorbed whole clusters first-come; with part of the background inside a TokenCut mask, one thing swallowed everything shot on that background. Now the mean of the 4 best patches, all prototypes scored at once, loose frames go to the best match, generic prototypes do nothing, and whole clusters are no longer absorbed.
- B/W models clustered single frames (without colour every bag looks alike → 3 "models" holding 922/1163 frames). Now a model = colour variants whose mean b/w vectors are as close as their own frames.
- `_link_by_shoot` with weak times: thousands of files with one copy date are "local" to that day, so adjacency in copy order glued unrelated things. Removed together with the weak-day move.
- `split_loose` threw the members of a split catch-all out of every group (470 of 1519 frames); now they go to the nearest piece.

Speed: the v3 containment converted the whole archive float16 → float32 once per thing (hundreds of times); TokenCut (~6 ms/frame) and reading 2 × N small files ran on every «Перерахувати». Now one matrix pass for all prototypes and a per-frame cache (`patches/_analysis_cache.npz`). Synthetic 4600 frames: 10 s of grouping (+25 s TokenCut on the first run only).

**The evidence graph (the user's principle).** Frames are nodes; the edge weight is P(same shoot) = sigmoid(PRIOR + Σ LLR), one log-likelihood ratio per signal: reliable time (+7 seconds apart … −7 a month apart), weak time (0.3 of it, at most +0.5 — a copy date knows the day, not the moment), whole-frame look by percentile within the archive, same picture by dHash (+8, beats any dates), same/different folder (±1.5), GPS (≤ 300 m +1.5, > 20 km −3). Shoots = HDBSCAN on 1 − P (distances below 0.05 are treated as equal, otherwise the shoot falls apart into its bursts). The same graph decides merges of clusters: two things (or backgrounds) are one when, in the shoots they share, the time chain crosses between them at least twice and for at least half of each one's edge weight (front/back alternate; bags shot one after another do not). Synthetic: 204/204 shoots, the boat trip one shoot; things 100 for 80 models (purity 0.81, largest 182 — was 803). User decisions will enter as ±∞ LLR (cannot-link / must-link).

Page: shoots first with «усі N» per part, every background / thing / shoot is a link to its own page (all photos, related groups), the file card shows its shoot / background / thing, progress shows the step and %, map ETA, and «Як рахувалось» shows the trace table.

To check on real data: the trace table (which step makes the largest group jump), whether website sets with a copy date are split right (folder evidence), whether two different bags shot strictly in turn get glued (alternation risk).

### v4 on real data (2026-12-08) — the experiment stops here

4617 photos: backgrounds 309 (1877 loose), things 377 (2135 loose), shoots 398 (359 loose); 237 s for the
frame maps on the first run, ~20 s for grouping. Trace: the largest thing jumps 70 → 230 at "моделі (ч/б)"
(230 = the 5 % cap: union-find over passing pairs chained variants — patterns, sketches, a mask, wallets in
hand); the largest shoot is 1205 (a folder of saved pictures with one copy date, chained by look). Also seen:
one red bag carried around a park → 11+ things (the place's light leaks into the subject vector, and the
front/back test needs alternation, which a bag moved from spot to spot does not have); landscapes and pictures
of people became "things" / "backgrounds" (TokenCut always finds some object).

Kept: `strict_groups` (complete linkage, every pair passes) now joins b/w models — on the synthetic archive with
the new traps (`BENCH_MOVE=1 BENCH_BLEED=0.5 BENCH_DUMP=800`) the largest thing 166 → 78, purity 0.74 → 0.77;
`split_chains` (average linkage inside groups whose mean P < CHAIN) is in the code with tests but not switched on
for shoots: with hand-set weights a set dated only by mtime (3 frames minutes apart) also falls below CHAIN.
It becomes useful once the weights are learned (`docs/fusion-graph.md`). Not solved and not tuned further: one
thing split by place. The user decided to build the fusion of many graphs in the product instead.

## After the experiment: groups that live, not recomputed (user, 2026-12-08)

The experiment recomputes everything on every «Перерахувати» — fine while testing. In the product groups must be stable: names, links and the user's decisions cannot jump after every click or import.

- **Identity.** Every group (shoot, place, thing, label) has a permanent id. After any recomputation new groups are matched to old ones by shared members (overlap / Jaccard); a group that keeps most of its members keeps its id, name and the user's decisions. Only genuinely new groups get new ids.
- **Incremental by default.** New files are first *placed*: each new frame joins the existing group the evidence graph ties it to (P ≥ 0.5), otherwise it waits in "not grouped yet". Nothing else moves.
- **A batch is looked at as a whole first** (100 photos found on an old flash drive): do they form groups of their own (a forgotten shoot), or scatter into existing groups (a mixed dump)? Both are visible in the graph: dense among themselves vs. dense towards old groups. A batch can also be the missing link that makes two old groups one (many new edges between them) — that is the merge check below, limited to the touched groups.
- **Reorganisation is an occasional action, not a reaction to every click.** It runs when the change is large *relative to the groups it touches*, not to the archive: 100 new photos in an archive of 100 000 matter if they all land in three groups. Budget per touched group (e.g. ≥ 20% of its members new / changed since its last check), plus on request.
- **Merge / split as overlap ("Venn") tests on the graph.** Two groups whose members are tied across as strongly as inside (big overlap) → one group, even if a bit larger than usual; a group whose internal graph has two dense parts with a thin cut → two groups; a medium overlap with a dense shared core → possibly three (A only, shared, B only). Same criteria as v4 `merge_by_graph` / `split_loose`, applied only to touched groups and their neighbours.
- **Stopping (the user's "stop word").** The previous attempts looped. Rules: (1) a pass is kept only if it improves one global score (graph stability of the selected groups); (2) at most 3 passes per trigger; (3) hysteresis — a group changed by a pass is frozen for the rest of this trigger, and a merge is never undone by a split in the same trigger (no flip-flop); (4) groups the user named or edited are never changed automatically — only a suggestion on «Невпевнено»; (5) every automatic change is one journal entry with «Повернути». Then the system waits for the next large change.
- **Small archives** (≈ 1000 photos) are simply recomputed whole — it takes seconds — but identity matching still keeps ids and names.

## Merging labels is a check, not a blind union (user, 2026-12-08)

Today «Об'єднати» (`labelops`) simply moves all files of label B to label A. Wanted: the user's request to merge is a strong must-link between the two groups, and the system then *looks* before and after:
- **What is inside.** If the two groups really are one thing, the union is a plain merge. If the union has two dense parts that do not match the two originals (both were mixed), it is re-split — but as **sub-labels of the merged label**, not as new top-level labels, so the user still sees "one label" and gets the finer sorting for free ("Сумки Вуді" › "чорні", "з котами").
- **The missed third group.** With A and B now one, every other group whose members are tied to A ∪ B as strongly as A and B are tied to each other (the overlap test of "Living groups") is proposed to join — e.g. three groups the system kept apart, and the user merged two of them. Its frames are checked one by one: the ones that fit move in, the rest stay. Proposed, not done silently: one question on «Невпевнено» ("Додати сюди ще ці 37?").
- **The user's merge itself is never undone** by the check; it only adds sub-labels or proposals. Bounded like every reorganisation (≤ 3 passes, journal entry with «Повернути»).

## What is an "event"? Two axes instead of one word (discussion, 2026-12-08)

The user still cannot say what an "event" is: is the yearly family gathering in the village one event or one per year? Is a bag (shoot, website card, client's photo from abroad) an event? The word mixes two different things, so requirements for it cannot be stated. Proposal:

- **Session ("зйомка")** — the only group defined by time: frames taken in one go, the camera never put away for long *relative to this session's own rhythm*. Automatic, unambiguous, never named by hand unless the user wants. Inside a session — **parts** by the same rhythm: turning a bag on the table takes seconds, swapping the product takes minutes, so a pause much longer than the typical one starts a new part (what the old sub-events did well — the user liked it). Parts get the thing's name.
- **Labels** — everything else, of any kind, any depth, spanning any time: a model of a bag with variants as sub-labels; a person; a place; and "occasions" too — "Новий рік 2021 у селі" is a label holding the sessions of those days, "Свята в селі" a label holding those occasions. An occasion is just a label of kind «подія» (as today), never a separate mechanism.
- So: the page «Події» becomes «Зйомки» (sessions, newest first, with parts); labels are where meaning lives. Test for any group: "was the camera in hand continuously?" → session; otherwise → label.

### Dates are evidence too

- Every file may have several date candidates: EXIF, file name, folder name, file mtime, document metadata. They often disagree (a photographer renamed files to the delivery date, or kept the shot date in the name and rewrote EXIF). No candidate is "right" by rule.
- The session decides: a candidate that agrees with the other frames of the same session (same look, same things, same folder, consecutive numbers) wins. Frames without a usable date get the session's time range as an *inferred* date (marked as such, shown with «?»).
- Without any group evidence: the earliest plausible candidate (the user's argument: nobody sets a date earlier than the shot by accident) — and the conflict stays visible on the card (today's «дати не збігаються»), the user's own date always wins.

### Everything known from the start goes into the graph

Before any model: file name (words, sequence numbers — consecutive numbers are strong evidence of one session), folder and its name, format (one JPEG among PNGs — weakly "made separately or got here by accident"), camera make/model and lens (very strong for sessions), resolution/orientation, size, GPS, all date candidates. Each is one more LLR term in `evidence`; nothing gets a rule of its own.

## More data must make it sharper, not noisier (user, 2026-12-08; research notes)

User's requirement: every new source (another relative's phone, a voice note, a hint "these two are one") must make the boundaries clearer, like adding dimensions. Counter-examples seen: two different shoots on one date, files named in order and interleaved, were glued because "time is close"; a family party shot by three relatives has long gaps per camera but short gaps all together.

What the literature says and what we take:
- **Multi-camera events are a known problem** (multi-user galleries; camera clocks are not synchronized; content-based synchronization estimates each camera's clock offset from visually matching frames — Broilo 2011, Sansone et al. 2016). → **Each camera is its own clock.** Time-gap evidence is strong only within one camera (make/model/serial or phone); across cameras we first estimate the offset from near-identical / very similar frames, then compare. Interleaved shoots from two cameras on one date are then two sequences, not one.
- **Probabilistic multimodal fusion for home photo events** (Mei et al., MSR: time + content + camera settings) — what our evidence graph does.
- **Record linkage (Fellegi–Sunter)**: our LLR sum is exactly this model; the match weights can be **learned from the data without labels by EM** (Winkler; Splink). → Replace hand-set LLR numbers with weights learned per archive: on this archive, how often do frames of one shoot share a camera, a folder, a 1-minute gap, a look percentile, vs. random pairs. More data → better-estimated weights → sharper boundaries. The user's few hundred own labels serve as anchors and as a check of the learned weights.
- **Multi-view fusion (SNF/ANF)**: separate similarity graphs per view (time, look, background, thing, people, place, text) fused by exchanging neighbourhoods, so a link supported by several views is reinforced and a link from one noisy view fades — the "2D → 3D" effect.
- **Few labels**: ask only the most informative questions (pairs on the boundary between two groups), one decision fixes many frames.

Order of work after the v4 verdict — **decided by the user (2026-12-08)**:
- **Fusion of separate graphs is the architecture, not a fallback.** One graph per view: time (per camera), place (GPS), look (whole frame), background, thing, people, file context (folder, name, sequence numbers, format), camera settings, the user's own decisions, the user's stories (text / voice notes: "all of this is one event"). The more graphs agree, the stronger the link; no single graph dominates, the system leans on whichever are available.
- **No view is trusted blindly — per file, not per view.** Any view can be wrong for some files: a phone spoofed into Lima (GPS and clock both shifted; the camera image is still right), timezone auto-switch, clocks minutes off, one person with heavy filters (look disagrees, GPS/time agree). So each view gets a reliability *per file*, estimated from agreement with the other views and with the file's neighbours in its own camera sequence (a GPS jump to another continent between two frames a minute apart on the same phone = that file's GPS and time are suspect, not the event). A suspect view is down-weighted for that file only; the others carry the decision. Wi-Fi-connected phones keep correct time/GPS — a reason why one camera of a group can correct another.
- **The user's decisions are a soft graph too (~90%, not ±∞).** A tag, ×, "these are one", a typed date strengthen or weaken edges in the relevant graphs (a typed time strengthens the time graph for those files), but can be outvoted when everything else strongly disagrees — the user also mis-tags or misses files; the disagreement is then shown as «?», not silently overruled.
- **Weights learned per archive** (EM, above) instead of hand-set constants — for every graph, including how much the user's own decisions are worth.
- Camera as its own clock + estimated offsets between cameras.
- **File context is several graphs, not one** (user): full path (identical names "Slide 1…N" in different folders are different files — the whole path tells them apart), folder, file name alone (camera numbering with a date, or a bulk rename 1…N by a photographer / marketer — the name graph learns which), metadata. Some people sort into folders, others dump everything into one folder but name files well: the learned weights decide, per archive, which of these graphs carries information.

### Many graphs must stay cheap

The user's concern: 60 graphs × a minute per file is impossible. How it stays fast (the standard record-linkage practice):
- **Heavy work once per file, never per graph**: one DINOv2 pass, one CLIP pass, one face pass, text extraction — at import, in the background. Every graph is then a *comparison* of already stored numbers (time difference, path equality, cosine of two stored vectors): microseconds per pair.
- **Never all pairs.** 1 million files would be ~500 billion pairs. Candidate pairs come from cheap "blocking": same camera within a day, same folder, k nearest neighbours in each vector view (approximate nearest-neighbour search), same dHash bucket, same GPS cell. Only these candidates are scored by all graphs — a few dozen per file, so cost grows ~linearly with the archive.
- **Incremental**: a new file is compared only with its candidates; the rest of the graph does not change.
- The v4 experiment still builds a dense n × n matrix (fine for ~10k photos); switching to candidate pairs is the step before the product.

Precedent for "many noisy sources beat a few good ones": weak supervision (Snorkel) combines many noisy labelling heuristics, learning each one's accuracy without ground truth — the same idea as our per-graph learned weights; record linkage (Fellegi–Sunter, Splink) learns per-field match weights by EM and uses blocking to stay tractable at census scale.

## Phases

1. Three-view embeddings (background / subject crops) + hidden cluster trees + stability/distinctness selection + preview page. No change to existing labels.
2. Interpretation (place / product / shoot / sub-event) and cluster-level naming with sibling contrast; preview shows names.
3. Switch: visible events and suggested labels come from the new engine; user constraints feed back; incremental recompute.

Open questions for calibration on real data: crop geometry for background vs subject on product photos (subject in the centre, ~50–60% of the frame); how many representative frames per cluster the 1070 can afford for naming.
