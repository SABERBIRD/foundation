"""Compare well-known ways of grouping on the test archives of graphs_quality.rs.

Measuring only. Inputs: the files written by
    EXPORT=<dir> cargo run --release -p skrynia-graphs --example graphs_quality
Run:
    python compare.py <dir> > result.txt
Needs numpy, scipy, scikit-learn, igraph, leidenalg, networkx.

Three questions:
  A. events (one shoot / outing) from the app's own probability for every pair of files;
  B. the same thing on different shoots, from the parts of shoots the app found (mean look of a part);
  C. faces (one person), on made-up face embeddings (there is no face test data in the repo).
For each way of grouping: pairwise precision / recall / F1 with its parameter set by a fixed rule
(no peeking at the answers), and the best F1 any value of its parameter could give (peeking: the ceiling).
"""
import json
import sys
import time
import warnings
from collections import Counter, defaultdict

import igraph as ig
import leidenalg
import networkx as nx
import numpy as np
from scipy.cluster.hierarchy import fcluster, linkage
from scipy.spatial.distance import squareform
from sklearn.cluster import DBSCAN, HDBSCAN, OPTICS, AffinityPropagation, KMeans, SpectralClustering
from sklearn.metrics import silhouette_score

warnings.filterwarnings("ignore")
SEEDS = [7, 11, 23]


# ------------------------------------------------------------------ scoring

def pairwise(pred, truth, keep=None):
    """Pairwise precision/recall/F1. truth[i] None = belongs with nobody."""
    n = len(pred)
    tp = fp = fn = 0
    for i in range(n):
        for j in range(i + 1, n):
            if keep is not None and not keep(i, j):
                continue
            st = truth[i] is not None and truth[i] == truth[j]
            sp = pred[i] == pred[j]
            if sp and st:
                tp += 1
            elif sp:
                fp += 1
            elif st:
                fn += 1
    p = tp / (tp + fp) if tp + fp else 0.0
    r = tp / (tp + fn) if tp + fn else 0.0
    f = 2 * p * r / (p + r) if p + r else 0.0
    return p, r, f


def fast_pairwise(pred, truth, mask=None):
    """Same as pairwise, vectorised. mask: boolean n×n of pairs that count."""
    pred = np.asarray(pred)
    t = np.array([-1 - i if v is None else v for i, v in enumerate(truth)])
    sp = pred[:, None] == pred[None, :]
    st = t[:, None] == t[None, :]
    iu = np.triu(np.ones_like(sp, dtype=bool), 1)
    if mask is not None:
        iu &= mask
    tp = np.sum(sp & st & iu)
    fp = np.sum(sp & ~st & iu)
    fn = np.sum(~sp & st & iu)
    p = tp / (tp + fp) if tp + fp else 0.0
    r = tp / (tp + fn) if tp + fn else 0.0
    f = 2 * p * r / (p + r) if p + r else 0.0
    return p, r, f


def bcubed(pred, truth, keep_idx=None):
    """B-cubed F1 (Amigó et al. 2009): per file, how much of its group is right and how much of its
    true group it got, averaged over files. Unlike pairs, one big group does not outweigh the rest."""
    pred = np.asarray(pred)
    t = np.array([-1 - i if v is None else v for i, v in enumerate(truth)])
    idx = np.arange(len(pred)) if keep_idx is None else np.asarray(keep_idx)
    sp = pred[idx][:, None] == pred[idx][None, :]
    st = t[idx][:, None] == t[idx][None, :]
    both = (sp & st).sum(1)
    p = np.mean(both / sp.sum(1))
    r = np.mean(both / st.sum(1))
    return 2 * p * r / (p + r) if p + r else 0.0


def singletons_for_noise(labels):
    out = np.array(labels).copy()
    nxt = out.max() + 1 if len(out) else 0
    for i, l in enumerate(out):
        if l < 0:
            out[i] = nxt
            nxt += 1
    return out


# ------------------------------------------------------------------ the ways of grouping (on a similarity matrix S in [0,1])

def union_find(S, t):
    n = len(S)
    parent = list(range(n))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x

    ii, jj = np.where(np.triu(S >= t, 1))
    for i, j in zip(ii, jj):
        a, b = find(i), find(j)
        if a != b:
            parent[a] = b
    return np.array([find(i) for i in range(n)])


def linkage_cut(S, t, method):
    D = 1.0 - S
    np.fill_diagonal(D, 0)
    D = np.clip((D + D.T) / 2, 0, None)
    Z = linkage(squareform(D, checks=False), method=method)
    return fcluster(Z, 1.0 - t, criterion="distance")


