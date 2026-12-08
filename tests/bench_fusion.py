"""Synthetic archive of FACTS with a known answer for the fusion of graphs (no database, no images).

Traps from the real archive: several cameras (phone + camera) at one family event, a product shoot
with pauses between items, the same studio day after day, website sets with only a copy date (one day,
files a second apart, each set in its own folder), a dump folder of saved pictures with one copy date,
pictures re-sent through a messenger (same dHash, new date), clocks off between cameras, a photographer's
exported shoot without a camera in EXIF split over several folders. Every picture has a synthetic "look"
vector (CLIP stand-in: event centre + item + noise; 15 % have none yet); BENCH_LOOK=0 removes them.

    python -m tests.bench_fusion [events]
"""

import os
import random
import sys
import time

import numpy as np

from skrynia.facts import Facts
from skrynia import fusion, graphs as G


def make(n_events=300, seed=3):
    rnd = random.Random(seed)
    F, truth = [], []
    t = 1.5e9
    cams = ["Canon EOS", "iPhone 12", "Xiaomi"]
    colours = ["чорний", "білий", "червоний", "коричневий", "зелений", "синій", "сірий", "жовтий"]
    num = {c: 1000 for c in cams}

    def h64():
        return f"{rnd.getrandbits(64):016x}"
    nrng = np.random.default_rng(seed)
    use_look = os.environ.get("BENCH_LOOK", "1") != "0"

    def unit(v):
        return (v / np.linalg.norm(v)).astype("float32")
    centre = None

    def look(item=None, spread=0.9):
        if not use_look or nrng.random() < 0.15:
            return None
        v = centre + (item if item is not None else 0) + nrng.normal(0, spread, 64)
        return unit(v)
    for e in range(n_events):
        t += rnd.uniform(0.5, 20) * 86400
        kind = rnd.random()
        palette = rnd.sample(colours, 3)
        centre = nrng.normal(0, 1, 64)
        if kind < 0.12:                                   # photographer's export: no camera, items in folders
            k = rnd.randint(20, 60)
            tt = t
            for j in range(k):
                part = j * 4 // k
                tt += rnd.uniform(5, 60)
                folder = f"Зйомка {int(t)}/частина {part + 1}"
                F.append(Facts(id=f"{len(F):064x}", ext="jpg", kind="image", w=2048, h=1365, t=tt, t_src="exif",
                               camera=None, paths=[f"{folder}/{j + 1:03d}.jpg"], folders=[folder],
                               names=[f"{j + 1:03d}.jpg"], seqs=[], dhash=h64(),
                               colours={c: 0.3 for c in rnd.sample(palette, 2)}, look=look()))
                truth.append(e)
        elif kind < 0.45:                                   # product shoot on one camera, pauses between items
            cam = cams[0]
            k = rnd.randint(8, 40)
            tt = t
            folder = f"Фото/{int(t)}"
            for j in range(k):
                tt += rnd.uniform(3, 40) if j % 8 else rnd.uniform(300, 900)
                num[cam] += 1
                F.append(Facts(id=f"{len(F):064x}", ext="jpg", kind="image", w=6000, h=4000, t=tt, t_src="exif",
                               camera=cam, paths=[f"{folder}/IMG_{num[cam]}.JPG"], folders=[folder],
                               names=[f"IMG_{num[cam]}.JPG"], seqs=[("img_", num[cam])], dhash=h64(),
                               colours={c: 0.3 for c in rnd.sample(palette, 2)}, look=look()))
                truth.append(e)
        elif kind < 0.7:                                  # family event: two phones, clock of one off by 40 min
            k = rnd.randint(5, 30)
            off = {cams[1]: 0, cams[2]: 2400}
            for j in range(k):
                cam = rnd.choice(cams[1:])
                tt = t + rnd.uniform(0, 3 * 3600) + off[cam]
                num[cam] += 1
                F.append(Facts(id=f"{len(F):064x}", ext="jpg", kind="image", w=4032, h=3024, t=tt, t_src="exif",
                               camera=cam, paths=[f"Телефон/IMG_{num[cam]}.jpg"], folders=["Телефон"],
                               names=[f"IMG_{num[cam]}.jpg"], seqs=[("img_", num[cam])], dhash=h64(),
                               gps=(50.45 + rnd.uniform(-0.001, 0.001), 30.52 + rnd.uniform(-0.001, 0.001)),
                               colours={c: 0.3 for c in rnd.sample(palette, 2)}, look=look()))
                truth.append(e)
        else:                                             # website set: only a copy date, own folder
            k = rnd.randint(3, 12)
            folder = f"Сайт/набір {e}"
            for j in range(k):
                F.append(Facts(id=f"{len(F):064x}", ext="png", kind="image", w=1200, h=1200, t=1.8e9 + len(F),
                               t_src="mtime", paths=[f"{folder}/{j + 1}.png"], folders=[folder], names=[f"{j + 1}.png"],
                               seqs=[], dhash=h64(), colours={c: 0.3 for c in rnd.sample(palette, 2)}, look=look()))
                truth.append(e)
    # a dump folder: saved pictures, one copy date, nothing in common (each its own "event")
    for j in range(400):
        F.append(Facts(id=f"{len(F):064x}", ext=rnd.choice(["jpg", "png", "webp"]), kind="image", w=rnd.choice([720, 1080]),
                       h=rnd.choice([1280, 1920]), t=1.81e9 + j, t_src="mtime", paths=[f"Завантаження/{h64()[:8]}.jpg"],
                       folders=["Завантаження"], names=[f"{j}.jpg"], seqs=[], dhash=h64(),
                       colours={c: 0.3 for c in rnd.sample(colours, 2)},
                       look=unit(nrng.normal(0, 1, 64)) if use_look else None))
        truth.append(10_000 + j)
    # messenger copies: same picture (dHash), new weak date, another folder → belong to the original's event
    for i in rnd.sample(range(len(F) - 400), 60):
        f = F[i]
        F.append(Facts(id=f"{len(F):064x}", ext="jpg", kind="image", w=1280, h=960, t=1.82e9 + i, t_src="mtime",
                       paths=[f"Viber/{i}.jpg"], folders=["Viber"], names=[f"{i}.jpg"], seqs=[], dhash=f.dhash,
                       colours=dict(f.colours),
                       look=None if f.look is None else unit(f.look + nrng.normal(0, 0.05, 64))))
        truth.append(truth[i])
    return F, truth


