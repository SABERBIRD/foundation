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
BG_MARGIN = 0.5            # (v1, unused since v2)
TAU = 0.2                  # TokenCut edge threshold (paper default)
FG_MAX = 0.85              # object covering > 85% of the frame = no separate subject (close-up / scene)
LOOSE = 1.6                # a cluster whose inner spread is > 1.6× the median spread is a catch-all → split
BIG_SHARE = 0.05           # … and any cluster holding > 5% of all photos is re-clustered (240 of 1800 was one background)
ABSORB = 0.7               # a thing absorbs another cluster only if ≥ 70% of its frames contain it            # segments within e^0.5 ≈ 1.6× of the most widespread segment's day count are background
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


def _image(path, gray=False):
    from PIL import Image, ImageOps
    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im).convert("RGB")
        if gray:                                  # colour removed: DINOv2 then sees cut, seams, shape — the *model*
            im = im.convert("L").convert("RGB")
        return im.resize((SIDE, SIDE))            # whole frame, no crop: the subject can be anywhere


def encode(paths, gray=False):
    """[(cls[384 or DIM], patches[256, DIM])] — one pass per photo; None for unreadable files.
    gray=True: the same on a black-and-white copy (model-level features, colour-invariant)."""
    import numpy as np
    out = []
    if fake():
        W = np.random.default_rng(7).normal(size=(125, 384)).astype("float32")
        for p in paths:
            try:
                a = np.asarray(_image(p, gray).resize((16, 16)), dtype="float32").reshape(-1, 3) / 255.0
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
            a = (np.asarray(_image(p, gray), dtype="float32") / 255.0 - mean) / std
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


def gray_path_of(cfg, fid) -> Path:
    return store_dir(cfg) / fid[:2] / f"{fid}.g.npz"


def save(cfg, con, fid, enc, gray=False):
    import numpy as np
    p = gray_path_of(cfg, fid) if gray else path_of(cfg, fid)
    p.parent.mkdir(parents=True, exist_ok=True)
    np.savez_compressed(p, cls=enc[0], tok=enc[1])
    db.save_result(con, fid, "patches_gray" if gray else "patches", model_name(), {"file": str(p.relative_to(cfg.data))})


def missing(con, step="patches") -> list[str]:
    return [r[0] for r in con.execute(
        """SELECT f.id FROM files f WHERE f.kind='image' AND f.parse_state='ok' AND f.trashed_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM results r WHERE r.file_id=f.id AND r.step=? AND r.model=?)""",
        (step, model_name()))]


def requeue(con) -> int:
    """Colour maps first (priority 45), then black-and-white maps for model-level grouping (46)."""
    if not available():
        return 0
    n = 0
    for step, pr in (("patches", 45), ("patches_gray", 46)):
        for fid in missing(con, step):
            db.enqueue(con, step, fid, priority=pr)
            n += 1
    con.commit()
    return n


# ---------------------------------------------------------------- analysis

def _load_all(cfg, con):
    import numpy as np
    rows = con.execute("""SELECT f.id, f.taken_at, f.date_source, f.extra FROM files f JOIN results r ON r.file_id=f.id
                          WHERE r.step='patches' AND r.model=? AND f.trashed_at IS NULL""", (model_name(),)).fetchall()
    ids, cls, tok, days = [], [], [], []
    ctx = {"t": [], "tw": [], "gps": [], "gray": []}  # shoot context: reliable time, weak time, GPS, b/w patches
    for r in rows:
        p = path_of(cfg, r["id"])
        if not p.exists():
            continue
        with np.load(p) as z:
            cls.append(z["cls"].astype("float32"))
            tok.append(z["tok"].astype("float32"))
        g = gray_path_of(cfg, r["id"])
        if g.exists():
            with np.load(g) as z:
                ctx["gray"].append(z["tok"].astype("float32"))
        else:
            ctx["gray"].append(None)
        ids.append(r["id"])
        days.append((r["taken_at"] or "")[:10])
        reliable = r["date_source"] in ("exif", "video", "user") and r["taken_at"]
        ctx["t"].append(_seconds(r["taken_at"]) if reliable else None)
        weak = r["date_source"] in ("mtime", "filename", "document") and r["taken_at"]
        ctx["tw"].append(_seconds(r["taken_at"]) if weak else None)
        ex = json.loads(r["extra"] or "{}")
        ctx["gps"].append(tuple(ex["gps"]) if ex.get("gps") else None)
    _load_all.ctx = ctx
    return ids, cls, tok, days


