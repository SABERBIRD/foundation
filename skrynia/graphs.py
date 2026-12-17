"""Graphs over facts (docs/fusion-graph.md): each graph answers one narrow question about a PAIR of files
with a LEVEL ("same camera, under a minute apart", "same folder", "no GPS on one of them" = unknown).
A graph never says how much its level is worth: that is learned per archive (fusion.py, EM), so the
same graph is strong in one archive and useless in another.

Graphs that copy each other belong to one family; a family votes once (docs/fusion-graph.md, point 3).
Today every family has one graph, and graphs that would be correlated are already combined inside one
graph (time × camera; folder × name sequence).

`candidates` is the cheap blocking step: only pairs that could plausibly belong together are scored
(same camera within days, neighbours in time, neighbours by name in a folder, same picture, same GPS
cell). Cost grows about linearly with the archive.
"""

import math
import random
import numpy as np

from .facts import Facts

MIN, HOUR, DAY = 60.0, 3600.0, 86400.0


class Graph:
    rule = ""                       # the blocking rule built from this graph (its m is not learned there)
    unseen: dict = {}               # level → vote, only for levels learning cannot see (documented per graph)
    name = ""
    family = ""
    levels: list[str] = []          # human-readable, most "together" first
    # runs of levels that are ordered by closeness: a farther level may never vote MORE "together" than a
    # closer one (user, 2026-12-08: "same camera, over a week" was learned as +0.9 and glued months together)
    monotone: list = []

    def level(self, a: Facts, b: Facts):
        """Index into `levels`, or None = this graph does not know."""
        raise NotImplementedError

    def votes(self, weights):
        return weights

    def prepare(self, F) -> None:
        """Calibrate on this archive before scoring (most graphs need nothing)."""

    def params(self) -> dict:
        """What `prepare` found — kept with the learned weights so a page can score again."""
        return {}

    def set_params(self, p: dict) -> None:
        pass


def _bin(x, edges):
    for k, e in enumerate(edges):
        if x <= e:
            return k
    return len(edges)


class Time(Graph):
    rule = "time"
    """Time gap, judged by how much the clocks can be trusted. Each camera is its own clock: a gap is
    precise only between two reliable times of the SAME camera; between cameras clocks may be off by
    minutes or hours; a weak date (file name, mtime, document) knows the day, not the moment."""
    name, family = "час", "time"
    monotone = [range(0, 7), range(7, 12), range(12, 17), range(17, 20)]
    SAME = [MIN, 10 * MIN, HOUR, 6 * HOUR, DAY, 7 * DAY]
    OTHER = [10 * MIN, HOUR, 6 * HOUR, DAY]
    WEAK = [DAY, 3 * DAY]
    levels = ([f"та сама камера, {s}" for s in ("≤ 1 хв", "≤ 10 хв", "≤ 1 год", "≤ 6 год", "≤ доби", "≤ тижня", "> тижня")]
              + [f"різні камери, {s}" for s in ("≤ 10 хв", "≤ 1 год", "≤ 6 год", "≤ доби", "> доби")]
              + [f"камера невідома, {s}" for s in ("≤ 10 хв", "≤ 1 год", "≤ 6 год", "≤ доби", "> доби")]
              + [f"неточна дата, {s}" for s in ("≤ доби", "≤ 3 діб", "далі")])

    def level(self, a, b):
        if a.t is None or b.t is None:
            return None
        gap = abs(a.t - b.t)
        if a.reliable and b.reliable:
            if a.camera and b.camera:
                if a.camera == b.camera:
                    return _bin(gap, self.SAME)
                return 7 + _bin(gap, self.OTHER)
            # one of them has no camera in EXIF: "don't know which camera" is not "different cameras"
            # (on the user's archive whole photographer's shoots were "different cameras", 2026-12-08)
            return 12 + _bin(gap, self.OTHER)
        return 17 + _bin(gap, self.WEAK)