def hdbscan(S, min_size=2, min_samples=1):
    D = np.clip(1.0 - S, 0, None)
    np.fill_diagonal(D, 0)
    lab = HDBSCAN(metric="precomputed", min_cluster_size=min_size, min_samples=min_samples,
                  copy=True).fit_predict(D)
    return singletons_for_noise(lab), float(np.mean(lab < 0))


def dbscan(S, t, min_samples=2):
    D = np.clip(1.0 - S, 0, None)
    np.fill_diagonal(D, 0)
    lab = DBSCAN(eps=1.0 - t, min_samples=min_samples, metric="precomputed").fit_predict(D)
    return singletons_for_noise(lab), float(np.mean(lab < 0))


def optics(S, min_samples=2):
    D = np.clip(1.0 - S, 0, None)
    np.fill_diagonal(D, 0)
    lab = OPTICS(min_samples=min_samples, metric="precomputed").fit_predict(D)
    return singletons_for_noise(lab), float(np.mean(lab < 0))


def graph_of(S, t):
    n = len(S)
    ii, jj = np.where(np.triu(S >= t, 1))
    g = ig.Graph(n=n, edges=list(zip(ii.tolist(), jj.tolist())))
    g.es["weight"] = S[ii, jj].tolist()
    return g


def leiden_cpm(S, gamma, floor=0.05):
    """Leiden, constant Potts model: a group must be, on average, more alike than gamma."""
    g = graph_of(S, floor)
    part = leidenalg.find_partition(g, leidenalg.CPMVertexPartition, weights="weight",
                                    resolution_parameter=gamma, seed=1, n_iterations=-1)
    return np.array(part.membership)


def leiden_modularity(S, t):
    g = graph_of(S, t)
    part = leidenalg.find_partition(g, leidenalg.ModularityVertexPartition, weights="weight",
                                    seed=1, n_iterations=-1)
    return np.array(part.membership)


def louvain(S, t):
    n = len(S)
    G = nx.Graph()
    G.add_nodes_from(range(n))
    ii, jj = np.where(np.triu(S >= t, 1))
    G.add_weighted_edges_from(zip(ii.tolist(), jj.tolist(), S[ii, jj].tolist()))
    comms = nx.community.louvain_communities(G, weight="weight", seed=1)
    lab = np.zeros(n, dtype=int)
    for k, c in enumerate(comms):
        for i in c:
            lab[i] = k
    return lab


def chinese_whispers(S, t, rounds=20, seed=1):
    """Biemann 2006, as dlib does it for faces: each node takes the label with the most weight around it."""
    n = len(S)
    rng = np.random.default_rng(seed)
    nbr = [np.where((S[i] >= t) & (np.arange(n) != i))[0] for i in range(n)]
    lab = np.arange(n)
    for _ in range(rounds):
        changed = 0
        for i in rng.permutation(n):
            if len(nbr[i]) == 0:
                continue
            acc = defaultdict(float)
            for j in nbr[i]:
                acc[lab[j]] += S[i, j]
            best = max(acc.items(), key=lambda kv: (kv[1], -kv[0]))[0]
            if best != lab[i]:
                lab[i] = best
                changed += 1
        if changed == 0:
            break
    return lab


def affinity(S):
    lab = AffinityPropagation(affinity="precomputed", random_state=1, max_iter=1000).fit_predict(S.copy())
    return lab


def kmeans(X, k):
    return KMeans(n_clusters=k, n_init=10, random_state=1).fit_predict(X)


def kmeans_silhouette(X, ks):
    best = None
    for k in ks:
        lab = kmeans(X, k)
        s = silhouette_score(X, lab, metric="cosine")
        if best is None or s > best[0]:
            best = (s, k, lab)
    return best[2], best[1]


def spectral(S, k):
    return SpectralClustering(n_clusters=k, affinity="precomputed", random_state=1,
                              assign_labels="cluster_qr").fit_predict(S)


# ------------------------------------------------------------------ running a table

THRESHOLDED = {
    "Зв'язні компоненти (union-find)": lambda S, t: union_find(S, t),
    "Ієрархічне, середня схожість": lambda S, t: linkage_cut(S, t, "average"),
    "Ієрархічне, повна схожість": lambda S, t: linkage_cut(S, t, "complete"),
    "DBSCAN": lambda S, t: dbscan(S, t)[0],
    "Leiden (CPM)": lambda S, t: leiden_cpm(S, t),
    "Leiden (модульність)": lambda S, t: leiden_modularity(S, t),
    "Louvain": lambda S, t: louvain(S, t),
    "Chinese Whispers": lambda S, t: chinese_whispers(S, t),
}
GRID = np.round(np.arange(0.05, 0.99, 0.025), 3)


