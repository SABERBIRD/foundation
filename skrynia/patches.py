"""Experiment, step 1 of docs/self-organizing.md: DINOv2 patch maps → backgrounds, things, shoots.

Nothing here changes labels or events. Every photo gets one DINOv2 pass (a vector for the whole frame and
one for every 14×14 px patch) and one on a black-and-white copy. On demand, `analyze` groups them for the
page /experiment:

- subject vs background: TokenCut (normalized cut on the photo's own patch graph) — no position, size or
  frequency rule;
- backgrounds — HDBSCAN on background vectors; things — HDBSCAN on subject vectors (colour variants),
  variants with the same b/w shape joined into models;
- shoots — communities of ONE evidence graph (time, look, same picture, folder, GPS as log-likelihood
  ratios; see `evidence`); the same graph decides which things / backgrounds are one (front and back of
  a bag, two angles of a place) — no special rule per signal;
- every step writes a trace line (groups, largest, without group, seconds) shown on the page.

Per-frame work is cached in patches/_analysis_cache.npz. Install on the user's PC (CPU is enough; the
model ~90 MB downloads on first use): pip install timm scikit-learn  (networkx is not needed).
For tests without torch: SKRYNIA_FAKE_DINO=1 — patch vectors from patch colours (pipeline check only).
Synthetic benchmark with a known answer: python -m tests.bench_patches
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
DISTINCT = 1.5             # clusters stay apart only if their centres are > 1.5× their inner spread apart
TAU = 0.2                  # TokenCut edge threshold (paper default)
FG_MAX = 0.85              # object covering > 85% of the frame = no separate subject (close-up / scene)
LOOSE = 1.6                # a cluster whose inner spread is > 1.6× the median spread is a catch-all → split
BIG_SHARE = 0.05           # … and any cluster holding > 5% of all photos is re-clustered (240 of 1800 was one background)
TOP = 4                    # containment looks at the mean of a frame's 4 best patches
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
            from . import cpu
            cpu.torch_threads(torch)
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
            pieces = sorted({int(v) for v in sub if v >= 0})
            if pieces and (sub < 0).any():
                # v4: they did belong to the catch-all — give them its nearest piece instead of dropping
                # them (one split threw 470 of 1519 frames out of every background on the synthetic data)
                cen = np.stack([X[idx[sub == v]].mean(axis=0) for v in pieces])
                cen /= np.linalg.norm(cen, axis=1, keepdims=True) + 1e-8
                lost = np.where(sub < 0)[0]
                sub[lost] = np.array(pieces)[np.argmax(X[idx[lost]] @ cen.T, axis=1)]
            for s_ in set(sub.tolist()):
                labels[idx[sub == s_]] = -1 if s_ < 0 else nxt + s_
            nxt += max(sub.max() + 1, 0)
    return labels


# ---------------------------------------------------------------- analysis
#
# v4 (2026-12-08). Per-frame work (reading the maps, TokenCut) is cached in one file, so «Перерахувати»
# only does the grouping. Every step writes a trace line (seconds, groups, largest group, frames left
# out) that the page shows, so a collapse like "2 things of 3627" can be located on real data.
# Shoots and the merging of things / backgrounds come from ONE evidence graph (see `evidence`), not from
# special rules per signal.

FEAT_VERSION = 1            # bump when the cached per-frame features change
STEPS = ["Читаю карти кадру", "Предмет і фон на кожному кадрі", "Фони", "Речі за кольором",
         "Речі в інших кадрах", "Моделі (чорно-білі карти)", "Граф доказів: зйомки",
         "Граф доказів: речі й фони зі зйомок", "Зберігаю"]


class Trace:
    """Step log for the page: what each step did to the groups, and how long it took."""

    def __init__(self, progress):
        self.rows, self.progress, self.t = [], progress, time.time()
        self.step = 0

    def begin(self, k, frac=None):
        self.step = k
        self.t = time.time()
        self.progress(k + 1, len(STEPS), STEPS[k], frac)

    def frac(self, frac):
        self.progress(self.step + 1, len(STEPS), STEPS[self.step], frac)

    def note(self, what, labels=None, **extra):
        import numpy as np
        row = {"step": what, "s": round(time.time() - self.t, 1)}
        if labels is not None:
            lab = np.asarray(labels)
            ks, cnt = np.unique(lab[lab >= 0], return_counts=True)
            row.update(groups=int(len(ks)), largest=int(cnt.max()) if len(cnt) else 0, loose=int((lab < 0).sum()))
        row.update(extra)
        self.rows.append(row)
        self.t = time.time()


def _cache_path(cfg) -> Path:
    return store_dir(cfg) / "_analysis_cache.npz"


def _frame_features(x, g):
    """TokenCut on one frame → (background vector, subject vector, b/w subject vector, has subject, mask)."""
    import numpy as np
    fg = tokencut(x)
    ok = 2 / len(fg) <= fg.mean() <= FG_MAX                    # no clear object: the whole frame is the scene
    bmask = ~fg if ok else np.ones(len(fg), bool)

    def unit(v):
        return v / (np.linalg.norm(v) + 1e-8)
    bg = unit(x[bmask].mean(axis=0))
    sj = unit(x[fg].mean(axis=0)) if ok else bg
    gs = unit(g[fg].mean(axis=0)) if (ok and g is not None) else sj
    return bg, sj, gs, bool(ok), (fg if ok else np.zeros(len(fg), bool))


def features(cfg, con, trace) -> dict:
    """All per-frame inputs of the analysis. Maps and TokenCut results are cached in one uncompressed file
    (`patches/_analysis_cache.npz`), so a re-run reads one file instead of 2 × N small ones and does not
    run TokenCut again; only new photos (or photos whose b/w map arrived since) are computed."""
    import numpy as np
    trace.begin(0)
    rows = con.execute("""SELECT f.id, f.taken_at, f.date_source, f.extra, f.dhash FROM files f
                          JOIN results r ON r.file_id=f.id
                          WHERE r.step='patches' AND r.model=? AND f.trashed_at IS NULL""", (model_name(),)).fetchall()
    folder = {}
    for r in con.execute("SELECT file_id, rel FROM origins ORDER BY id"):
        folder[r["file_id"]] = r["rel"].rsplit("/", 1)[0] if "/" in r["rel"] else ""
    old, pos = {}, {}
    cp = _cache_path(cfg)
    if cp.exists():
        try:
            z = np.load(cp, allow_pickle=False)
            if int(z["ver"]) == FEAT_VERSION and str(z["model"]) == model_name():
                old = {k: z[k] for k in ("T", "CLS", "BG", "SJ", "GS", "OK", "MASK", "GOK")}
                pos = {str(i): k for k, i in enumerate(z["ids"])}
        except Exception:                                          # broken cache: just rebuild it
            old, pos = {}, {}
    ids, todo = [], []
    for r in rows:
        if r["id"] in pos or path_of(cfg, r["id"]).exists():
            ids.append(r["id"])
    n = len(ids)
    F = {"ids": ids, "T": np.zeros((n, (SIDE // 14) ** 2, DIM), "float16"), "CLS": None,
         "BG": np.zeros((n, DIM), "float32"), "SJ": np.zeros((n, DIM), "float32"), "GS": np.zeros((n, DIM), "float32"),
         "OK": np.zeros(n, bool), "MASK": np.zeros((n, (SIDE // 14) ** 2), bool), "GOK": np.zeros(n, bool)}
    cls = [None] * n
    for k, fid in enumerate(ids):
        j = pos.get(fid)
        if j is not None and (old["GOK"][j] or not gray_path_of(cfg, fid).exists()):
            for key in ("T", "BG", "SJ", "GS", "OK", "MASK", "GOK"):
                F[key][k] = old[key][j]
            cls[k] = old["CLS"][j]
        else:
            todo.append(k)
    reused = n - len(todo)
    for c, k in enumerate(todo):
        fid = ids[k]
        with np.load(path_of(cfg, fid)) as z:
            cls[k] = z["cls"].astype("float16")
            F["T"][k] = z["tok"].astype("float16")
        g = None
        gp = gray_path_of(cfg, fid)
        if gp.exists():
            with np.load(gp) as z:
                g = z["tok"].astype("float32")
        F["BG"][k], F["SJ"][k], F["GS"][k], F["OK"][k], F["MASK"][k] = _frame_features(F["T"][k].astype("float32"), g)
        F["GOK"][k] = g is not None
        if c % 50 == 0:
            trace.frac(c / max(1, len(todo)))
    dims = {len(v) for v in cls if v is not None}
    F["CLS"] = (np.stack(cls).astype("float32") if n and len(dims) == 1 else np.zeros((n, 1), "float32"))
    if todo:
        tmp = cp.with_suffix(".tmp")
        cp.parent.mkdir(parents=True, exist_ok=True)
        with open(tmp, "wb") as fh:
            np.savez(fh, ver=FEAT_VERSION, model=model_name(), ids=np.array(ids, dtype="U64"),
                     CLS=F["CLS"].astype("float16"), **{k: F[k] for k in ("T", "BG", "SJ", "GS", "OK", "MASK", "GOK")})
        os.replace(tmp, cp)
    # context of every frame: day, reliable / weak time, GPS, folder, dHash
    by_id = {r["id"]: r for r in rows}
    F["days"], F["t"], F["tw"], F["gps"], F["folder"], F["dhash"] = [], [], [], [], [], []
    for fid in ids:
        r = by_id[fid]
        F["days"].append((r["taken_at"] or "")[:10])
        reliable = r["date_source"] in ("exif", "video", "user") and r["taken_at"]
        weak = r["date_source"] in ("mtime", "filename", "document", "import") and r["taken_at"]
        F["t"].append(_seconds(r["taken_at"]) if reliable else None)
        F["tw"].append(_seconds(r["taken_at"]) if weak else None)
        ex = json.loads(r["extra"] or "{}")
        F["gps"].append(tuple(ex["gps"]) if ex.get("gps") else None)
        F["folder"].append(folder.get(fid, ""))
        F["dhash"].append(r["dhash"])
    trace.note("карти кадру", None, frames=n, cached=reused, computed=len(todo))
    return F


def _seconds(iso):
    from datetime import datetime
    return datetime.fromisoformat(iso[:19]).timestamp()


def _unit_rows(X):
    import numpy as np
    return X / (np.linalg.norm(X, axis=1, keepdims=True) + 1e-8)


def _hdbscan(X, mcs, ms=2):
    from sklearn.cluster import HDBSCAN
    return HDBSCAN(min_cluster_size=mcs, min_samples=ms, copy=True).fit_predict(X)


def contain(T, labels, masks, ok, trace=None):
    """A thing is also found as a small part of other frames (a red bag on a person in a grey city).
    Prototype of a thing = mean of its members' object patches; a frame contains it when its TOP best
    patches are, on average, as close to the prototype as a TYPICAL member's (median). v3 used the single
    best patch: the maximum over 256 noisy patches is high for almost any leather bag, so different bags
    "contained" each other (synthetic: 23 wrong absorptions); 4 patches is still a small bag on a person.

    v4 fixes, after "2 things of 3627":
    - all prototypes are scored in one pass (chunk @ [D, K]) instead of converting the whole archive
      float16 → float32 once per thing (that loop was most of the 200 s);
    - competition: a loose frame goes to the thing it matches best, not to the first (largest) one;
    - a prototype found in far more frames than it has members is generic (leather, a white table):
      it absorbs nothing;
    - whole clusters are not absorbed any more (see below)."""
    import numpy as np
    labels = np.array(labels)
    n = len(labels)
    ks = [int(k) for k in np.unique(labels[labels >= 0]) if (labels == k).sum() >= 3]
    if not ks:
        return labels
    P = []
    for k in ks:
        mem = np.where(labels == k)[0][:60]
        pv = np.concatenate([T[i][masks[i]] for i in mem if masks[i].any()] or [T[mem[0]]]).astype("float32")
        P.append(pv.mean(axis=0))
    P = _unit_rows(np.stack(P))                                   # [K, D]
    K = len(ks)
    S = np.empty((n, K), "float32")
    chunk = max(8, int(3e7 // (T.shape[1] * K)))
    for s_ in range(0, n, chunk):
        sim = T[s_:s_ + chunk].astype("float32") @ P.T                      # [c, patches, K]
        S[s_:s_ + chunk] = np.partition(sim, -TOP, axis=1)[:, -TOP:].mean(axis=1)
        if trace and s_ % (chunk * 8) == 0:
            trace.frac(s_ / n)
    own = np.array([np.median(S[labels == k, c]) for c, k in enumerate(ks)], "float32")
    R = S >= own[None, :]                                          # frame contains thing c
    size = np.array([(labels == k).sum() for k in ks])
    generic = R.sum(axis=0) > np.maximum(3 * size, BIG_SHARE * n)
    margin = S / (own[None, :] + 1e-8)
    margin[:, generic] = 0
    # Whole clusters are no longer absorbed (v2/v3 did, when ≥ 70% of a cluster's frames "contained"
    # another thing): when TokenCut takes part of the background for the object, a prototype carries that
    # background, and every thing shot on it was swallowed (the synthetic check: 28 absorptions, almost
    # all wrong, all on one shared background). Joining clusters is left to the b/w model step and to
    # the evidence graph. Only single frames without a thing are placed here.
    target = {}
    out = labels.copy()
    for k in ks:
        t = k
        seen = set()
        while t in target and t not in seen:                       # follow to the final owner
            seen.add(t)
            t = target[t]
        out[labels == k] = t
    # loose frames with a subject: to the thing they match best, if they match it at all
    loose = np.where((labels < 0) & np.asarray(ok))[0]
    if len(loose):
        best = np.argmax(margin[loose], axis=1)
        hit = margin[loose, best] >= 1.0
        for i, b in zip(loose[hit], best[hit]):
            t = ks[b]
            while t in target:
                t = target[t]
            out[i] = t
    if trace:
        trace.note("речі: пошук в інших кадрах", out, prototypes=K, generic=int(generic.sum()),
                   absorbed=len(target), frames_added=int((labels < 0).sum() - (out < 0).sum()))
    return out


def merge_indistinct(X, labels, big=None):
    """Sibling distinctness (docs/self-organizing.md, point 3): two clusters stay apart only if their centres
    are clearly further apart than their members are from their own centres.

    v4: one pass over the clusters AS THEY ARE (no recomputation after each merge) and only mutual nearest
    pairs. The old loop merged the closest pair, recomputed, and repeated: every merge made the cluster
    looser, a looser cluster passed the test against more neighbours, and the things rolled into a snowball
    (the likely cause of "2 things" / "20 things"). It also glued back the pieces split_loose had just
    separated. A merge that would create a cluster bigger than `big` is skipped."""
    import numpy as np
    labels = np.array(labels)
    ks = [int(k) for k in np.unique(labels[labels >= 0])]
    if len(ks) < 2:
        return labels
    cen = _unit_rows(np.stack([X[labels == k].mean(axis=0) for k in ks]))
    spread = np.array([1.0 - float((X[labels == k] @ cen[c]).mean()) for c, k in enumerate(ks)])
    size = np.array([(labels == k).sum() for k in ks])
    between = 1.0 - cen @ cen.T
    np.fill_diagonal(between, np.inf)
    near = np.argmin(between, axis=1)
    for a in range(len(ks)):
        b = int(near[a])
        if a < b and near[b] == a:
            scale = np.sqrt(max(spread[a], 1e-6) * max(spread[b], 1e-6))   # both clusters' own spread
            if between[a, b] <= DISTINCT * scale + 1e-3 and (big is None or size[a] + size[b] <= big):
                labels[labels == ks[b]] = ks[a]
    return labels


def _groups(X, mcs, name, trace, big):
    lab = _hdbscan(X, mcs)
    trace.note(name + ": HDBSCAN", lab)
    lab = split_loose(X, lab)
    trace.note(name + ": розбиття «смітників»", lab)
    lab = merge_indistinct(X, lab, big)
    trace.note(name + ": злиття нерозрізнених", lab)
    return lab


# ---------------------------------------------------------------- grouping without chains
#
# Reusable beyond the experiment: whatever graph says "how likely are these two together", the step that
# turns it into groups must not chain. Single linkage (HDBSCAN with min_samples=1, union-find over passing
# pairs) joins A and Z because A~B, B~C, … Y~Z, although A and Z have nothing in common. Seen on the first
# real run of v4 (4617 photos): one "shoot" of 1205 saved pictures, one "thing" of exactly the size cap
# (230 = 5%: patterns, sketches, a mask, wallets). Two rules, both from the definition of a group:
#   strict_groups  — every pair inside a group passes (complete linkage): for things / models / labels,
#                    where one bad pair means a wrong group;
#   split_chains   — the pairs inside a group are, on average, more likely together than not (average
#                    linkage): for shoots / sessions, where frames at the two ends of a long day may be
#                    weakly tied but the whole is dense.


def strict_groups(D, t):
    """Groups of items where EVERY pair has distance ≤ t (complete linkage). D: square, symmetric, ≥ 0.
    Returns a label per item (0 … k−1)."""
    import numpy as np
    from scipy.cluster.hierarchy import fcluster, linkage
    from scipy.spatial.distance import squareform
    n = len(D)
    if n < 2:
        return np.zeros(n, int)
    D = np.maximum(np.asarray(D, "float64"), np.asarray(D, "float64").T)
    np.fill_diagonal(D, 0.0)
    return fcluster(linkage(squareform(np.clip(D, 0, None), checks=False), "complete"), t=t, criterion="distance") - 1


def split_chains(P, lab, min_mean=None):
    """Re-cut groups that are chains, not groups. P: n × n probability "together"; lab: label per item
    (−1 = none). A group whose mean internal P is below `min_mean` (CHAIN) is cut by average linkage at
    P = 0.5, so every piece is on average more likely together than not; single leftovers get −1.
    Returns (labels, number of groups cut)."""
    import numpy as np
    from scipy.cluster.hierarchy import fcluster, linkage
    from scipy.spatial.distance import squareform
    min_mean = CHAIN if min_mean is None else min_mean
    lab = np.array(lab)
    nxt = int(lab.max()) + 1 if len(lab) else 0
    cut = 0
    for k in [int(k) for k in np.unique(lab[lab >= 0])]:
        mem = np.where(lab == k)[0]
        if len(mem) < 3:
            continue
        sub = P[np.ix_(mem, mem)].astype("float64")
        if (sub.sum() - np.trace(sub)) / (len(mem) * (len(mem) - 1)) >= min_mean:
            continue
        D = 1.0 - (sub + sub.T) / 2
        np.fill_diagonal(D, 0.0)
        parts = fcluster(linkage(squareform(np.clip(D, 0, 1), checks=False), "average"), t=0.5, criterion="distance")
        cut += 1
        first = parts[0]
        for c in np.unique(parts):
            idx = mem[parts == c]
            if len(idx) < 2:
                lab[idx] = -1
            elif c == first:
                lab[idx] = k
            else:
                lab[idx] = nxt
                nxt += 1
    return lab, cut


# ---------------------------------------------------------------- evidence graph
#
# One graph for all signals (user's principle, HANDOFF 2026-12-08): frames are nodes, the weight of an
# edge is the probability that two frames belong to one shoot. Every signal adds its log-likelihood ratio
# (LLR) — positive when it speaks for "same shoot", negative when against, 0 when unknown — and
# P = sigmoid(PRIOR + ΣLLR). No signal has a rule of its own; a weak signal simply has a small weight:
#   time      reliable times: +7 at seconds apart, +4.5 at an hour, ≈0 at ~18 h, −7 at a month (TIME_*);
#             weak times (file mtime, name) count 0.3 of that and never more than +0.5: a copy date
#             says "about this day", not "this moment" (website sets copied a second apart are still
#             different shoots), so it neither joins nor splits much on its own;
#   look      whole-frame DINOv2 similarity, by percentile within this archive (scale-free):
#             median → −1, 97th → 0, 99th → +2.5, 99.5th → +5, 99.95th → +6;
#   same photo near-identical dHash (≤ 6 bits of 64) → +8: the same picture is the same shoot whatever
#             its dates say (the boat trip found on two "days");
#   folder    same folder +1.5, different −1.5 (sets saved for a website sit in their own folders; a
#             shoot sorted into two folders is still held together by its reliable times);
#   GPS       both known: ≤ 300 m → +1.5, > 20 km → −3.
# Shoots = HDBSCAN on distance 1 − P (stability picks the granularity). User decisions will enter as
# LLR ±∞ (cannot-link / must-link) once the experiment can take them.

PRIOR = -3.0
# time gap → LLR, on log10(1 + seconds): 0 s +7, 10 min +6, 1 h +4.5, 4 h +3, 12 h +1, 2 days −2,
# a week −5, a month and more −7 (a product shoot with 10-minute pauses between bags is one shoot)
TIME_X = [0.0, 2.78, 3.56, 4.16, 4.64, 5.24, 5.78, 6.41]
TIME_LLR = [7.0, 6.0, 4.5, 3.0, 1.0, -2.0, -5.0, -7.0]
FOLDER_LLR = 1.5            # same folder +1.5, different folder −1.5
WEAK_MAX = 0.5              # the most a weak time can say for "same shoot"
CHAIN = 0.3                 # a group whose pairs are on average less likely together than this is a chain
CERTAIN = 0.95              # above this P the graph does not rank pairs any further (see shoots_from)


def _quantiles(S, qs, rng):
    import numpy as np
    n = len(S)
    a = rng.integers(0, n, 200_000)
    b = rng.integers(0, n, 200_000)
    keep = a != b
    return np.quantile(S[a[keep], b[keep]], qs)


def evidence(F, trace=None):
    """n × n matrix P(same shoot) from every signal, built row block by row block (memory ~ n² × 4 bytes)."""
    import numpy as np
    n = len(F["ids"])
    rng = np.random.default_rng(1)
    C = _unit_rows(F["CLS"].astype("float32"))
    S = C @ C.T
    q = _quantiles(S, [0.5, 0.97, 0.99, 0.995, 0.9995], rng)
    xp = list(q)
    for i in range(1, len(xp)):                                   # strictly increasing for np.interp
        xp[i] = max(xp[i], xp[i - 1] + 1e-6)
    ta = np.array([t if t is not None else (w if w is not None else np.nan) for t, w in zip(F["t"], F["tw"])])
    rel = np.array([t is not None for t in F["t"]])
    folders = {f: k for k, f in enumerate(sorted(set(F["folder"])))}
    fo = np.array([folders[f] if f else -1 for f in F["folder"]])
    dh = np.array([int(d, 16) if d else 0 for d in F["dhash"]], dtype=np.uint64)
    has_dh = np.array([bool(d) for d in F["dhash"]])
    gps = F["gps"]
    gi = [i for i in range(n) if gps[i]]
    lat = np.radians(np.array([gps[i][0] for i in gi])) if gi else None
    lon = np.radians(np.array([gps[i][1] for i in gi])) if gi else None
    gpos = {i: k for k, i in enumerate(gi)}
    P = np.empty((n, n), "float32")
    block = 512
    for s0 in range(0, n, block):
        s1 = min(n, s0 + block)
        L = np.interp(S[s0:s1], xp, [-1.0, 0.0, 2.5, 5.0, 6.0]).astype("float32")
        gap = np.abs(ta[s0:s1, None] - ta[None, :])
        lt = np.interp(np.log10(1.0 + gap), TIME_X, TIME_LLR)
        both = rel[s0:s1, None] & rel[None, :]
        # a weak time (copy date, file name) only knows the day, not the moment: files copied a second
        # apart can come from different shoots — so at most +0.5, and 0.3 of the penalty
        lt = np.where(both, lt, np.clip(0.3 * lt, None, WEAK_MAX))
        L += np.nan_to_num(lt, nan=0.0).astype("float32")
        known = (fo[s0:s1, None] >= 0) & (fo[None, :] >= 0)
        L += np.where(known, np.where(fo[s0:s1, None] == fo[None, :], FOLDER_LLR, -FOLDER_LLR), 0.0).astype("float32")
        if has_dh.any():
            ham = _popcount(dh[s0:s1, None] ^ dh[None, :])
            dup = (ham <= 6) & has_dh[s0:s1, None] & has_dh[None, :]
            L += np.where(dup, 8.0, 0.0).astype("float32")
        P[s0:s1] = 1.0 / (1.0 + np.exp(-(PRIOR + L)))
        if trace:
            trace.frac(0.6 * s1 / n)
    if gi:                                                         # GPS only where both frames have it
        gi_a = np.array(gi)
        for s0 in range(0, len(gi), block):
            s1 = min(len(gi), s0 + block)
            dlat = lat[s0:s1, None] - lat[None, :]
            dlon = lon[s0:s1, None] - lon[None, :]
            h = np.sin(dlat / 2) ** 2 + np.cos(lat[s0:s1, None]) * np.cos(lat[None, :]) * np.sin(dlon / 2) ** 2
            km = 6371 * 2 * np.arcsin(np.sqrt(np.clip(h, 0, 1)))
            add = np.where(km <= 0.3, 1.5, np.where(km > 20, -3.0, 0.0))
            sub = P[np.ix_(gi_a[s0:s1], gi_a)]
            logit = np.log(np.clip(sub, 1e-7, 1 - 1e-7) / np.clip(1 - sub, 1e-7, 1))
            P[np.ix_(gi_a[s0:s1], gi_a)] = 1.0 / (1.0 + np.exp(-(logit + add)))
    np.fill_diagonal(P, 1.0)
    del gpos
    return P


def _popcount(x):
    """Bits set in every uint64 (numpy < 2.0 has no bitwise_count)."""
    import numpy as np
    if hasattr(np, "bitwise_count"):
        return np.bitwise_count(x)
    b = np.ascontiguousarray(x).view(np.uint8).reshape(x.shape + (8,))
    return np.unpackbits(b, axis=-1).sum(axis=-1)


def shoots_from(P, trace=None):
    """Shoots = HDBSCAN communities of the evidence graph (distance 1 − P); a frame left alone joins the
    shoot it most probably belongs to (P ≥ 0.5 to one of its frames), otherwise it stays on its own."""
    import numpy as np
    from sklearn.cluster import HDBSCAN
    # Distances below 1 − CERTAIN are made equal: HDBSCAN's stability is measured in 1/distance, so
    # without a floor two bursts 5 s apart inside one shoot look "infinitely" denser than the shoot and
    # the shoot falls apart into its bursts (382 shoots for 71 on the synthetic archive).
    D = np.maximum(1.0 - P, 1.0 - CERTAIN).astype("float64")
    np.fill_diagonal(D, 0.0)
    lab = HDBSCAN(min_cluster_size=2, min_samples=1, metric="precomputed", copy=False).fit_predict(D)
    del D
    # split_chains is NOT applied here yet: with hand-set weights, a set dated only by file mtime (3 frames,
    # minutes apart) also has mean P < CHAIN and was cut to single frames (tests/test_patches). The cut is
    # right only once the weights are learned per archive (docs/fusion-graph.md); until then shoots stay v4.
    cut = 0
    lone = np.where(lab < 0)[0]
    inside = np.where(lab >= 0)[0]
    if len(lone) and len(inside):
        sub = P[np.ix_(lone, inside)]
        j = np.argmax(sub, axis=1)
        ok = sub[np.arange(len(lone)), j] >= 0.5
        lab[lone[ok]] = lab[inside[j[ok]]]
    if trace:
        trace.note("зйомки: спільноти графа", lab, chains_split=cut)
    return lab


def merge_by_graph(labels, shoot, P, order_t, mode, trace=None, name="", big=None):
    """Merge two thing / background clusters when the evidence graph ties them together as tightly as it
    ties each of them to itself — decided on the graph, without a rule per signal.

    "alternate" (things and backgrounds): edges = consecutive frames of one shoot in time order, weight P.
      Front and back of one bag alternate, so in the shoots where both appear most of each cluster's
      edges cross to the other; two bags shot one after another share one edge. Merge when, in the
      shoots they share, the crossing weight is at least half of the edge weight of EACH cluster.
      (Risk to watch on real data: two different bags shot strictly in turn would be glued too.)
    backgrounds ("together"): edges = all pairs inside one shoot, weight P (time, look, GPS). Two angles of
      one place in one shoot merge when the clusters meet mostly in shared shoots (≥ half of each
      cluster's frames) and are linked there nearly as strongly (≥ 0.9×) as inside themselves; a studio
      used on many days is mostly in other shoots, so it does not swallow a local background."""
    import numpy as np
    labels = np.array(labels)
    n = len(labels)
    by_shoot = {}
    for i in range(n):
        if shoot[i] >= 0 and labels[i] >= 0:
            by_shoot.setdefault(int(shoot[i]), []).append(i)
    deg, cut, hops = {}, {}, {}
    if mode == "alternate":
        for mem in by_shoot.values():
            mem = sorted(mem, key=lambda i: (order_t[i] if order_t[i] is not None else 0, i))
            for a, b in zip(mem, mem[1:]):
                w = float(P[a, b])
                ka, kb = int(labels[a]), int(labels[b])
                deg[ka] = deg.get(ka, 0) + w
                deg[kb] = deg.get(kb, 0) + w
                if ka != kb:
                    key = (min(ka, kb), max(ka, kb))
                    cut[key] = cut.get(key, 0) + w
                    hops[key] = hops.get(key, 0) + 1
        # weight of each cluster's edges in the shoots it shares with the other one
        shared_deg = {}
        for mem in by_shoot.values():
            mem = sorted(mem, key=lambda i: (order_t[i] if order_t[i] is not None else 0, i))
            here = {}
            for a, b in zip(mem, mem[1:]):
                w = float(P[a, b])
                for k in (int(labels[a]), int(labels[b])):
                    here[k] = here.get(k, 0) + w
            ks_ = sorted(here)
            for x in range(len(ks_)):
                for y in range(x + 1, len(ks_)):
                    key = (ks_[x], ks_[y])
                    if key in cut:
                        da, db = shared_deg.get(key, (0, 0))
                        shared_deg[key] = (da + here[ks_[x]], db + here[ks_[y]])
        # alternation means going there AND back (≥ 2 crossings); one step from bag A to bag B is not it
        pairs = [(a, b) for (a, b), w in sorted(cut.items(), key=lambda kv: -kv[1])
                 if hops[(a, b)] >= 2 and w >= 0.5 * shared_deg[(a, b)][0] and w >= 0.5 * shared_deg[(a, b)][1]]
    else:
        size = {int(k): int((labels == k).sum()) for k in np.unique(labels[labels >= 0])}
        within, between, cover = {}, {}, {}
        for mem in by_shoot.values():
            mem = np.array(mem)
            ks = labels[mem]
            for k in np.unique(ks):
                mk = mem[ks == k]
                if len(mk) > 1:
                    blk = P[np.ix_(mk, mk)]
                    s_, c_ = within.get(int(k), (0.0, 0))
                    within[int(k)] = (s_ + float(blk.sum() - len(mk)), c_ + len(mk) * (len(mk) - 1))
            uk = [int(k) for k in np.unique(ks)]
            for x in range(len(uk)):
                for y in range(x + 1, len(uk)):
                    a, b = uk[x], uk[y]
                    ma, mb = mem[ks == a], mem[ks == b]
                    s_, c_ = between.get((a, b), (0.0, 0))
                    between[(a, b)] = (s_ + float(P[np.ix_(ma, mb)].sum()), c_ + len(ma) * len(mb))
                    ca, cb = cover.get((a, b), (0, 0))
                    cover[(a, b)] = (ca + len(ma), cb + len(mb))
        pairs = []
        for (a, b), (s_, c_) in between.items():
            ca, cb = cover[(a, b)]
            if ca < 0.5 * size[a] or cb < 0.5 * size[b] or not c_:
                continue
            wa = within.get(a, (1.0, 1))
            wb = within.get(b, (1.0, 1))
            own = min(wa[0] / max(1, wa[1]), wb[0] / max(1, wb[1]))
            if s_ / c_ >= 0.9 * own:
                pairs.append((a, b))
    parent = {}

    def find(x):
        parent.setdefault(x, x)
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x
    size = {int(k): int((labels == k).sum()) for k in np.unique(labels[labels >= 0])}
    done = 0
    for a, b in pairs:                                  # strongest first; never above `big`
        ra, rb = find(a), find(b)
        if ra != rb and (big is None or size[ra] + size[rb] <= big):
            parent[rb] = ra
            size[ra] += size[rb]
            done += 1
    for i in range(n):
        if labels[i] >= 0:
            labels[i] = find(int(labels[i]))
    if trace:
        trace.note(name, labels, merges=done)
    return labels


def analyze(cfg, con, progress=lambda *_: None) -> dict:
    """Backgrounds, things (models with colour variants) and shoots from the patch maps.
    Stored in meta 'experiment' for the page. progress(step, steps, text, fraction or None)."""
    t0 = time.time()
    trace = Trace(progress)
    F = features(cfg, con, trace)
    n = len(F["ids"])
    if n < 8:
        res = {"n": n, "computed": db.now(), "note": "замало фото з картами кадру"}
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
        con.commit()
        return res
    res = compute(F, trace)
    res.update(n=n, computed=db.now(), seconds=round(time.time() - t0, 1), model=model_name(), trace=trace.rows)
    q = ",".join("?" * min(n, 900))
    res["events_now"] = con.execute(f"""SELECT COUNT(DISTINCT fl.label_id) FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                        WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1
                                        AND fl.file_id IN ({q})""", F["ids"][:900]).fetchone()[0]
    trace.begin(8)
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment', ?)", (db.dumps(res),))
    con.execute("DELETE FROM meta WHERE key='experiment_error'")
    db.log(con, "experiment", "patches", "", {"фото": n, "фонів": len(res["places"]), "речей": len(res["things"]),
                                               "зйомок": len(res["sets"]), "секунд": res["seconds"]})
    con.commit()
    return res


def compute(F, trace) -> dict:
    """The grouping itself (no database): F from `features`."""
    import numpy as np
    n = len(F["ids"])
    T, OK = F["T"], F["OK"]
    big = max(32, int(BIG_SHARE * n))
    trace.begin(1)
    trace.note("предмет і фон", None, with_subject=int(OK.sum()), whole_scene=int(n - OK.sum()))
    trace.begin(2)
    place = _groups(F["BG"], 4, "фони", trace, big)
    trace.begin(3)
    sj_idx = np.where(OK)[0]
    thing = np.full(n, -1)
    if len(sj_idx) >= 6:
        thing[sj_idx] = _groups(F["SJ"][sj_idx], 3, "речі (колір)", trace, big)
    trace.begin(4)
    thing = contain(T, thing, F["MASK"], OK, trace)
    variant = thing.copy()
    trace.begin(5)
    gray_ok = bool(F["GOK"].mean() >= 0.8)
    model = models_from_variants(F["GS"], variant, big, trace) if gray_ok else thing.copy()
    trace.begin(6)
    P = evidence(F, trace)
    shoot = shoots_from(P, trace)
    trace.begin(7)
    order_t = [t if t is not None else w for t, w in zip(F["t"], F["tw"])]
    model = merge_by_graph(model, shoot, P, order_t, "alternate", trace, "речі: перед і зад однієї зйомки", big)
    place = merge_by_graph(place, shoot, P, order_t, "alternate", trace, "фони: ракурси одного місця", big)
    thing = model
    return _result(F, place, thing, variant, shoot, OK, gray_ok)


def models_from_variants(GS, variant, big, trace=None):
    """Model = colour variants with the same shape. Each colour cluster gets the mean of its frames'
    black-and-white subject vectors (averaging removes most of the per-frame noise and background bleed);
    two variants are one model when these means are as close as the frames of each variant are to their
    own mean. Pairs are joined closest first, never above `big` frames.

    v3 clustered single FRAMES on the b/w vectors instead; without colour every leather bag looks alike,
    and on the synthetic archive that gave 3 "models", the largest with 922 of 1163 frames — the same
    collapse the user saw (2 things of 3627). Working on variant means keeps a model from ever being
    smaller than a colour variant and from being made of unrelated single frames."""
    import numpy as np
    variant = np.asarray(variant)
    ks = [int(k) for k in np.unique(variant[variant >= 0])]
    model = variant.copy()
    if len(ks) < 2:
        return model
    cen = _unit_rows(np.stack([GS[variant == k].mean(axis=0) for k in ks]))
    spread = np.array([max(1e-6, 1.0 - float((GS[variant == k] @ cen[c]).mean())) for c, k in enumerate(ks)])
    size = np.array([int((variant == k).sum()) for k in ks])
    # distance in units of "as far apart as their own frames": ≤ 1 = indistinct. Every pair of variants in
    # a model must pass (strict_groups); v4 joined passing pairs by union-find and chained up to the cap.
    R = (1.0 - cen @ cen.T) / (DISTINCT * np.sqrt(spread[:, None] * spread[None, :]))
    grp = strict_groups(R, 1.0)
    joined = 0
    for g in np.unique(grp):
        cs = np.where(grp == g)[0]
        if len(cs) < 2 or size[cs].sum() > big:            # too big to be one model: keep the variants
            continue
        for c in cs[1:]:
            model[variant == ks[c]] = ks[cs[0]]
        joined += len(cs) - 1
    if trace:
        trace.note("моделі: варіанти з однаковою формою (ч/б)", model, variants=len(ks), joined=joined)
    return model


def _result(F, place, thing, variant, shoot, OK, gray_ok) -> dict:
    """Result for the page: groups keep member INDICES into `ids` (the page and the file card resolve them)."""
    import numpy as np
    ids, days = F["ids"], F["days"]
    n = len(ids)

    def group(labels):
        g = {}
        for i, lab_ in enumerate(labels):
            if lab_ >= 0:
                g.setdefault(int(lab_), []).append(i)
        return g

    def span(mem):
        ds = sorted({days[i] for i in mem if days[i]})
        return (ds[0], ds[-1], len(ds)) if ds else ("", "", 0)
    # stable, human-sized numbers: biggest first, numbered from 1
    places = sorted(group(place).items(), key=lambda x: -len(x[1]))
    things = sorted(group(thing).items(), key=lambda x: -len(x[1]))
    pnum = {k: c + 1 for c, (k, _) in enumerate(places)}
    tnum = {k: c + 1 for c, (k, _) in enumerate(things)}
    bg_of = [pnum.get(int(place[i]), 0) for i in range(n)]
    th_of = [tnum.get(int(thing[i]), 0) for i in range(n)]
    shoots = group(shoot)
    # a shoot is named by its date: the most common reliable day, else the most common day
    def shoot_day(mem):
        rel = [days[i] for i in mem if F["t"][i] is not None and days[i]]
        pool = rel or [days[i] for i in mem if days[i]]
        return max(set(pool), key=pool.count) if pool else ""
    order = sorted(shoots.items(), key=lambda x: (shoot_day(x[1]), -len(x[1])))
    snum = {k: c + 1 for c, (k, _) in enumerate(order)}
    sh_of = [snum.get(int(shoot[i]), 0) for i in range(n)]
    shoot_count = {}
    for i in range(n):
        if sh_of[i]:
            shoot_count.setdefault(th_of[i], set()).add(sh_of[i])
    res_places = []
    for k, mem in places:
        a, b, nd = span(mem)
        ts = sorted({th_of[i] for i in mem if th_of[i]})
        res_places.append({"id": pnum[k], "n": len(mem), "days": nd, "from": a, "to": b, "m": mem,
                           "shoots": sorted({sh_of[i] for i in mem if sh_of[i]}), "things": ts})
    res_things = []
    for k, mem in things:
        a, b, nd = span(mem)
        vs = {}
        for i in mem:
            vs.setdefault(int(variant[i]), []).append(i)
        variants = [v for _, v in sorted(vs.items(), key=lambda x: -len(x[1]))]
        res_things.append({"id": tnum[k], "n": len(mem), "places": len({bg_of[i] for i in mem if bg_of[i]}),
                           "days": nd, "from": a, "to": b, "m": mem, "variants": variants if len(variants) > 1 else [],
                           "shoots": sorted({sh_of[i] for i in mem if sh_of[i]})})
    res_sets = []
    for k, mem in order:
        mem = sorted(mem, key=lambda i: (F["t"][i] or F["tw"][i] or 0, i))
        parts = {}
        for i in mem:
            # thing number; -2: a subject seen only here (no group yet); -1: no separate subject
            key = th_of[i] if th_of[i] else (-2 if OK[i] else -1)
            parts.setdefault(key, []).append(i)
        a, b, nd = span(mem)
        res_sets.append({"id": snum[k], "day": shoot_day(mem), "from": a, "to": b, "days": nd, "n": len(mem),
                         "weak": sum(1 for i in mem if F["t"][i] is None),
                         "places": sorted({bg_of[i] for i in mem if bg_of[i]}),
                         "parts": [{"thing": t, "m": v} for t, v in sorted(parts.items(), key=lambda x: (x[0] < 0, -len(x[1])))]})
    return {"version": 4, "gray": gray_ok, "ids": ids, "bg_of": bg_of, "thing_of": th_of, "shoot_of": sh_of,
            "variant_of": [int(v) for v in variant], "places": res_places, "things": res_things, "sets": res_sets,
            "no_place": int(sum(1 for x in bg_of if not x)), "no_thing": int(sum(1 for i in range(n) if OK[i] and not th_of[i])),
            "uniform": int(n - int(np.sum(OK))), "no_shoot": int(sum(1 for x in sh_of if not x))}


def cached(con) -> dict | None:
    row = con.execute("SELECT value FROM meta WHERE key='experiment'").fetchone()
    return json.loads(row[0]) if row else None