def _seconds(iso):
    from datetime import datetime
    return datetime.fromisoformat(iso[:19]).timestamp()


def _best_patch(T, proto, chunk=1024):
    """max over patches of (patch · proto) for every frame, in chunks (T is float16, [n, 256, DIM])."""
    import numpy as np
    out = np.empty(len(T), dtype="float32")
    p = proto.astype("float32")
    for s_ in range(0, len(T), chunk):
        out[s_:s_ + chunk] = (T[s_:s_ + chunk].astype("float32") @ p).max(axis=1)
    return out


def tokencut(x, tau=TAU):
    """Foreground of one photo by TokenCut (Wang et al., CVPR 2022): patches are graph nodes, edges = patch
    similarity above tau; the normalized cut's second smallest generalized eigenvector splits the graph,
    and the part holding the patch with the largest |value| is the salient object. No position or size
    prior, no frequency rule (the earlier "rarer = subject" rule inverted on a product-heavy archive)."""
    import numpy as np
    from scipy.linalg import eigh
    A = x @ x.T
    W = np.where(A > tau, 1.0, 1e-5)
    d = W.sum(axis=1)
    _vals, vecs = eigh(np.diag(d) - W, np.diag(d), subset_by_index=[1, 1])
    v = vecs[:, 0]
    part = v > v.mean()
    if not part[int(np.argmax(np.abs(v)))]:
        part = ~part
    return part


def split_loose(X, labels, min_size=8, rounds=3):
    """A cluster much looser than the others is a catch-all ("place" with a third of the archive, "thing 38"
    on every table): re-cluster its members; what still fits nowhere becomes "not grouped yet"."""
    import numpy as np
    from sklearn.cluster import HDBSCAN
    labels = np.array(labels)
    for _ in range(rounds):
        ks = [k for k in set(labels.tolist()) if k >= 0]
        if len(ks) < 2:
            return labels
        tight = {}
        for k in ks:
            m = X[labels == k]
            c = m.mean(axis=0)
            c /= np.linalg.norm(c) + 1e-8
            tight[k] = float((m @ c).mean())
        med = float(np.median(list(tight.values())))
        big = max(min_size * 4, int(BIG_SHARE * len(labels)))
        loose = [k for k in ks if (labels == k).sum() >= min_size
                 and (1 - tight[k] > LOOSE * (1 - med) or (labels == k).sum() >= big)]
        if not loose:
            return labels
        nxt = max(ks) + 1
        for k in loose:
            idx = np.where(labels == k)[0]
            sub = HDBSCAN(min_cluster_size=3, min_samples=2, copy=True).fit_predict(X[idx])
            if len({int(v) for v in sub if v >= 0}) < 2 and (labels == k).sum() < big:
                continue                                 # nothing finer inside: keep it as it is
            for s_ in set(sub.tolist()):
                labels[idx[sub == s_]] = -1 if s_ < 0 else nxt + s_
            nxt += max(sub.max() + 1, 0)
    return labels