def run_table(S, score, rule_t, extra, k_true, X=None, ks=None):
    """Returns {name: dict(p, r, f, best_f, best_t, ms, groups, alone, needs_k)}."""
    out = {}
    for name, fn in THRESHOLDED.items():
        t0 = time.perf_counter()
        lab = fn(S, rule_t)
        ms = 1000 * (time.perf_counter() - t0)
        p, r, f = score(lab)
        best = max(((score(fn(S, t))[2], t) for t in GRID), key=lambda x: x[0])
        out[name] = dict(p=p, r=r, f=f, best_f=best[0], best_t=best[1], ms=ms, lab=lab, needs_k=False)
    for name, fn, has_noise in [
        ("HDBSCAN", lambda: hdbscan(S), True),
        ("OPTICS", lambda: optics(S), True),
        ("Affinity Propagation", lambda: (affinity(S), 0.0), False),
    ]:
        t0 = time.perf_counter()
        lab, noise = fn()
        ms = 1000 * (time.perf_counter() - t0)
        p, r, f = score(lab)
        best_f = f
        if name == "HDBSCAN":
            best_f = max(score(hdbscan(S, m, s)[0])[2] for m in (2, 3, 5) for s in (1, 2, 3))
        out[name] = dict(p=p, r=r, f=f, best_f=best_f, best_t=None, ms=ms, lab=lab, needs_k=False,
                         noise=noise)
    t0 = time.perf_counter()
    lab = spectral(S, k_true)
    ms = 1000 * (time.perf_counter() - t0)
    p, r, f = score(lab)
    out["Спектральне (k відоме)"] = dict(p=p, r=r, f=f, best_f=f, best_t=None, ms=ms, lab=lab, needs_k=True)
    if X is not None:
        t0 = time.perf_counter()
        lab = kmeans(X, k_true)
        ms = 1000 * (time.perf_counter() - t0)
        p, r, f = score(lab)
        out["K-Means (k відоме)"] = dict(p=p, r=r, f=f, best_f=f, best_t=None, ms=ms, lab=lab, needs_k=True)
        if ks is not None:
            t0 = time.perf_counter()
            lab, k = kmeans_silhouette(X, ks)
            ms = 1000 * (time.perf_counter() - t0)
            p, r, f = score(lab)
            out[f"K-Means (k за силуетом)"] = dict(p=p, r=r, f=f, best_f=f, best_t=None, ms=ms, lab=lab,
                                                    needs_k=True, k=k)
    out.update(extra)
    return out


def mean_tables(tables):
    names = list(tables[0].keys())
    res = {}
    for nm in names:
        rows = [t[nm] for t in tables]
        res[nm] = {k: float(np.mean([r[k] for r in rows])) for k in ("p", "r", "f", "best_f", "ms")}
        ts = [r["best_t"] for r in rows if r.get("best_t") is not None]
        res[nm]["best_t"] = float(np.mean(ts)) if ts else None
        res[nm]["needs_k"] = rows[0]["needs_k"]
        if "noise" in rows[0]:
            res[nm]["noise"] = float(np.mean([r["noise"] for r in rows]))
        for k in ("groups", "b3", "no_big", "strangers_grouped", "all_pairs"):
            if k in rows[0]:
                res[nm][k] = float(np.mean([r[k] for r in rows]))
    return res


def print_table(title, res, extra_cols=None):
    print(f"\n{title}")
    print(f"  {'спосіб':<34} {'точн':>5} {'повн':>5} {'F1':>5} | {'F1 макс':>7} {'при порозі':>10} | {'мс':>7} {'k?':>3}"
          + ("" if not extra_cols else "  " + extra_cols[0]))
    for nm, v in sorted(res.items(), key=lambda kv: -kv[1]["f"]):
        bt = f"{v['best_t']:.2f}" if v.get("best_t") is not None else "—"
        extra = ""
        if extra_cols:
            extra = "  " + extra_cols[1](nm, v)
        print(f"  {nm:<34} {100*v['p']:5.0f} {100*v['r']:5.0f} {100*v['f']:5.0f} | {100*v['best_f']:7.0f} {bt:>10} |"
              f" {v['ms']:7.1f} {'так' if v['needs_k'] else 'ні':>3}{extra}")


