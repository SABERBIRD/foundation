"""Experiment, step 1 of docs/self-organizing.md: DINOv2 patch maps → places, things, sets.

Nothing here changes labels or events. It computes, for every photo, one DINOv2 pass that gives a vector
for the whole frame and a vector for every 14×14 px patch (a 16×16 "patch map"), and then, on demand,
an analysis shown on the page /experiment:

- **background vs subject without geometry**: inside each photo the patches are split into two segments
  by their own similarity; the segment made of "visual words" that recur on many photos over many days is
  the background/place, the rarer one is the subject. No assumption where the product is or how big;
- **places** — clusters of background vectors (how many photos, over how many days);
- **things** — clusters of subject vectors (on how many different places they appear);
- **sets** — same day × same place, split by thing; compared with the current number of events.

Clustering is HDBSCAN (scikit-learn): clusters are chosen by stability, so there is no similarity
threshold to tune, and photos that fit nowhere stay "not grouped yet".

Install on the user's PC (CPU is enough; the model ~90 MB downloads on first use):
    pip install timm scikit-learn
For tests without torch: SKRYNIA_FAKE_DINO=1 — patch vectors from patch colours (pipeline check only).
"""

import importlib.util
import json
import os
import threading
import time
from pathlib import Path

from . import db

MODEL = "vit_small_patch14_dinov2.lvd142m"
SIDE = 224                 # 16×16 patches of 14 px; the whole frame is resized, never cropped
DIM = 96                   # patch vectors are randomly projected 384 → 96 to keep storage small (~50 KB/photo)
WORDS = 128                # visual vocabulary size
SEGMENTS = 4               # segments per photo
DISTINCT = 1.5             # clusters stay apart only if their centres are > 1.5× their inner spread apart
BG_MARGIN = 0.5            # segments within e^0.5 ≈ 1.6× of the most widespread segment's day count are background
_lock = threading.Lock()
_model = None


def fake() -> bool:
    return os.environ.get("SKRYNIA_FAKE_DINO") == "1"


def model_name() -> str:
    return "dino:fake" if fake() else "dino:" + MODEL


def _has(mod) -> bool:
    return importlib.util.find_spec(mod) is not None


def available() -> bool:
    if not _has("numpy"):
        return False
    return fake() or (_has("torch") and _has("timm"))


def can_analyze() -> bool:
    return _has("numpy") and _has("sklearn")


def store_dir(cfg) -> Path:
    return cfg.data / "patches"


def path_of(cfg, fid) -> Path:
    return store_dir(cfg) / fid[:2] / f"{fid}.npz"


def _projection():
    import numpy as np
    rng = np.random.default_rng(20261208)
    return (rng.normal(size=(384, DIM)) / np.sqrt(DIM)).astype("float32")


def _load():
    global _model
    with _lock:
        if _model is None and not fake():
            import timm
            import torch
            m = timm.create_model(MODEL, pretrained=True, img_size=SIDE, num_classes=0)
            m.eval()
            torch.set_grad_enabled(False)
            _model = m
    return _model


def _image(path):
    from PIL import Image, ImageOps
    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im).convert("RGB")
        return im.resize((SIDE, SIDE))            # whole frame, no crop: the subject can be anywhere


