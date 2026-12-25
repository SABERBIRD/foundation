"""The Python side of the graphs comparison (rust/crates/skrynia-graphs/tests/python_reference.rs).

`build <folder>` writes a synthetic archive with the Python code: products photographed on two dates, each
outing a few frames with a camera clock, folders and numbered names, places, looks (fake CLIP vectors),
copies, and the user's own marks (a few rejections among them). `compute <folder>` runs the Python graphs,
fusion, same-thing question, label suggestions and series on it and prints JSON for the Rust test.

scipy is not always installable (it was not in the sandbox this was written in). When `import scipy` fails,
three small pure-Python stand-ins are used, and the JSON says so:
- `linkage(d, "average")` + `fcluster(…, t, "distance")`: the nearest-neighbour chain with the Lance–Williams
  average update, as scipy's own `nn_chain`, then the merges no higher than t;
- `cKDTree(points).query_pairs(r)`: every pair at most r apart, by brute force.
Both give the same partitions and pairs as scipy; they are not used when scipy is present.
"""

import datetime as dt
import json
import os
import sys
import types
from contextlib import closing
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))
os.environ["SKRYNIA_FAKE_CLIP"] = "1"


def _install_scipy_stand_ins():
    try:
        import scipy  # noqa: F401
        return False
    except ImportError:
        pass

    def linkage(d, method):
        assert method == "average"
        return ("average", np.asarray(d, dtype="float64"))

    def fcluster(z, t, criterion):
        assert criterion == "distance"
        d = z[1].copy()
        n = int(round((1 + (1 + 8 * len(d)) ** .5) / 2))
        if n <= 1:
            return np.ones(n, dtype=int)

        def index(i, j):
            if i > j:
                i, j = j, i
            return n * i - (i * (i + 1)) // 2 + (j - i - 1)
        size = [1] * n
        chain, merges = [], []
        for _ in range(n - 1):
            if not chain:
                chain.append(next(i for i in range(n) if size[i] > 0))
            while True:
                x = chain[-1]
                if len(chain) > 1:
                    y = chain[-2]
                    current = d[index(x, y)]
                else:
                    y, current = None, float("inf")
                for i in range(n):
                    if size[i] == 0 or i == x:
                        continue
                    if d[index(x, i)] < current:
                        current, y = d[index(x, i)], i
                if len(chain) > 1 and y == chain[-2]:
                    break
                chain.append(y)
            del chain[-2:]
            x, y = min(x, y), max(x, y)
            nx, ny = size[x], size[y]
            merges.append((x, y, current))
            size[y] += size[x]
            size[x] = 0
            for i in range(n):
                if size[i] == 0 or i == y:
                    continue
                d[index(i, y)] = (nx * d[index(i, x)] + ny * d[index(i, y)]) / (nx + ny)
        parent = list(range(n))

        def find(a):
            while parent[a] != a:
                parent[a] = parent[parent[a]]
                a = parent[a]
            return a
        for x, y, h in merges:
            if h <= t:
                parent[find(x)] = find(y)
        return np.array([find(i) + 1 for i in range(n)])

    class cKDTree:
        def __init__(self, points):
            self.points = np.asarray(points, dtype="float64")

        def query_pairs(self, r, output_type="set"):
            out = [(i, j) for i in range(len(self.points)) for j in range(i + 1, len(self.points))
                   if float(np.sqrt(((self.points[i] - self.points[j]) ** 2).sum())) <= r]
            return np.array(out, dtype=int).reshape(-1, 2) if output_type == "ndarray" else set(out)

    def missing(*_args, **_kwargs):
        raise ImportError("scipy stand-in: not available")

    scipy = types.ModuleType("scipy")
    cluster = types.ModuleType("scipy.cluster")
    hierarchy = types.ModuleType("scipy.cluster.hierarchy")
    hierarchy.linkage, hierarchy.fcluster = linkage, fcluster
    spatial = types.ModuleType("scipy.spatial")
    spatial.cKDTree = cKDTree
    sparse = types.ModuleType("scipy.sparse")
    sparse.coo_matrix = missing
    csgraph = types.ModuleType("scipy.sparse.csgraph")
    csgraph.min_weight_full_bipartite_matching = missing
    scipy.cluster, cluster.hierarchy, scipy.spatial, scipy.sparse, sparse.csgraph = (
        cluster, hierarchy, spatial, sparse, csgraph)
    for name, module in {"scipy": scipy, "scipy.cluster": cluster, "scipy.cluster.hierarchy": hierarchy,
                         "scipy.spatial": spatial, "scipy.sparse": sparse, "scipy.sparse.csgraph": csgraph}.items():
        sys.modules[name] = module
    return True