# ------------------------------------------------------------------ A. events

def load(dirname, seed):
    rows = [l.rstrip("\n").split("\t") for l in open(f"{dirname}/{seed}_files.tsv", encoding="utf-8")]
    head, rows = rows[0], rows[1:]
    cols = {h: [r[k] for r in rows] for k, h in enumerate(head)}
    n = len(rows)
    meta = json.load(open(f"{dirname}/{seed}_meta.json"))
    look = np.fromfile(f"{dirname}/{seed}_look.f32", dtype="<f4").reshape(n, meta["dim"]).astype(float)
    p = np.fromfile(f"{dirname}/{seed}_p.f64", dtype="<f8")
    P = np.zeros((n, n))
    P[np.triu_indices(n, 1)] = p
    P = P + P.T
    np.fill_diagonal(P, 1.0)
    return cols, look, P, meta


def app_labels(col):
    v = np.array([int(x) for x in col])
    return singletons_for_noise(v)


def events(dirname):
    tables = []
    for seed in SEEDS:
        cols, look, P, meta = load(dirname, seed)
        n = len(P)
        shoot = [int(x) for x in cols["shoot"]]
        k_true = len(set(shoot))
        score = lambda lab: fast_pairwise(lab, shoot)
        extra = {}
        for nm, col, ms in [("Скриня зараз (частини + сесії)", "app_outing", meta["app_events_ms"]),
                            ("Скриня зараз, лише частини", "app_part", meta["app_events_ms"])]:
            lab = app_labels(cols[col])
            p, r, f = score(lab)
            extra[nm] = dict(p=p, r=r, f=f, best_f=f, best_t=None, ms=ms, lab=lab, needs_k=False)
        X = look
        t = np.array([float(x) for x in cols["t"]])
        res = run_table(P, score, 0.5, extra, k_true, X=X, ks=range(30, 101, 10))
        # HDBSCAN on looks + time only, without the app's graphs
        tz = (t - t.mean()) / (86400.0 * 30)
        Xt = np.hstack([look, tz[:, None]])
        t0 = time.perf_counter()
        lab = singletons_for_noise(HDBSCAN(min_cluster_size=2, min_samples=1).fit_predict(Xt))
        ms = 1000 * (time.perf_counter() - t0)
        p, r, f = score(lab)
        res["HDBSCAN на сирих ознаках (вигляд+час)"] = dict(p=p, r=r, f=f, best_f=f, best_t=None, ms=ms,
                                                           lab=lab, needs_k=False)
        for v in res.values():
            v["groups"] = len(set(v["lab"]))
            v["b3"] = bcubed(v["lab"], shoot)
            big = Counter(shoot).most_common(1)[0][0]
            keep = np.array([s_ != big for s_ in shoot])
            v["no_big"] = fast_pairwise(v["lab"], shoot, keep[:, None] & keep[None, :])[2]
        tables.append(res)
        print(f"  архів {seed}: файлів {n}, зйомок {k_true}, пар з імовірністю ≥0,5: "
              f"{int(np.sum(np.triu(P >= 0.5, 1)))}", file=sys.stderr)
    res = mean_tables(tables)
    print_table("A. ПОДІЇ (одна зйомка), вхід — імовірність Скрині для кожної пари; поріг за правилом 0,5; "
                "середнє за 3 архівами (61 зйомка у кожному)", res,
                ("груп  B³-F1  F1 без великого імпорту",
                 lambda nm, v: f"{v['groups']:4.0f}  {100*v['b3']:5.0f}  {100*v['no_big']:5.0f}"))
    return res


# ------------------------------------------------------------------ B. same thing on different shoots

