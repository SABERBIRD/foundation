# Self-organizing labels (design, 2026-12-08)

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

The user rejected per-signal rules (weak date joins strong date, shoot-alternation links): "it should understand by itself that everything is identical — people, clothes, water, boat". Design: frames = nodes; edges from every signal with weights (same/near-duplicate photo ≫ whole-frame similarity, same background, same model/variant, same folder, time and GPS proximity); communities of the graph = shoots / things / places at automatically chosen granularity (stability, sibling distinctness). Shared or near-identical frames make two groups merge by density of edges, not by a rule. User decisions become cannot-link / must-link edges. `_link_by_shoot` and the weak-day move in `analyze` are stop-gaps to be replaced.

## Phases

1. Three-view embeddings (background / subject crops) + hidden cluster trees + stability/distinctness selection + preview page. No change to existing labels.
2. Interpretation (place / product / shoot / sub-event) and cluster-level naming with sibling contrast; preview shows names.
3. Switch: visible events and suggested labels come from the new engine; user constraints feed back; incremental recompute.

Open questions for calibration on real data: crop geometry for background vs subject on product photos (subject in the centre, ~50–60% of the frame); how many representative frames per cluster the 1070 can afford for naming.