def pair_scores(groups, truth):
    lab = {}
    for k, g in enumerate(groups):
        for i in g:
            lab[i] = k
    tp = fp = 0
    for g in groups:
        for x in range(len(g)):
            for y in range(x + 1, len(g)):
                if truth[g[x]] == truth[g[y]]:
                    tp += 1
                else:
                    fp += 1
    by = {}
    for i, e in enumerate(truth):
        by.setdefault(e, []).append(i)
    pos = sum(len(v) * (len(v) - 1) // 2 for v in by.values())
    return (tp / (tp + fp) if tp + fp else 1.0), (tp / pos if pos else 1.0)


def main():
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 300
    F, truth = make(n)
    t0 = time.time()
    by_rule = G.candidates(F, by_rule=True)
    pairs = sorted(set().union(*by_rule.values()))
    tr = []
    model, L = fusion.learn(F, pairs, trace=tr, by_rule=by_rule)
    y = np.array([truth[i] == truth[j] for i, j in pairs])
    P_ = model.score(L)
    print(f"pairs: true {int(y.sum())}, scored ≥ 0.5 of them {int((P_[y] >= .5).sum())}; "
          f"false {int((~y).sum())}, scored ≥ 0.5 of them {int((P_[~y] >= .5).sum())}")
    P = model.score(L)
    gs = fusion.groups(F, pairs, P, model)
    print(f"{len(F)} files, {len(set(truth))} true events; {len(pairs)} candidate pairs; {time.time() - t0:.1f} s")
    print(tr)
    prec, rec = pair_scores(gs, truth)
    multi = [g for g in gs if len(g) > 1]
    print(f"events {len(multi)} (+{len(gs) - len(multi)} single), largest {max(len(g) for g in gs)}; "
          f"pairs: precision {prec:.3f}, recall {rec:.3f}")
    if os.environ.get("BENCH_VOTES"):
        for w in model.table():
            print(f"  {w['graph']:>14} | {w['level']:<28} vote {w['vote']:+.2f}")
    # level 1: outings over the parts
    outs, gap = fusion.sessions(F, gs)
    sess = [[i for p in ps for i in gs[p]] for ps in outs]
    sp, sr = pair_scores(sess, truth)
    multi = [g for g in sess if len(g) > 1]
    print(f"outings {len(multi)}, largest {max(len(g) for g in sess)}, learned pause {gap / 60:.0f} min; "
          f"pairs: precision {sp:.3f}, recall {sr:.3f}")


if __name__ == "__main__":
    main()
