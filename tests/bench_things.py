"""Cross-date object recognition with a held-out set of known product variants."""

import argparse
import time

import numpy as np

from skrynia import fusion, graphs
from skrynia.facts import Facts
from tests import bench_fusion
from tests.bench_fusion import scenario_scores


def make(seed=23, things=36):
    rng = np.random.default_rng(seed)
    F, truth, variants = [], [], []
    for item in range(things):
        if item % 2 == 0:
            line = rng.normal(size=64)
        design = line + rng.normal(0, 0.45, 64)
        for month in (5, 12):
            for j in range(5):
                idx = len(F)
                folder = f"Студія/{month}"
                vector = design + rng.normal(0, 0.2, 64)
                labels = {"Сумки"} if item % 3 != 0 else set()
                # Each marked product has several matching observations never emitted by
                # the bounded label candidate rule. The remainder only have visual evidence.
                if item % 3 != 0 and j < 4:
                    labels.add(f"Сумка {item}")
                if item < 2:
                    variants.append(idx)
                fingerprint = rng.bytes(8).hex()
                # A messenger copy of the first frame keeps the exact picture hash.
                pixel = f"original-{item}" if j == 0 and item % 3 != 0 and item >= 2 else None
                F.append(Facts(id=f"{idx:064x}", t=1.7e9 + (month * 30 + item) * graphs.DAY + j * 60,
                               t_src="exif", camera="Phone", ext="jpg", kind="image", w=1000, h=800,
                               names=[f"{idx}.jpg"], folders=[folder], paths=[f"{folder}/{idx}.jpg"], seqs=[],
                               pixel=pixel, dhash=fingerprint, gps=(50.4, 30.5),
                               colours={"чорний": 1.0} if j % 2 else {"чорний": .6, "сірий": .4},
                               kind_pic="photo", user_labels=frozenset(labels),
                               look=(vector / np.linalg.norm(vector)).astype("float32")))
                truth.append(item)
    return F, truth, variants


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mixed", action="store_true", help="add the 5,945-file outing fixture as background")
    args = parser.parse_args()
    records, truth, variants = make()
    background, _ = bench_fusion.make() if args.mixed else ([], [])
    start = len(background)
    for i, f in enumerate(records, start):
        f.id = f"{i:064x}"
    F = background + records
    truth = list(range(start)) + [item + start for item in truth]
    t0 = time.perf_counter()
    trace = []
    groups, _, pairs = fusion.SAME_THING.analyse(F, trace)
    unmarked = [start + i for i, f in enumerate(records) if not f.user_labels]
    print(f"{len(F)} files, {len(pairs)} candidate pairs, {time.perf_counter() - t0:.2f} s")
    for name, subset in [
        ("All products", range(start, len(F))),
        ("Two variants", [start + i for i in variants]),
        ("Unmarked products", unmarked),
    ]:
        p, r, size = scenario_scores(groups, truth, subset)
        print(f"{name}: precision {p:.3f}, recall {r:.3f}, largest {size}")
    full = sum(len(g) == 10 and all(i >= start for i in g) and len({truth[i] for i in g}) == 1
               for g in groups)
    print(f"Recovered full products {full} of 36")
    print(trace)


if __name__ == "__main__":
    main()
