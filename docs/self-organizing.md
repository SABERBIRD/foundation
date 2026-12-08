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

## Phases

1. Three-view embeddings (background / subject crops) + hidden cluster trees + stability/distinctness selection + preview page. No change to existing labels.
2. Interpretation (place / product / shoot / sub-event) and cluster-level naming with sibling contrast; preview shows names.
3. Switch: visible events and suggested labels come from the new engine; user constraints feed back; incremental recompute.

Open questions for calibration on real data: crop geometry for background vs subject on product photos (subject in the centre, ~50–60% of the frame); how many representative frames per cluster the 1070 can afford for naming.