STAND_INS = _install_scipy_stand_ins()


class _Look(np.ndarray):
    """A picture vector whose products numpy adds up itself. numpy leaves np.dot, @ and the norm of such vectors to the
    maths library of the computer, whose last digit differs from one to another: on a Mac a pair right at a threshold
    fell on the other side of it. Скриня adds them up the same way everywhere."""

    def __matmul__(self, other):
        if self.ndim == 1 and np.ndim(other) == 1:
            return (np.asarray(self) * np.asarray(other)).sum()
        return np.asarray(self) @ np.asarray(other)


def _same_sums_everywhere():
    frombuffer, dot, norm = np.frombuffer, np.dot, np.linalg.norm
    ours = lambda *a: all(isinstance(x, _Look) for x in a)  # noqa: E731
    np.frombuffer = lambda b, dtype=float, **k: (
        frombuffer(b, dtype=dtype, **k).view(_Look) if dtype == "float32" else frombuffer(b, dtype=dtype, **k))
    np.dot = lambda a, b, **k: a @ b if ours(a, b) else dot(a, b, **k)
    np.linalg.norm = lambda x, *a, **k: np.sqrt((np.asarray(x, dtype="float64") ** 2).sum()) if ours(x) and not a and not k else norm(x, *a, **k)


_same_sums_everywhere()

from skrynia import checks, clip, db, facts, fusion, graphs, series  # noqa: E402
from skrynia.config import Config  # noqa: E402


def archive(folder):
    return db.open_db(Config(Path(folder)))


def build(folder, seed="5"):
    """Products shot on two dates; one outing per product and date."""
    rng = np.random.default_rng(int(seed))
    with closing(archive(folder)) as con, con:
        batch = con.execute("INSERT INTO batches(kind,root,user_id,started_at) VALUES('import','/src',1,?)",
                            (db.now(),)).lastrowid
        labels = {}

        def label(name):
            if name not in labels:
                labels[name] = db.label_id(con, "tag", name, author=1)
            return labels[name]
        number = 0
        for item in range(24):
            line = rng.normal(size=32) if item % 2 == 0 else line
            design = line + rng.normal(0, 0.45, 32)
            camera = "Phone" if item % 4 else "Canon EOS"
            for month in (5, 11):
                folder_name = f"Студія/{month:02d}"
                start = dt.datetime(2024, month, 1 + item % 27, 9 + item % 8, 0, 0)
                for j in range(5):
                    number += 1
                    fid = f"{number:064x}"
                    when = start + dt.timedelta(seconds=40 * j + int(rng.integers(0, 20)))
                    vector = (design + rng.normal(0, 0.2, 32)).astype("float32")
                    vector /= np.linalg.norm(vector)
                    iso = when.isoformat(timespec="seconds")
                    extra = {"camera": camera, "date_exif": iso}
                    if item % 3:
                        extra["gps"] = [50.40 + item * 0.01 + float(rng.normal(0, 1e-4)), 30.50]
                    pixel = f"copy-{item}-{month}" if j in (0, 4) and item % 5 == 0 else None
                    con.execute("""INSERT INTO files(id,size,ext,kind,taken_at,date_source,width,height,pixel_hash,
                                   dhash,parse_state,added_at,extra,batch_id)
                                   VALUES(?,?,?,?,?,?,?,?,?,?,'ok',?,?,?)""",
                                (fid, 1000 + number, ".jpg", "image", iso, "exif", 1000, 800, pixel,
                                 rng.bytes(8).hex(), db.now(), db.dumps(extra), batch))
                    rel = f"{folder_name}/IMG_{number:04d}.jpg"
                    con.execute("""INSERT INTO origins(file_id,batch_id,path,rel,mtime,seen_at)
                                   VALUES(?,?,?,?,?,?)""",
                                (fid, batch, "/src/" + rel, rel, (when + dt.timedelta(days=2)).isoformat(),
                                 db.now()))
                    con.execute("INSERT INTO embeddings(file_id,model,dim,vec,created_at) VALUES(?,?,?,?,?)",
                                (fid, clip.model_name(), 32, vector.tobytes(), db.now()))
                    if item % 3 != 0 and j < 3 and month == 5:
                        db.assign(con, fid, label(f"Виріб {item}"), "user", confidence=.9, attribution="user")
                    if item % 3 != 0 and j == 4 and month == 11 and item % 2:
                        db.assign(con, fid, label(f"Виріб {item}"), "user", sign=-1, attribution="user")
                    if item < 8 and j < 2:
                        db.assign(con, fid, label("Сумки"), "user", confidence=.9, attribution="user")
    return {"files": number, "stand_ins": STAND_INS}


