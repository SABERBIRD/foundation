"""Synthetic benchmark for the experiment analysis (not a unit test; no torch, no photos).

Builds patch maps with a KNOWN answer and the traps seen on real data: every product is leather (a
shared direction in feature space, so a mean "prototype" looks a bit like every bag), studio backgrounds
are reused for months, front and back of one bag alternate, colour variants of one model, a trip whose
copy has a weak date (file mtime) months later, and one-off shoots. Prints the step trace, timings and
scores against the truth.

    python -m tests.bench_patches            # 4600 frames
    python -m tests.bench_patches 1500 old   # also run the pre-v4 code (git show a36fb07:skrynia/patches.py)
"""

import sys
import time

import numpy as np

D, NP = 96, 256
MOVE = float(__import__("os").environ.get("BENCH_MOVE", "0"))   # share of outings that move between places
BLEED = float(__import__("os").environ.get("BENCH_BLEED", "0"))  # background colour/light leaking into the object
NOISE = float(__import__("os").environ.get("BENCH_NOISE", "0.12"))              # per patch; ≈ unit norm, so patches of one object have cosine ≈ 0.5 (DINOv2-like)


def unit(v):
    return v / (np.linalg.norm(v, axis=-1, keepdims=True) + 1e-8)


def make(n_target=4600, seed=5):
    rng = np.random.default_rng(seed)
    leather = unit(rng.normal(size=D))
    studio = unit(rng.normal(size=D))
    n_bg, n_model = 40, 80
    bgs = unit(0.8 * studio * (rng.random((n_bg, 1)) < 0.5) + rng.normal(size=(n_bg, D)))
    shape = rng.normal(size=(n_model, D))
    # gray: cut, seams, shape. BENCH_GRAY > 1.1 makes all bags look alike without colour (the real risk)
    models = unit(float(__import__("os").environ.get("BENCH_GRAY", "1.1")) * leather + shape)
    colours = [unit(1.1 * leather + shape[m] + 0.7 * rng.normal(size=(rng.integers(1, 4), D))) for m in range(n_model)]
    back = unit(models + 0.9 * rng.normal(size=(n_model, D)))                       # the other side of a bag
    frames = []                                    # (bg, model, variant, view, shoot, time, reliable, dupof)
    t = 1.6e9
    shoot = 0
    while len(frames) < n_target:
        shoot += 1
        t += rng.integers(1, 20) * 86400 + rng.integers(0, 6 * 3600)
        kind = rng.random()
        if kind < 0.7:                             # product shoot: a reused studio, several models
            bg = int(rng.integers(0, 12))
            items = rng.choice(n_model, size=rng.integers(1, 6), replace=False)
        else:                                      # outing: a new place, maybe one bag on a person
            bg = int(rng.integers(12, n_bg))
            items = rng.choice(n_model, size=1)
        # BENCH_MOVE: in this share of outings one bag is carried from place to place (grass, stone, a
        # bench …) and shot on every spot — the real 60-frame shoot split into 11 "things" by background
        moving = MOVE > 0 and kind >= 0.7 and rng.random() < MOVE
        tt = t
        for m in items:
            v = int(rng.integers(0, len(colours[m])))
            k = int(rng.integers(3, 16)) if not moving else int(rng.integers(20, 50))
            two_sides = rng.random() < 0.4
            spots = [bg] + [int(x) for x in rng.integers(12, n_bg, size=3)] if moving else [bg]
            for j in range(k):
                tt += rng.integers(5, 60)
                b = spots[min(len(spots) - 1, j * len(spots) // k)]
                frames.append((b, int(m), v, int(two_sides and j % 2), shoot, tt, True, -1))
            tt += rng.integers(60, 900)
    # BENCH_WEAK=0.6: the last 60% of the shoots were saved without EXIF (website sets): their only date
    # is the copy time — one day, a second apart, in file order (the real archive looks like this)
    weak_share = float(__import__("os").environ.get("BENCH_WEAK", "0"))
    if weak_share:
        cut = shoot * (1 - weak_share)
        copy_t = frames[-1][5] + 30 * 86400
        for i, f in enumerate(frames):
            if f[4] > cut:
                frames[i] = f[:5] + (copy_t + i, False, -1)
    # BENCH_DUMP=N: a folder of N saved pictures (screenshots, pictures of people) with one copy date
    # and no product; a few people repeat. The real archive had 1205 of these glued into one "shoot".
    dump = int(__import__("os").environ.get("BENCH_DUMP", "0"))
    if dump:
        copy_t = frames[-1][5] + 60 * 86400
        for j in range(dump):
            person = int(rng.integers(0, max(1, dump // 6)))
            shoot += 1
            frames.append((int(rng.integers(12, n_bg)), -1 - person, 0, 0, shoot, copy_t + j, False, -1))
    # the boat trip: a copy of shoot 7 with a weak date months later (some identical, some new frames)
    src = [i for i, f in enumerate(frames) if f[4] == 7]
    tw = frames[-1][5] + 200 * 86400
    for i in src[: len(src) // 2]:
        b, m, v, s, _, _, _, _ = frames[i]
        frames.append((b, m, v, s, 7, tw, False, i))
    return frames, bgs, models, colours, back, rng


_people = {}


def people(k, rng):
    if "face" not in _people:                     # every picture of a person shares "a face, hair, skin"
        _people["face"] = unit(np.random.default_rng(99).normal(size=D))
    if k not in _people:
        _people[k] = unit(1.2 * _people["face"] + rng.normal(size=D))
    return _people[k]


def maps(frames, bgs, models, colours, back, rng):
    n = len(frames)
    T = np.zeros((n, NP, D), "float16")
    G = np.zeros((n, NP, D), "float16")
    cls = np.zeros((n, D), "float32")
    noise = {}
    for i, (b, m, v, s, _sh, _t, _r, dup) in enumerate(frames):
        if dup >= 0:                               # the same photo: same maps, a little recompression noise
            T[i] = unit(T[dup].astype("float32") + 0.02 * rng.normal(size=(NP, D)))
            G[i] = unit(G[dup].astype("float32") + 0.02 * rng.normal(size=(NP, D)))
            cls[i] = unit(cls[dup] + 0.02 * rng.normal(size=D))
            continue
        share = rng.uniform(0.08, 0.6)
        obj = rng.random(NP) < share
        if m < 0:                                  # a picture of a person (BENCH_DUMP): no product
            col = shape = people(-1 - m, rng)
        else:
            col = colours[m][v] if s == 0 else unit(back[m] + (colours[m][v] - models[m]))
            shape = models[m] if s == 0 else back[m]
        col = unit(col + BLEED * bgs[b])
        x = np.where(obj[:, None], col, bgs[b]) + NOISE * rng.normal(size=(NP, D))
        g = np.where(obj[:, None], shape, unit(bgs[b] + 0.3)) + NOISE * rng.normal(size=(NP, D))
        T[i], G[i] = unit(x), unit(g)
        cls[i] = unit(unit(x).mean(axis=0) + 0.05 * rng.normal(size=D))
    del noise
    return T, G, cls


def features_from(frames, T, G, cls, progress=lambda *_: None):
    from datetime import datetime
    from skrynia import patches
    n = len(frames)
    F = {"ids": [f"{i:064x}" for i in range(n)], "T": T, "CLS": cls,
         "BG": np.zeros((n, D), "float32"), "SJ": np.zeros((n, D), "float32"), "GS": np.zeros((n, D), "float32"),
         "OK": np.zeros(n, bool), "MASK": np.zeros((n, NP), bool), "GOK": np.ones(n, bool)}
    t0 = time.time()
    for i in range(n):
        F["BG"][i], F["SJ"][i], F["GS"][i], F["OK"][i], F["MASK"][i] = patches._frame_features(
            T[i].astype("float32"), G[i].astype("float32"))
    tokencut_s = time.time() - t0
    F["days"] = [datetime.fromtimestamp(f[5]).date().isoformat() for f in frames]
    F["t"] = [f[5] if f[6] else None for f in frames]
    F["tw"] = [None if f[6] else f[5] for f in frames]
    F["gps"] = [None] * n
    F["folder"] = [f"shoot{f[4] % 50}" if f[6] else f"set{f[4]}" if f[7] < 0 else "copy" for f in frames]
    rng = np.random.default_rng(11)
    dh = []
    for f in frames:                               # the same picture has (almost) the same dHash
        dh.append(dh[f[7]] if f[7] >= 0 else f"{int(rng.integers(0, 2**63)):016x}")
    F["dhash"] = dh
    return F, tokencut_s


def purity(labels, truth):
    """How well groups match the truth: share of frames in a group whose majority truth they carry,
    and how many true classes end up spread over more than one group."""
    from collections import Counter
    labels, truth = np.asarray(labels), np.asarray(truth)
    ok = labels >= 0
    if not ok.any():
        return 0.0, 0
    good = sum(Counter(truth[labels == k].tolist()).most_common(1)[0][1] for k in np.unique(labels[ok]))
    split = sum(1 for c in np.unique(truth) if len(set(labels[(truth == c) & ok].tolist())) > 1)
    return good / ok.sum(), split


def main():
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 4600
    frames, bgs, models, colours, back, rng = make(n)
    T, G, cls = maps(frames, bgs, models, colours, back, rng)
    from skrynia import patches
    F, tc = features_from(frames, T, G, cls)
    print(f"{len(frames)} frames; TokenCut {tc:.1f} s (cached between runs)")
    tm = np.array([f[1] for f in frames])
    tb = np.array([f[0] for f in frames])
    print(f"product frames {int((tm >= 0).sum())}, pictures of people {int((tm < 0).sum())}")
    note = patches.Trace.note

    def scored(self, what, labels=None, **extra):        # purity against the truth after every step
        note(self, what, labels, **extra)
        if labels is not None and len(labels) == len(frames):
            truth = tb if what.startswith("фони") else tm
            self.rows[-1]["purity/split"] = tuple(round(float(x), 3) for x in purity(labels, truth))
    patches.Trace.note = scored
    tr = patches.Trace(lambda *a: None)
    t0 = time.time()
    res = patches.compute(F, tr)
    print(f"grouping {time.time() - t0:.1f} s")
    for r in tr.rows:
        print("  ", r)
    thing = np.array([x - 1 for x in res["thing_of"]])
    bg = np.array([x - 1 for x in res["bg_of"]])
    sh = np.array([x - 1 for x in res["shoot_of"]])
    tm = np.array([f[1] for f in frames])
    tb = np.array([f[0] for f in frames])
    ts = np.array([f[4] for f in frames])
    print(f"backgrounds {len(res['places'])} (truth {len(set(tb.tolist()))}), purity/split {purity(bg, tb)}")
    print(f"things {len(res['things'])} (truth {len(set(tm.tolist()))}), purity/split {purity(thing, tm)}, "
          f"largest {max((t['n'] for t in res['things']), default=0)}")
    print(f"shoots {len(res['sets'])} (truth {len(set(ts.tolist()))}), purity/split {purity(sh, ts)}, "
          f"largest {max((s_['n'] for s_ in res['sets']), default=0)}")
    mv = [s_ for s_ in set(ts.tolist()) if len({frames[i][0] for i in np.where(ts == s_)[0]}) > 1]
    if mv:                                         # moving shoots: how many things does one bag become?
        per = [len({int(thing[i]) for i in np.where(ts == s_)[0] if thing[i] >= 0}) for s_ in mv]
        main = []
        for s_ in mv:
            got = [int(thing[i]) for i in np.where(ts == s_)[0]]
            main.append(max(got.count(k) for k in set(got)) / len(got))
        print(f"moving shoots {len(mv)}: things per shoot (truth 1) mean {np.mean(per):.1f}, max {max(per)}; "
              f"frames in the shoot's main thing {np.mean(main):.0%} (truth 100%)")
    boat = sorted({int(sh[i]) for i in range(len(frames)) if frames[i][4] == 7})
    print("boat trip (shoot 7 + its weak-dated copy) → shoots", boat)
    if len(sys.argv) > 2 and sys.argv[2] == "old":
        old(frames, T, G, cls, F, tm, tb)


def old(frames, T, G, cls, F, tm, tb):
    """The pre-v4 analysis on the same data (loads skrynia/patches.py from git a36fb07)."""
    import importlib.util
    import subprocess
    import tempfile
    from pathlib import Path
    from skrynia import config, db
    src = subprocess.run(["git", "show", "a36fb07:skrynia/patches.py"], capture_output=True, text=True).stdout
    p = Path(tempfile.mkdtemp()) / "old_patches.py"
    p.write_text(src.replace("from . import db", "from skrynia import db"))
    spec = importlib.util.spec_from_file_location("old_patches", p)
    om = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(om)
    n = len(frames)

    def fake_load(cfg, con):
        om._load_all.ctx = {"t": F["t"], "tw": F["tw"], "gps": F["gps"], "gray": [G[i].astype("float32") for i in range(n)]}
        return F["ids"], list(cls), [T[i] for i in range(n)], F["days"]
    om._load_all = fake_load
    tmp = Path(tempfile.mkdtemp())
    cfg = config.load(str(tmp / "d"))
    con = db.open_db(cfg)
    t0 = time.time()
    res = om.analyze(cfg, con)
    print(f"OLD: {time.time() - t0:.1f} s, backgrounds {len(res['places'])}, things {len(res['things'])}, "
          f"largest thing {max((t['n'] for t in res['things']), default=0)}, shoots {len(res['sets'])}")
    lab = np.full(n, -1)
    pos = {f: i for i, f in enumerate(F["ids"])}
    for k, t in enumerate(res["things"]):
        for f in t["all"]:
            lab[pos[f]] = k
    print("OLD things purity/split", purity(lab, tm))


if __name__ == "__main__":
    main()