def same_thing(dirname):
    tables = []
    for seed in SEEDS:
        cols, look, P, meta = load(dirname, seed)
        n = len(P)
        part = np.array([int(x) for x in cols["app_part"]])
        outing = np.array([int(x) for x in cols["app_outing"]])
        thing = [None if int(x) < 0 else int(x) for x in cols["thing"]]
        shoot = np.array([int(x) for x in cols["shoot"]])
        product = np.array([x == "1" for x in cols["product"]])
        sizes = Counter(part[part >= 0])
        units = sorted(k for k, c in sizes.items() if c >= 2)
        members = [np.where(part == k)[0] for k in units]
        M = np.array([look[m].mean(axis=0) for m in members])
        M /= np.linalg.norm(M, axis=1, keepdims=True)
        S = np.clip(M @ M.T, 0, 1)
        np.fill_diagonal(S, 1.0)
        iu = np.triu_indices(len(S), 1)
        rule_t = max(0.8, float(np.quantile(S[iu], 0.97)))
        mask = (product[:, None] & product[None, :]) & (shoot[:, None] != shoot[None, :])

        def expand(unit_lab):
            lab = np.arange(n) + 10_000
            for u, m in enumerate(members):
                lab[m] = unit_lab[u]
            return lab

        def score(unit_lab):
            return fast_pairwise(expand(unit_lab), thing, mask)

        # the true class of a part: its thing, or its own shoot when it is not a product
        def unit_truth(m):
            ts = [thing[i] for i in m if thing[i] is not None]
            return ("thing", Counter(ts).most_common(1)[0][0]) if ts else ("shoot", int(shoot[m[0]]))
        k_true = len(set(unit_truth(m) for m in members))
        extra = {}
        app = app_labels(cols["app_thing"])
        p, r, f = fast_pairwise(app, thing, mask)
        extra["Скриня зараз (взаємні сусіди + поріг)"] = dict(p=p, r=r, f=f, best_f=f, best_t=None,
                                                              ms=meta["app_thing_ms"], lab=None, needs_k=False)
        res = run_table(S, score, rule_t, extra, k_true, X=M, ks=range(2, len(units) - 1))
        # «everything at once»: an item's label should hold all its photos, from any shoot
        any_mask = product[:, None] & product[None, :]
        for nm, v in res.items():
            lab = app if v["lab"] is None else expand(v["lab"])
            v["all_pairs"] = fast_pairwise(lab, thing, any_mask)[2]
        tables.append(res)
        print(f"  архів {seed}: частин {len(units)}, класів {k_true}, поріг за правилом {rule_t:.3f}",
              file=sys.stderr)
    res = mean_tables(tables)
    print_table("B. ТА САМА РІЧ НА РІЗНИХ ЗЙОМКАХ, вхід — середній вигляд частин зйомок; поріг за правилом "
                "max(0,8; 97-й процентиль); рахуються лише пари фото товару з різних зйомок", res,
                ("F1 по всіх фото речі (будь-яка зйомка)", lambda nm, v: f"{100*v['all_pairs']:5.0f}"))
    return res


# ------------------------------------------------------------------ C. faces (made up)