def _pairs(pairs):
    return [list(p) for p in sorted(pairs)]


def compute(folder):
    with closing(archive(folder)) as con:
        F = facts.load(con)
        by_rule = graphs.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, L = fusion.learn(F, pairs, by_rule=by_rule)
        P = model.score(L)
        events = fusion.events(con)
        outings = fusion.events(con, outing=True)
        question = fusion.SAME_THING
        records = question.load(con)
        parents = question.label_parents(con)
        thing_trace = []
        thing_model, thing_pairs, thing_scores, cutoff = question.affinities(records, thing_trace, parents)
        thing_groups = fusion.groups(records, thing_pairs, thing_scores, thing_model, cutoff=cutoff)
        published = checks.user_marks(con)
        suggestions = [list(r) for r in con.execute(
            "SELECT file_id,label_id,sign,score,prior,impact,evidence FROM label_suggestions ORDER BY file_id,label_id")]
        by_id = {f.id: f for f in records}
        visits = []
        for session in outings["sessions"]:
            frames = [by_id[f] for p in session for f in outings["groups"][p] if f in by_id]
            if frames:
                visits.append(series.summarise(frames))
        found = series.find(visits)
        return {
            "stand_ins": STAND_INS,
            "facts": [{"id": f.id, "t": f.t, "camera": f.camera, "gps": list(f.gps) if f.gps else None,
                       "folders": f.folders, "seqs": [list(s) for s in f.seqs], "reliable": bool(f.reliable),
                       "look": None if f.look is None else [float(x) for x in f.look[:4]]} for f in F],
            "user_labels": {f.id: sorted(f.user_labels) for f in records if f.user_labels},
            "candidates": {rule: _pairs(prs) for rule, prs in by_rule.items()},
            "random": _pairs(graphs.random_pairs(len(F), min(50000, 10 * len(F)))),
            "learn": {"weights": model.table(), "prior": model.prior, "scores": [float(x) for x in P],
                      "pairs": _pairs(pairs)},
            "events": {k: events[k] for k in ("groups", "sessions", "pause", "member_support", "weights", "prior",
                                               "params")},
            "outings": {k: outings[k] for k in ("groups", "sessions", "weights", "prior", "params")},
            "same_thing": {"pairs": _pairs(thing_pairs), "scores": [float(x) for x in thing_scores],
                           "cutoff": cutoff, "weights": thing_model.table(), "prior": thing_model.prior,
                           "groups": sorted(sorted(records[i].id for i in g) for g in thing_groups if len(g) > 1),
                           "training": thing_trace[-1].get("training")},
            "suggestions": {"published": published, "rows": suggestions},
            "series": {"visits": [v.files for v in visits], "groups": found},
        }


COMMANDS = {"build": build, "compute": compute}

if __name__ == "__main__":
    print(json.dumps(COMMANDS[sys.argv[1]](*sys.argv[2:]), ensure_ascii=False))