def analyze(cfg, con, progress=lambda *_: None) -> dict:
    """Backgrounds, things and shoots from the patch maps. Stored in meta 'experiment' for the page.
    v2 (after the user's screenshots): subject = TokenCut foreground (not "rarer"), loose catch-all clusters
    are split, a set is a shoot day (not day × background)."""
    import numpy as np
    from sklearn.cluster import HDBSCAN
    t0 = time.time()
    ids, _cls, tok, days = _load_all(cfg, con)
    n = len(ids)
    if n < 8:
        res = {"n": n, "computed": db.now(), "note": "замало фото з картами кадру"}
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
        con.commit()
        return res
    progress(f"Експеримент: {n} фото, предмет і фон на кожному (TokenCut)…")
    T = np.stack(tok).astype("float16")                           # [n, 256, DIM]; float16 halves memory (5000+ photos)
    del tok
    bg, subj, has_subj, subj_mask = [], [], [], []
    for i in range(n):
        x = T[i].astype("float32")
        fg = tokencut(x)
        share = fg.mean()
        ok = 2 / len(fg) <= share <= FG_MAX                       # no clear object: the whole frame is the scene
        bmask = ~fg if ok else np.ones(len(fg), bool)
        mb = x[bmask].mean(axis=0)
        mb /= np.linalg.norm(mb) + 1e-8
        bg.append(mb)
        if ok:
            ms = x[fg].mean(axis=0)
            ms /= np.linalg.norm(ms) + 1e-8
        else:
            ms = mb
        subj.append(ms)
        has_subj.append(bool(ok))
        subj_mask.append(fg if ok else np.zeros(len(fg), bool))
    BG, SJ = np.stack(bg), np.stack(subj)
    progress("Експеримент: групи (HDBSCAN)…")
    place = HDBSCAN(min_cluster_size=4, min_samples=2, copy=True).fit_predict(BG)
    place = merge_indistinct(BG, split_loose(BG, place))
    sj_idx = [i for i in range(n) if has_subj[i]]
    thing = np.full(n, -1)
    if len(sj_idx) >= 6:
        lab = HDBSCAN(min_cluster_size=3, min_samples=2, copy=True).fit_predict(SJ[sj_idx])
        thing[sj_idx] = merge_indistinct(SJ[sj_idx], split_loose(SJ[sj_idx], lab))
    # A thing is also found as a small part of other frames (a red bag on a person in a grey city):
    # its prototype is the mean of its members' object patches; a frame contains it if one of its patches is
    # as close to the prototype as the members' own best patches are (scale-free, no position or size).
    # The same test merges two thing clusters when most frames of one contain the other's thing.
    order = sorted({int(k) for k in thing if k >= 0}, key=lambda t: -int((thing == t).sum()))
    for t in order:
        mem = [i for i in range(n) if thing[i] == t]
        if not mem:
            continue                                            # already merged into a bigger thing
        pv = np.concatenate([T[i][subj_mask[i]] for i in mem if subj_mask[i].any()] or [T[mem[0]]]).astype("float32")
        proto = pv.mean(axis=0)
        proto /= np.linalg.norm(proto) + 1e-8
        # the bar is a TYPICAL member's best patch (median), not the worst one: with the minimum, one weak
        # frame lowered the bar so far that one "thing" swallowed 1310 of 1835 photos
        best = _best_patch(T, proto)                          # every frame's closest patch to the prototype
        own = float(np.median(best[mem]))
        has = best >= own
        for u in {int(k) for k in thing if k >= 0 and k != t}:
            um = thing == u
            if has[um].mean() >= ABSORB:
                thing[um] = t
        thing[(thing < 0) & has & np.array(has_subj)] = t

    # ---- model vs variant: the same thing on the black-and-white maps (no colour) is the *model*
    ctx = getattr(_load_all, "ctx", {"t": [None] * n, "gps": [None] * n, "gray": [None] * n})
    ctx.setdefault("tw", [None] * n)
    gray_ok = sum(g is not None for g in ctx["gray"]) >= 0.8 * n
    variant = thing.copy()
    if gray_ok and len(sj_idx) >= 6:
        G = [ctx["gray"][i] if ctx["gray"][i] is not None else T[i].astype("float32") for i in range(n)]
        SG = np.stack([(lambda v: v / (np.linalg.norm(v) + 1e-8))(G[i][subj_mask[i]].astype("float32").mean(axis=0))
                       for i in sj_idx])
        lab = HDBSCAN(min_cluster_size=3, min_samples=2, copy=True).fit_predict(SG)
        model = np.full(n, -1)
        model[sj_idx] = merge_indistinct(SG, split_loose(SG, lab))
        # a colour cluster belongs to the model most of its frames are in (photos without a model join it)
        for v in {int(k) for k in variant if k >= 0}:
            vm = variant == v
            ms = [int(m) for m in model[vm] if m >= 0]
            if ms:
                model[vm & (model < 0)] = max(set(ms), key=ms.count)
    else:
        model = thing.copy()
    # ---- shoot context: frames shot one after another are the same item from another side, and the same
    # place from another angle (reliable times only; GPS when present)
    # Weak times (file mtime / name) are only a hypothesis: such a pair counts only if the other signals
    # agree — same background for joining two things, same thing for joining two backgrounds.
    model = _link_by_shoot(model, days, ctx["t"], None, max_gap=180, weak=ctx["tw"],
                           agree=lambda a, b: place[a] >= 0 and place[a] == place[b])
    place = _link_by_shoot(place, days, ctx["t"], ctx["gps"], max_gap=600, weak=ctx["tw"],
                           agree=lambda a, b: model[a] >= 0 and model[a] == model[b])
    thing = model

    def group(labels):
        g = {}
        for i, lab_ in enumerate(labels):
            if lab_ >= 0:
                g.setdefault(int(lab_), []).append(i)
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
        vs = {}
        for i in mem:
            vs.setdefault(int(variant[i]), []).append(i)
        variants = [{"n": len(v), "sample": sample_ids(v, 6)} for k, v in sorted(vs.items(), key=lambda x: -len(x[1]))]
        res_things.append({"id": t, "n": len(mem), "places": len(pl), "days": len(ds), "from": ds[0] if ds else "",
                           "to": ds[-1] if ds else "", "sample": sample_ids(mem), "all": [ids[i] for i in mem],
                           "variants": variants if len(variants) > 1 else []})
    # a set is a shoot day; inside — parts by thing, and the backgrounds it used as tags.
    # A frame whose date is weak (copy date, file name) is a hypothesis: it joins the reliably dated shoot
    # with the same background AND the same thing (the boat trip split over two "days" by copying).
    shoot_day = list(days)
    by_sig = {}
    for i in range(n):
        if ctx["t"][i] is not None and place[i] >= 0 and thing[i] >= 0:
            by_sig.setdefault((int(place[i]), int(thing[i])), {}).setdefault(days[i], 0)
            by_sig[(int(place[i]), int(thing[i]))][days[i]] += 1
    moved = 0
    votes = {}                                      # weak day → {reliable day: frames that point there}
    for i in range(n):
        if ctx["t"][i] is None and place[i] >= 0 and thing[i] >= 0:
            cand = by_sig.get((int(place[i]), int(thing[i])))
            if cand:
                best_day = max(cand, key=cand.get)
                if best_day != shoot_day[i]:
                    votes.setdefault(days[i], {}).setdefault(best_day, 0)
                    votes[days[i]][best_day] += 1
    # the whole weak "day" moves when most of its checkable frames point to one shoot — so frames
    # without a thing (sails, water) follow the rest of the boat trip
    for wday, v in votes.items():
        target, cnt = max(v.items(), key=lambda kv: kv[1])
        checkable = sum(1 for i in range(n) if days[i] == wday and ctx["t"][i] is None
                        and place[i] >= 0 and thing[i] >= 0)
        if cnt >= max(2, 0.5 * checkable):
            for i in range(n):
                if days[i] == wday and ctx["t"][i] is None:
                    shoot_day[i] = target
                    moved += 1
    sets = {}
    for i in range(n):
        if shoot_day[i]:
            sets.setdefault(shoot_day[i], []).append(i)
    res_sets = []
    for day, mem in sorted(sets.items()):
        if len(mem) < 2:
            continue
        parts = {}
        for i in mem:
            # -2: has a subject that occurs nowhere else yet (only this shoot); -1: no separate subject
            k = int(thing[i]) if thing[i] >= 0 else (-2 if has_subj[i] else -1)
            parts.setdefault(k, []).append(ids[i])
        bgs = sorted({int(place[i]) for i in mem if place[i] >= 0})
        res_sets.append({"day": day, "n": len(mem), "places": bgs,
                         "parts": [{"thing": k, "files": v} for k, v in sorted(parts.items(), key=lambda x: (x[0] < 0, -len(x[1])))]})
    q = ",".join("?" * min(n, 900))
    cur_events = con.execute(f"""SELECT COUNT(DISTINCT fl.label_id) FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1
                                AND fl.file_id IN ({q})""", ids[:900]).fetchone()[0]
    res = {"n": n, "computed": db.now(), "seconds": round(time.time() - t0, 1), "version": 3, "gray": gray_ok,
           "places": res_places, "things": res_things, "sets": res_sets,
           "no_place": int((place < 0).sum()), "no_thing": int(sum(1 for i in sj_idx if thing[i] < 0)),
           "uniform": n - len(sj_idx), "events_now": cur_events, "model": model_name(), "moved": moved}
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
    con.execute("DELETE FROM meta WHERE key='experiment_error'")
    db.log(con, "experiment", "patches", "", {"фото": n, "фонів": len(res_places), "речей": len(res_things),
                                               "зйомок": len(res_sets), "секунд": res["seconds"]})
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