def faces(seed, scale=1, hard=False):
    """Made-up 128-d face embeddings with SFace-like cosines: one good face to another of the same person
    ≈0.6, strangers ≈0.0±0.09, relatives ≈0.15–0.25, blurry or turned faces weaker, children change."""
    rng = np.random.default_rng(seed)
    d = 128

    def unit(v):
        return v / np.linalg.norm(v, axis=-1, keepdims=True)

    counts = [180, 140, 90, 60, 40, 30, 20, 15, 10, 8, 6, 5, 4, 3, 3, 2, 2]
    counts = [c * scale for c in counts]
    family = [0, 0, 0, 0, 1, 1, 2, 2] + [None] * (len(counts) - 8)
    child = {2: True, 3: True}
    fam_vec = {f: unit(rng.normal(size=d)) for f in set(x for x in family if x is not None)}
    common = unit(rng.normal(size=d))
    embs, who = [], []
    for pid, c in enumerate(counts):
        idv = unit(rng.normal(size=d))
        older = unit(idv * 0.8 + 0.6 * unit(rng.normal(size=d))) if child.get(pid) else idv
        for k in range(c):
            base = older if (child.get(pid) and k > c // 2) else idv
            q = rng.uniform(0.55, 1.0) if rng.random() > 0.15 else rng.uniform(0.25, 0.55)
            f = fam_vec[family[pid]] if family[pid] is not None else np.zeros(d)
            a, fw = (0.45, 0.25) if hard else (0.62, 0.18)
            v = (np.sqrt(a) * q * base + np.sqrt(fw) * f + np.sqrt(0.04) * common
                 + np.sqrt(max(0.0, 1 - a * q * q - fw - 0.04)) * unit(rng.normal(size=d)))
            embs.append(unit(v))
            who.append(pid)
    for s in range(60 * scale):  # strangers in the background, one face each
        v = np.sqrt(0.04) * common + np.sqrt(0.96) * unit(rng.normal(size=d))
        embs.append(unit(v))
        who.append(None)
    return np.array(embs), who


raised_seen = []


def faces_table(hard=False):
    tables = []
    for seed in SEEDS:
        X, who = faces(seed, hard=hard)
        S = np.clip(X @ X.T, 0, 1)
        np.fill_diagonal(S, 1.0)
        iu = np.triu_indices(len(S), 1)
        # the app: SFace's level 0.363, raised so that at most 1 random pair in 1000 counts
        # (people.rs `calibrate`; random pairs of faces from different files)
        raised = max(0.363, float(np.quantile(S[iu], 0.999)))
        rule_t = 0.363  # the model's own level, as OpenCV gives it for LFW
        score = lambda lab: fast_pairwise(lab, who)
        k_true = len(set(w for w in who if w is not None)) + sum(w is None for w in who)
        extra = {}
        for nm, t in [(f"Скриня зараз (рівень піднято до ≈{raised:.2f})", raised),
                      ("Скриня з рівнем моделі 0,363", 0.363)]:
            t0 = time.perf_counter()
            lab = linkage_cut(S, t, "average")
            ms = 1000 * (time.perf_counter() - t0)
            p, r, f = score(lab)
            extra[nm.split(" (")[0] if "зараз" in nm else nm] = dict(p=p, r=r, f=f, best_f=f, best_t=None,
                                                                     ms=ms, lab=lab, needs_k=False)
            if "зараз" in nm:
                raised_seen.append(raised)
        res = run_table(S, score, rule_t, extra, k_true, X=X, ks=None)
        strangers = [i for i, w in enumerate(who) if w is None]
        for nm, v in res.items():
            lab = v["lab"]
            c = Counter(lab)
            v["strangers_grouped"] = float(np.mean([c[lab[i]] > 1 for i in strangers]))
        tables.append(res)
        print(f"  обличчя {seed}: {len(who)} облич, людей {len(set(w for w in who if w is not None))}, "
              f"чужих {len(strangers)}, піднятий рівень {raised:.3f}", file=sys.stderr)
    res = mean_tables(tables)
    for nm in res:
        res[nm]["strangers"] = float(np.mean([t[nm]["strangers_grouped"] for t in tables]))
    print(f"\n(Скриня зараз піднімає рівень до {np.mean(raised_seen):.2f}: у сімейному архіві одна людина є на "
          "багатьох фото, тож серед випадкових пар багато пар тієї самої людини)")
    print_table(("C2. ОБЛИЧЧЯ, СКЛАДНІШЕ (та сама людина схожа слабше, родичі схожі сильніше); " if hard else
                 "C. ОБЛИЧЧЯ (вигадані вектори, схожі на SFace); ") + "поріг для всіх — рівень моделі 0,363; "
                "середнє за 3 наборами (~620 облич, 17 людей, 60 чужих)", res,
                ("чужих у групах", lambda nm, v: f"{100*v['strangers']:.0f}%"))
    return res


def faces_speed():
    """How the time grows: ~6 200 faces (ten times more)."""
    X, who = faces(5, scale=10)
    n = len(X)
    S = np.clip(X @ X.T, 0, 1).astype(np.float64)
    np.fill_diagonal(S, 1.0)
    t = 0.4
    print(f"\nШВИДКІСТЬ на {n} обличчях (Python-бібліотеки, один потік; Rust буде іншим, важить порівняння):")
    for nm, fn in [
        ("Зв'язні компоненти (union-find)", lambda: union_find(S, t)),
        ("Ієрархічне, середня схожість", lambda: linkage_cut(S, t, "average")),
        ("Ієрархічне, повна схожість", lambda: linkage_cut(S, t, "complete")),
        ("HDBSCAN", lambda: hdbscan(S)),
        ("DBSCAN", lambda: dbscan(S, t)),
        ("Leiden (CPM)", lambda: leiden_cpm(S, t, floor=0.3)),
        ("Chinese Whispers", lambda: chinese_whispers(S, t)),
        ("K-Means (k відоме)", lambda: kmeans(X, len(set(w for w in who if w is not None)) + 600)),
    ]:
        t0 = time.perf_counter()
        lab = fn()
        lab = lab[0] if isinstance(lab, tuple) else lab
        ms = 1000 * (time.perf_counter() - t0)
        print(f"  {nm:<34} {ms:9.0f} мс   F1 {100*fast_pairwise(lab, who)[2]:3.0f}")


if __name__ == "__main__":
    d = sys.argv[1]
    which = sys.argv[2] if len(sys.argv) > 2 else "ABCS"
    if "A" in which:
        events(d)
    if "B" in which:
        same_thing(d)
    if "C" in which:
        faces_table()
    if "H" in which:
        faces_table(hard=True)
    if "S" in which:
        faces_speed()