def encode(paths):
    """[(cls[384 or DIM], patches[256, DIM])] — one pass per photo; None for unreadable files."""
    import numpy as np
    out = []
    if fake():
        W = np.random.default_rng(7).normal(size=(125, 384)).astype("float32")
        for p in paths:
            try:
                a = np.asarray(_image(p).resize((16, 16)), dtype="float32").reshape(-1, 3) / 255.0
            except Exception:
                out.append(None)
                continue
            q = np.clip(np.round(a * 4), 0, 4).astype(int)            # quantised colour → its own random vector
            tok = W[q[:, 0] * 25 + q[:, 1] * 5 + q[:, 2]]
            out.append(_finish(tok.mean(axis=0), tok))
        return out
    import torch
    m = _load()
    mean = np.array([0.485, 0.456, 0.406], "float32")
    std = np.array([0.229, 0.224, 0.225], "float32")
    batch, keep = [], []
    for p in paths:
        try:
            a = (np.asarray(_image(p), dtype="float32") / 255.0 - mean) / std
            batch.append(a.transpose(2, 0, 1))
            keep.append(True)
        except Exception:
            keep.append(False)
    feats = []
    if batch:
        x = torch.from_numpy(np.stack(batch))
        t = m.forward_features(x).numpy()                          # [B, 1 + prefix + 256, 384]
        n_prefix = t.shape[1] - (SIDE // 14) ** 2
        feats = [(t[i, 0], t[i, n_prefix:]) for i in range(len(batch))]
    it = iter(feats)
    for k in keep:
        out.append(_finish(*next(it)) if k else None)
    return out


def _finish(cls, tok):
    import numpy as np
    P = _projection()
    tok = tok.astype("float32") @ P
    tok /= np.linalg.norm(tok, axis=1, keepdims=True) + 1e-8
    cls = cls.astype("float32")
    cls /= np.linalg.norm(cls) + 1e-8
    return cls.astype("float16"), tok.astype("float16")


def save(cfg, con, fid, enc):
    import numpy as np
    p = path_of(cfg, fid)
    p.parent.mkdir(parents=True, exist_ok=True)
    np.savez_compressed(p, cls=enc[0], tok=enc[1])
    db.save_result(con, fid, "patches", model_name(), {"file": str(p.relative_to(cfg.data))})


def missing(con) -> list[str]:
    return [r[0] for r in con.execute(
        """SELECT f.id FROM files f WHERE f.kind='image' AND f.parse_state='ok' AND f.trashed_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM results r WHERE r.file_id=f.id AND r.step='patches' AND r.model=?)""",
        (model_name(),))]


def requeue(con) -> int:
    if not available():
        return 0
    ids = missing(con)
    for fid in ids:
        db.enqueue(con, "patches", fid, priority=45)
    con.commit()
    return len(ids)


# ---------------------------------------------------------------- analysis

def _load_all(cfg, con):
    import numpy as np
    rows = con.execute("""SELECT f.id, f.taken_at, f.date_source FROM files f JOIN results r ON r.file_id=f.id
                          WHERE r.step='patches' AND r.model=? AND f.trashed_at IS NULL""", (model_name(),)).fetchall()
    ids, cls, tok, days = [], [], [], []
    for r in rows:
        p = path_of(cfg, r["id"])
        if not p.exists():
            continue
        with np.load(p) as z:
            cls.append(z["cls"].astype("float32"))
            tok.append(z["tok"].astype("float32"))
        ids.append(r["id"])
        days.append((r["taken_at"] or "")[:10])
    return ids, cls, tok, days


def analyze(cfg, con, progress=lambda *_: None) -> dict:
    """Places, things and sets from the patch maps. Stored in meta 'experiment' for the page."""
    import numpy as np
    from sklearn.cluster import HDBSCAN, MiniBatchKMeans
    t0 = time.time()
    ids, _cls, tok, days = _load_all(cfg, con)
    n = len(ids)
    if n < 8:
        res = {"n": n, "computed": db.now(), "note": "замало фото з картами кадру"}
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
        con.commit()
        return res
    progress(f"Експеримент: {n} фото, словник ознак…")
    T = np.stack(tok)                                             # [n, 256, DIM]
    flat = T.reshape(-1, DIM)
    rng = np.random.default_rng(1)
    sample = flat[rng.choice(len(flat), size=min(len(flat), 150_000), replace=False)]
    km = MiniBatchKMeans(n_clusters=min(WORDS, max(8, n // 2)), random_state=0, n_init=3, batch_size=4096).fit(sample)
    words = km.predict(flat).reshape(n, -1)                       # [n, 256]
    # how widely each visual word recurs: on how many different days it covers ≥ 3% of a photo
    wdays = {}
    for i in range(n):
        u, c = np.unique(words[i], return_counts=True)
        for w, k in zip(u, c):
            if k >= 8:
                wdays.setdefault(int(w), set()).add(days[i] or f"?{i}")
    spread = np.zeros(km.n_clusters)
    for w, d in wdays.items():
        spread[w] = np.log1p(len(d))
    progress("Експеримент: фон і предмет на кожному фото…")
    bg, subj, has_subj, subj_mask = [], [], [], []
    for i in range(n):
        x = T[i]
        a = _segments(x, SEGMENTS)
        segs = [s for s in range(SEGMENTS) if (a == s).any()]
        common = {s: float(spread[words[i][a == s]].mean()) for s in segs}
        top = max(common.values())
        # every segment about as widespread as the most widespread one is background (planks, paving and
        # shadows are several segments of one background); the rarer ones are the subject
        back = [s for s in segs if common[s] >= top - BG_MARGIN]
        is_bg = np.isin(a, back)
        wgt = spread[words[i][is_bg]] ** 2 + 1e-3                  # the most widespread patches define the place
        mb = (x[is_bg] * wgt[:, None]).sum(axis=0)
        mb /= np.linalg.norm(mb) + 1e-8
        rest = x[~is_bg]
        subj_mask.append(~is_bg)
        bg.append(mb)
        if len(rest) >= 4:
            ms = rest.mean(axis=0)
            ms /= np.linalg.norm(ms) + 1e-8
            distinct = float(ms @ mb) < 0.9                       # one uniform scene → no separate subject
        else:
            ms, distinct = mb, False
        subj.append(ms)
        has_subj.append(distinct)
    BG, SJ = np.stack(bg), np.stack(subj)
    progress("Експеримент: групи (HDBSCAN)…")
    place = merge_indistinct(BG, HDBSCAN(min_cluster_size=4, min_samples=2, copy=True).fit_predict(BG))
    sj_idx = [i for i in range(n) if has_subj[i]]
    thing = np.full(n, -1)
    if len(sj_idx) >= 6:
        thing[sj_idx] = merge_indistinct(SJ[sj_idx], HDBSCAN(min_cluster_size=3, min_samples=2, copy=True).fit_predict(SJ[sj_idx]))
    # A thing is also found as a small part of other frames (a red bag on a person in a grey city):
    # its prototype is the mean of its members' subject patches; a frame contains it if one of its patches is
    # as close to the prototype as the members' own best patches are (scale-free, no position or size).
    # The same test merges two thing clusters when most frames of one contain the other's thing.
    order = sorted({int(k) for k in thing if k >= 0}, key=lambda t: -int((thing == t).sum()))
    for t in order:
        mem = [i for i in range(n) if thing[i] == t]
        if not mem:
            continue                                            # already merged into a bigger thing
        pv = np.concatenate([T[i][subj_mask[i]] for i in mem if subj_mask[i].any()] or [T[mem[0]]])
        proto = pv.mean(axis=0)
        proto /= np.linalg.norm(proto) + 1e-8
        own = min(float((T[i] @ proto).max()) for i in mem)
        has = (T @ proto).max(axis=1) >= own - 0.02            # best patch of every frame
        for u in {int(k) for k in thing if k >= 0 and k != t}:
            um = thing == u
            if has[um].mean() >= 0.5:
                thing[um] = t
        thing[(thing < 0) & has] = t
    # summaries
    def group(labels):
        g = {}
        for i, lab in enumerate(labels):
            if lab >= 0:
                g.setdefault(int(lab), []).append(i)
        return g
    places, things = group(place), group(thing)

    def sample_ids(members, k=10):
        members = sorted(members, key=lambda i: days[i])
        step = max(1, len(members) // k)
        return [ids[i] for i in members[::step][:k]]
    res_places = []
    for p, mem in sorted(places.items(), key=lambda x: -len(x[1])):
        ds = sorted({days[i] for i in mem if days[i]})
        res_places.append({"id": p, "n": len(mem), "days": len(ds), "from": ds[0] if ds else "", "to": ds[-1] if ds else "",
                           "sample": sample_ids(mem), "all": [ids[i] for i in mem]})
    res_things = []
    for t, mem in sorted(things.items(), key=lambda x: -len(x[1])):
        ds = sorted({days[i] for i in mem if days[i]})
        pl = {int(place[i]) for i in mem if place[i] >= 0}
        res_things.append({"id": t, "n": len(mem), "places": len(pl), "days": len(ds), "from": ds[0] if ds else "",
                           "to": ds[-1] if ds else "", "sample": sample_ids(mem), "all": [ids[i] for i in mem]})
    sets = {}
    for i in range(n):
        if place[i] >= 0 and days[i]:
            sets.setdefault((days[i], int(place[i])), []).append(i)
    res_sets = []
    for (day, p), mem in sorted(sets.items()):
        if len(mem) < 2:
            continue
        parts = {}
        for i in mem:
            parts.setdefault(int(thing[i]), []).append(ids[i])
        res_sets.append({"day": day, "place": p, "n": len(mem),
                         "parts": [{"thing": k, "files": v} for k, v in sorted(parts.items(), key=lambda x: -len(x[1]))]})
    # current events on the same files, for comparison
    q = ",".join("?" * min(n, 900))
    cur_events = con.execute(f"""SELECT COUNT(DISTINCT fl.label_id) FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1
                                AND fl.file_id IN ({q})""", ids[:900]).fetchone()[0]
    res = {"n": n, "computed": db.now(), "seconds": round(time.time() - t0, 1),
           "places": res_places, "things": res_things, "sets": res_sets,
           "no_place": int((place < 0).sum()), "no_thing": int(sum(1 for i in sj_idx if thing[i] < 0)),
           "uniform": n - len(sj_idx), "events_now": cur_events, "model": model_name()}
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
    con.execute("DELETE FROM meta WHERE key='experiment_error'")
    db.log(con, "experiment", "patches", "", {"фото": n, "місць": len(res_places), "речей": len(res_things),
                                               "наборів": len(res_sets), "секунд": res["seconds"]})
    con.commit()
    return res


def _segments(x, k, iters=12):
    """k segments of one photo's patches by their own similarity (small k-means, farthest-point start,
    no geometry: where a patch is in the frame does not matter)."""
    import numpy as np
    c = [x[int(np.argmin(x @ x.mean(axis=0)))]]
    for _ in range(1, k):
        d = np.max(np.stack([x @ ci for ci in c]), axis=0)
        c.append(x[int(np.argmin(d))])
    c = np.stack(c)
    a = np.zeros(len(x), dtype=int)
    for _ in range(iters):
        a = np.argmax(x @ c.T, axis=1)
        for s in range(k):
            if (a == s).any():
                v = x[a == s].mean(axis=0)
                c[s] = v / (np.linalg.norm(v) + 1e-8)
    return a


def merge_indistinct(X, labels):
    """Sibling distinctness (docs/self-organizing.md, point 3): two clusters are kept apart only if they are
    clearly less similar to each other than their own members are to their centre. Otherwise one place /
    thing split by density noise (or five 2-frame "events" that look the same) becomes one cluster."""
    import numpy as np
    labels = np.array(labels)
    while True:
        ks = [k for k in sorted(set(labels.tolist())) if k >= 0]
        if len(ks) < 2:
            return labels
        cen, tight = {}, {}
        for k in ks:
            m = X[labels == k]
            c = m.mean(axis=0)
            c /= np.linalg.norm(c) + 1e-8
            cen[k], tight[k] = c, float((m @ c).mean())
        best, pair = 0.0, None
        for i, a in enumerate(ks):
            for b in ks[i + 1:]:
                # distance between the two centres vs. the spread inside them (scale-free: works the same
                # for very tight studio backgrounds and for loose street scenes)
                between = 1.0 - float(cen[a] @ cen[b])
                spread_ = 1.0 - min(tight[a], tight[b])
                score = DISTINCT * spread_ + 1e-3 - between
                if score >= 0 and (pair is None or score > best):
                    best, pair = score, (a, b)
        if pair is None:
            return labels
        labels[labels == pair[1]] = pair[0]


def cached(con) -> dict | None:
    row = con.execute("SELECT value FROM meta WHERE key='experiment'").fetchone()
    return json.loads(row[0]) if row else None