def _link_by_shoot(labels, days, times, gps, max_gap, weak=None, agree=None):
    """Merge two clusters when, on one day, their frames alternate within max_gap seconds at least twice
    (front/back of one bag; one place from two angles) — or, for places, when frames of one day are taken
    within 300 m (GPS). Only for clusters that live mostly on that day, so long-lived models/studios
    shot side by side are not glued together."""
    import numpy as np
    labels = np.array(labels)
    n = len(labels)
    parent = {}

    def find(x):
        parent.setdefault(x, x)
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x
    on_day = {}
    for i in range(n):
        if labels[i] >= 0:
            on_day.setdefault(int(labels[i]), []).append(days[i])
    def local(k, day):
        ds = on_day.get(k, [])
        return ds and ds.count(day) >= 0.7 * len(ds)
    pairs = {}
    idx = sorted((i for i in range(n) if times[i] is not None and labels[i] >= 0), key=lambda i: times[i])
    for a, b in zip(idx, idx[1:]):
        if days[a] == days[b] and times[b] - times[a] <= max_gap and labels[a] != labels[b]:
            key = tuple(sorted((int(labels[a]), int(labels[b])))) + (days[a],)
            pairs[key] = pairs.get(key, 0) + 1
    if weak is not None and agree is not None:
        # hypothesis from a weak time, accepted only where the other signals agree (counts double the bar)
        widx = sorted((i for i in range(n) if weak[i] is not None and labels[i] >= 0), key=lambda i: weak[i])
        for a, b in zip(widx, widx[1:]):
            if days[a] == days[b] and weak[b] - weak[a] <= max_gap and labels[a] != labels[b] and agree(a, b):
                key = tuple(sorted((int(labels[a]), int(labels[b])))) + (days[a],)
                pairs[key] = pairs.get(key, 0) + 0.5
    if gps is not None:
        by_day = {}
        for i in range(n):
            if gps[i] and labels[i] >= 0:
                by_day.setdefault(days[i], []).append(i)
        for day, mem in by_day.items():
            for x in range(len(mem)):
                for y in range(x + 1, min(len(mem), x + 40)):
                    a, b = mem[x], mem[y]
                    if labels[a] != labels[b] and _km(gps[a], gps[b]) <= 0.3:
                        key = tuple(sorted((int(labels[a]), int(labels[b])))) + (day,)
                        pairs[key] = pairs.get(key, 0) + 1
    for (a, b, day), cnt in pairs.items():
        if cnt >= 2 and local(a, day) and local(b, day):
            parent[find(b)] = find(a)
    for i in range(n):
        if labels[i] >= 0:
            labels[i] = find(int(labels[i]))
    return labels


def _km(a, b):
    import math
    la1, lo1, la2, lo2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 6371 * 2 * math.asin(min(1, math.sqrt(h)))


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