class Device(Graph):
    """Same camera model (known for both)."""
    name, family = "камера", "device"
    levels = ["та сама камера", "різні камери"]

    def level(self, a, b):
        if not a.camera or not b.camera:
            return None
        return 0 if a.camera == b.camera else 1


class Location(Graph):
    rule = "folder"
    """Where the files lay: the full path tells "Slide 1" in two folders apart; consecutive numbers in one
    folder are strong evidence of one go; a sibling folder (same parent) is weaker."""
    name, family = "де лежить", "location"
    levels = ["та сама папка, номери поруч", "та сама папка", "сусідня папка", "інша папка"]

    def level(self, a, b):
        if not a.folders or not b.folders:
            return None
        common = set(a.folders) & set(b.folders)
        if common:
            for pa, na in a.seqs:
                for pb, nb in b.seqs:
                    if pa == pb and abs(na - nb) <= 10:
                        return 0
            return 1
        pa = {f.rsplit("/", 1)[0] for f in a.folders if "/" in f}
        pb = {f.rsplit("/", 1)[0] for f in b.folders if "/" in f}
        return 2 if pa & pb else 3


def _ham(x, y):
    return bin(int(x, 16) ^ int(y, 16)).count("1")


class Picture(Graph):
    """The same picture (pixels, or dHash: resized, recompressed, sent through a messenger).
    Its top level cannot be learned: a copy sent through a messenger has another date and another folder,
    so the pairs the other graphs teach on never contain it. "The same picture" is the same shot by
    definition — only a hash collision can make it wrong — so this level has a stated vote (`unseen`),
    used only while the archive itself shows too few such pairs to learn from."""
    rule = "picture"
    unseen = {0: 6.0}
    name, family = "той самий кадр", "picture"
    monotone = [range(0, 3)]
    levels = ["той самий кадр", "дуже схожий", "різні"]

    def level(self, a, b):
        if a.pixel and a.pixel == b.pixel:
            return 0
        if not a.dhash or not b.dhash:
            return None
        h = _ham(a.dhash, b.dhash)
        return 0 if h <= 6 else (1 if h <= 12 else 2)



class ThingPicture(Picture):
    """A copy corroborates identity. Different frames can still show the same object."""

    def votes(self, weights):
        weights[2] = 0.0
        return weights


def km(p, q):
    la1, lo1, la2, lo2 = map(math.radians, (p[0], p[1], q[0], q[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 6371 * 2 * math.asin(math.sqrt(min(1.0, h)))


class Place(Graph):
    rule = "gps"
    name, family = "GPS", "gps"
    monotone = [range(0, 4)]
    levels = ["≤ 300 м", "≤ 3 км", "≤ 30 км", "далі"]

    def level(self, a, b):
        if not a.gps or not b.gps:
            return None
        return _bin(km(a.gps, b.gps), [0.3, 3, 30])


class Colour(Graph):
    """Named colours of the picture (tier 2, no AI): share of colours in common."""
    name, family = "кольори", "colour"
    monotone = [range(0, 3)]
    levels = ["майже ті самі", "частково", "різні"]

    def level(self, a, b):
        if not a.colours or not b.colours:
            return None
        sa, sb = set(a.colours), set(b.colours)
        j = len(sa & sb) / len(sa | sb)
        return 0 if j >= 0.6 else (1 if j >= 0.3 else 2)


class Format(Graph):
    """Format and resolution: a shoot is mostly one camera setting; a JPEG among PNGs got there differently."""
    name, family = "формат", "format"
    levels = ["той самий формат і розмір", "той самий формат", "різні"]

    def level(self, a, b):
        if not a.ext or not b.ext:
            return None
        if a.ext != b.ext:
            return 2
        if a.w and b.w and {a.w, a.h} == {b.w, b.h}:
            return 0
        return 1


class Look(Graph):
    """How alike two pictures look (CLIP image vectors, cosine). The levels are not hand-set thresholds:
    they are calibrated on this archive by how rare such a likeness is among RANDOM pairs — "as alike as
    only 1 random pair in 1000 / 100 / 20" — so another model or another archive re-calibrates itself."""
    rule = "look"
    name, family = "вигляд", "look"
    monotone = [range(0, 5)]
    RARE = (0.001, 0.01, 0.05, 0.25)
    levels = ["дуже схожі (як 1 з 1000 випадкових пар)", "схожі (1 зі 100)", "трохи схожі (1 з 20)",
              "звичайно", "різні"]

    def __init__(self):
        self.edges = None                       # cosine thresholds, highest first

    def prepare(self, F, k=20000, seed=7):
        idx = [i for i, f in enumerate(F) if f.look is not None]
        if len(idx) < 50:
            self.edges = None
            return
        rng = np.random.default_rng(seed)
        a = rng.choice(idx, k)
        b = rng.choice(idx, k)
        keep = a != b
        A = np.stack([F[i].look for i in a[keep]])
        B = np.stack([F[i].look for i in b[keep]])
        cos = (A * B).sum(1)
        self.edges = [float(np.quantile(cos, 1 - r)) for r in self.RARE]

    def params(self):
        return {"edges": self.edges}

    def set_params(self, p):
        self.edges = p.get("edges")

    def level(self, a, b):
        if self.edges is None or a.look is None or b.look is None:
            return None
        c = float(np.dot(a.look, b.look))
        for k, e in enumerate(self.edges):
            if c >= e:
                return k
        return len(self.edges)



def separation_cut(matches, controls):
    """Choose the observed boundary with the largest sensitivity minus false-positive rate."""
    matched, chance = np.sort(matches), np.sort(controls)
    if not len(matched) or not len(chance):
        return None
    choices = np.unique(np.r_[matched, chance])
    contrast = (np.searchsorted(chance, choices) / len(chance)
                - np.searchsorted(matched, choices) / len(matched))
    best = int(contrast.argmax())
    return float(choices[best]) if contrast[best] > 0 else None


class ThingLook(Look):
    """Visual levels for the same-thing question, calibrated with independent positives."""

    levels = ["найвища схожість", "дуже схожі", "схожі", "звичайно", "різні"]

    def __init__(self):
        super().__init__()
        self.examples = set()

    def prepare(self, F, k=20000, seed=7):
        controls = [
            float(F[a].look @ F[b].look)
            for a, b in random_pairs(len(F), min(k, 10 * len(F)), seed)
            if (a, b) not in self.examples and F[a].look is not None and F[b].look is not None
        ]
        examples = [float(F[a].look @ F[b].look) for a, b in sorted(self.examples)
                    if F[a].look is not None and F[b].look is not None]
        # Equal weight for independent references and random controls, regardless of their sizes.
        boundary = separation_cut(examples, controls)
        if boundary is None:
            super().prepare(F, k=k, seed=seed)
            return
        self.edges = [max(boundary, float(np.quantile(examples, fraction))) for fraction in (.75, .5)]
        self.edges += [boundary, min(boundary, float(np.median(controls)))]



class Kind(Graph):
    """What kind of picture: photo / screenshot / digital drawing / sketch on paper / document (CLIP, by the
    nearest of a few text prompts — clip.KINDS). A screenshot among the photos of a shoot got there otherwise."""
    name, family = "що це", "kind"
    levels = ["той самий вид", "різний вид"]

    def level(self, a, b):
        if not a.kind_pic or not b.kind_pic:
            return None
        return 0 if a.kind_pic == b.kind_pic else 1



class Arrival(Graph):
    """Import batch and folder together. Shares evidence with Location."""
    name, family = "надійшли разом", "location"
    levels = ["спільна папка в одному імпорті", "спільний імпорт", "окремі імпорти"]

    def level(self, a, b):
        if not a.arrivals or not b.arrivals:
            return None
        if a.arrivals & b.arrivals:
            return 0
        return 1 if {batch for batch, _ in a.arrivals} & {batch for batch, _ in b.arrivals} else 2


class People(Graph):
    """Presence from a person detector. Missing detector results remain unknown."""
    name, family = "люди в кадрі", "people"
    levels = ["люди в обох кадрах", "в одному з двох", "немає в обох"]

    def level(self, a, b):
        if a.people is None or b.people is None:
            return None
        return 2 - int(a.people) - int(b.people)


class ImageQuality(Graph):
    """Compare brightness and sharpness, scaled to the archive's observed variation."""
    name, family = "світло й різкість", "quality"
    levels = ["ближча чверть", "ближча половина", "дальша половина"]

    def __init__(self):
        self.edges = {}
        self.scale = {}

    def prepare(self, F):
        pairs = random_pairs(len(F), min(20_000, len(F)))
        for field in ("brightness", "sharp"):
            differences = [self.difference(field, F[a], F[b]) for a, b in pairs]
            differences = [value for value in differences if value is not None]
            if differences and (median := float(np.median(differences))) > 0:
                self.scale[field] = median
        distances = [self.distance(F[a], F[b]) for a, b in pairs]
        distances = [value for value in distances if value is not None]
        self.edges = np.quantile(distances, (0.25, 0.5)) if distances else []

    @staticmethod
    def difference(field, a, b):
        x, y = getattr(a, field), getattr(b, field)
        if x is None or y is None:
            return None
        if field == "sharp":
            x, y = math.log1p(x), math.log1p(y)
        return abs(x - y)

    def distance(self, a, b):
        known = [d / scale for field, scale in self.scale.items()
                 if (d := self.difference(field, a, b)) is not None]
        return sum(known) / len(known) if known else None

    def level(self, a, b):
        distance = self.distance(a, b)
        return _bin(distance, self.edges) if distance is not None else None


def probe_graphs(F, pairs, current):
    """Compare draft levels against existing graphs without giving draft graphs votes."""
    probes = [Arrival(), People(), ImageQuality()]
    sample = sorted(pairs)
    if len(sample) > 20_000:
        sample = [sample[k] for k in np.linspace(0, len(sample) - 1, 20_000, dtype=int)]

    def levels(graph):
        return [graph.level(F[i], F[j]) for i, j in sample]

    drafts = []
    base = [(graph, levels(graph)) for graph in current]
    for graph in probes:
        graph.prepare(F)
        proposal = levels(graph)
        compared = []
        for existing, observed in base:
            table = np.zeros((len(graph.levels), len(existing.levels)), dtype=int)
            for a, b in zip(proposal, observed):
                if a is not None and b is not None:
                    table[a, b] += 1
            table = table[table.sum(axis=1) > 0]
            table = table[:, table.sum(axis=0) > 0]
            n = int(table.sum())
            dim = min(table.shape, default=0) - 1
            if n and dim > 0:
                exp = np.outer(table.sum(axis=1), table.sum(axis=0)) / n
                v = float(np.sqrt((((table - exp) ** 2 / exp).sum()) / (n * dim)))
                compared.append({"graph": existing.name, "pairs": n, "v": round(v, 3)})
        drafts.append({"graph": graph.name, "known": sum(v is not None for v in proposal),
                       "compared": sorted(compared, key=lambda item: -item["v"])})
    return drafts


class SharedLabels(Graph):
    """One vote from the rarest explicitly endorsed label shared by the pair."""

    rule = "labels"
    name, family = "спільні мітки", "labels"
    # Equal steps of two bits of information about a random pair sharing the label.
    rarity = (1 / 256, 1 / 64, 1 / 16, 1 / 4)
    levels = ["до 1 з 256 пар", "до 1 з 64 пар", "до 1 з 16 пар", "до 1 з 4 пар",
              "поширена мітка"]
    monotone = [range(len(levels))]

    def __init__(self, parents=None):
        self.counts = {}
        self.files = 0
        self.parents = parents or {}
        self._ancestors = {}

    def votes(self, weights):
        # A wide shared label can contribute weak support. Its lack of specificity
        # does not refute identity established by other evidence.
        return np.maximum(weights, 0.0)

    def ancestors(self, label):
        if label not in self._ancestors:
            seen = set()
            pending = list(self.parents.get(label, ()))
            while pending:
                parent = pending.pop()
                if parent not in seen:
                    seen.add(parent)
                    pending.extend(self.parents.get(parent, ()))
            self._ancestors[label] = seen
        return self._ancestors[label]

    def prepare(self, F):
        from collections import Counter

        # Unreviewed files do not establish a label's breadth. In particular, an
        # unreviewed import cannot turn a generic label into a narrow training seed.
        self.files = sum(bool(f.user_labels) for f in F)
        self.counts = Counter(label for f in F for label in (f.user_labels or ()))

    def params(self):
        return {"counts": dict(self.counts), "files": self.files, "parents": self.parents}

    def set_params(self, params):
        self.counts = params.get("counts", {})
        self.files = params.get("files", 0)
        self.parents = params.get("parents", {})
        self._ancestors.clear()

    def level_for(self, count):
        # Sample two distinct files. Rarity is encoded in the matching level itself.
        chance = count * (count - 1) / max(1, self.files * (self.files - 1))
        return _bin(chance, self.rarity)

    def select(self, shared):
        known = shared & self.counts.keys()
        ancestors = {parent for child in known for parent in known & self.ancestors(child)
                     if child not in self.ancestors(parent)}
        return min(known - ancestors, key=lambda label: (self.counts[label], label), default=None)

    def witness(self, a, b):
        return self.select((a.user_labels or frozenset()) & (b.user_labels or frozenset()))

    def level(self, a, b):
        if not a.user_labels or not b.user_labels:
            return None
        label = self.witness(a, b)
        return self.level_for(self.counts[label]) if label is not None else None

    def candidates(self, F, neighbours):
        buckets = {}
        for i, f in enumerate(F):
            for label in f.user_labels or ():
                if label in self.counts and self.level_for(self.counts[label]) <= 2:
                    buckets.setdefault(label, []).append(i)
        pairs = set()
        for members in buckets.values():
            if len(members) <= 1:
                continue
            # A bounded, evenly spaced ring gives every file links into the entire label,
            # without relying on the order of dates or enumerating every possible pair.
            steps = min(neighbours, max(1, (len(members) - 1) // 4))
            offsets = {1 + k * (len(members) - 1) // steps for k in range(steps)}
            for i, a in enumerate(members):
                for offset in offsets:
                    b = members[(i + offset) % len(members)]
                    pairs.add((min(a, b), max(a, b)))
        return pairs

# The camera is already inside Time (same camera / different cameras): a separate camera graph would count
# the same evidence twice (docs/fusion-graph.md, point 3) — on the synthetic archive it made EM split
# "photos from the Canon" from "the rest" instead of "together" from "not together".
EVENT_GRAPHS = [Time(), Location(), Picture(), Place(), Colour(), Format(), Look(), Kind()]


# ---------------------------------------------------------------- candidate pairs (blocking)

def candidates(F: list[Facts], k_time=12, k_name=8, max_gap=3 * DAY, by_rule=False, k_look=8, focus=None):
    """Pairs worth scoring, as (i, j) with i < j into F. by_rule=True → {rule: set of pairs} (time, folder,
    picture, gps, look) — the learning step needs to know which graph chose a pair."""
    if focus is not None and not focus:
        return {} if by_rule else set()
    rules = {"time": set(), "folder": set(), "picture": set(), "gps": set(), "look": set()}
    rule = "time"

    def add(i, j):
        if i != j and (focus is None or i in focus or j in focus):
            rules[rule].add((i, j) if i < j else (j, i))
    # neighbours in time: per camera (reliable clocks) and overall
    timed = sorted((f.t, i) for i, f in enumerate(F) if f.t is not None)
    by_cam = {}
    for t, i in timed:
        by_cam.setdefault(F[i].camera if F[i].reliable else None, []).append((t, i))
    for seq in list(by_cam.values()) + [timed]:
        for x in range(len(seq)):
            for y in range(x + 1, min(len(seq), x + 1 + k_time)):
                if seq[y][0] - seq[x][0] > max_gap:
                    break
                add(seq[x][1], seq[y][1])
    # neighbours by name inside a folder
    rule = "folder"
    by_folder = {}
    for i, f in enumerate(F):
        for fo, nm in zip([p.rsplit("/", 1)[0] if "/" in p else "" for p in f.paths], f.names):
            by_folder.setdefault(fo, []).append((nm.lower(), i))
    for seq in by_folder.values():
        seq.sort()
        for x in range(len(seq)):
            for y in range(x + 1, min(len(seq), x + 1 + k_name)):
                add(seq[x][1], seq[y][1])
    rules["picture"] = picture_candidates(F, focus=focus)
    rule = "gps"
    # the same GPS cell (~1 km)
    cells = {}
    for i, f in enumerate(F):
        if f.gps:
            cells.setdefault((round(f.gps[0], 2), round(f.gps[1], 2)), []).append(i)
    for b in cells.values():
        if len(b) <= 50:
            for x in range(len(b)):
                for y in range(x + 1, len(b)):
                    add(b[x], b[y])
    rules["look"] = look_candidates(F, k=k_look, max_gap=7 * DAY, focus=focus)
    if by_rule:
        return rules
    return set().union(*rules.values())


def picture_candidates(F, focus=None):
    buckets = {}
    for i, f in enumerate(F):
        if f.pixel:
            buckets.setdefault(("pixel", f.pixel), []).append(i)
        if f.dhash and len(f.dhash) == 16:
            for q in range(4):
                buckets.setdefault((q, f.dhash[4 * q:4 * q + 4]), []).append(i)
    pairs = set()
    for (kind, _), members in buckets.items():
        if len(members) > 50:
            # An exact pixel bucket still needs edges if it is large. Popular perceptual
            # hash quarters remain ambiguous and are ignored as in the outing question.
            if kind == "pixel":
                anchor = next((i for i in members if i in focus), members[0]) if focus is not None else members[0]
                pairs.update((min(anchor, b), max(anchor, b)) for b in members if anchor != b
                             and (focus is None or anchor in focus or b in focus))
            continue
        pairs.update((a, b) for x, a in enumerate(members) for b in members[x + 1:]
                     if focus is None or a in focus or b in focus)
    return pairs


def look_candidates(F, k=8, max_gap=None, focus=None):
    """Exact nearest neighbours in bounded batches; a None gap includes all dates."""
    idx = [i for i, f in enumerate(F) if f.look is not None]
    if len(idx) < 2 or k <= 0:
        return set()
    matrix = np.stack([F[i].look for i in idx]).astype("float32")
    timed = np.array([F[i].t if F[i].t is not None else np.nan for i in idx])
    k = min(k, len(idx) - 1)
    rows = list(range(len(idx))) if focus is None else [i for i, fid in enumerate(idx) if fid in focus]
    # Limit each score block to roughly one million float scores, independent of archive size.
    batch = max(1, min(2048, (1 << 20) // len(idx))) if max_gap is None else 2048
    pairs = set()
    for start in range(0, len(rows), batch):
        block = rows[start:start + batch]
        values = -(matrix[block] @ matrix.T)
        values[np.arange(len(block)), block] = np.inf
        top = np.argpartition(values, k, axis=1)[:, :k]
        for x, neighbours in zip(block, top):
            for y in neighbours:
                if max_gap is None or np.isnan(timed[x]) or np.isnan(timed[y]) or abs(timed[x] - timed[y]) <= max_gap:
                    a, b = idx[x], idx[y]
                    pairs.add((min(a, b), max(a, b)))
    return pairs


def random_pairs(n: int, k: int, seed=1) -> list[tuple[int, int]]:
    """Random pairs: almost all of them do NOT belong together — the anchor for u (how often a level
    happens by chance), as Splink recommends."""
    rnd = random.Random(seed)
    out = set()
    if n < 2:
        return []
    k = min(k, n * (n - 1) // 2)
    while len(out) < k:
        i, j = rnd.randrange(n), rnd.randrange(n)
        if i != j:
            out.add((min(i, j), max(i, j)))
    return list(out)
