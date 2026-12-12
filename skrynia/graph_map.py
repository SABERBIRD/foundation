"""Sparse map of archive files. Coordinates are independent of the displayed votes."""

from collections import defaultdict
import math
from uuid import uuid4

import numpy as np

from . import fusion, graphs as G


SUMMARY = "all"
QUESTIONS = {"outing": "Одна зйомка", "thing": "Та сама річ"}
# Use the established visual candidate budget for local links in other map layers.
NEIGHBOURS = 8


def average(columns):
    """Average available evidence without turning missing values into zero votes."""
    values = np.stack(columns)
    known = np.isfinite(values)
    counts = known.sum(axis=0)
    return np.divide(np.nansum(values, axis=0), counts,
                     out=np.full(counts.shape, np.nan), where=counts > 0)


def combine_families(by_family):
    """Each evidence family contributes once, even when used by several questions."""
    return average([average(votes) for votes in by_family.values()])


def score_levels(graph, levels):
    """Map the graph's own ordered levels to a signed, exploratory display scale."""
    if isinstance(graph, G.Time):
        bands = ((0, 7), (7, 12), (12, 17), (17, 20))
        scale = np.concatenate([np.linspace(1, -1, right - left) for left, right in bands])
    elif isinstance(graph, G.People):
        scale = np.array([1, -1, 0])
    elif isinstance(graph, G.SharedLabels):
        scale = np.linspace(1, 0, len(graph.levels))
    else:
        scale = np.linspace(1, -1, len(graph.levels))
    return np.where(levels >= 0, scale[np.maximum(levels, 0)], np.nan)


class ArchiveLook(G.Look):
    """Expose the measured cosine even in small archives without calibrated look buckets."""

    levels = ["виміряна косинусна схожість"]

    def prepare(self, F):
        pass

    def level(self, a, b):
        return 0 if a.look is not None and b.look is not None else None


def local_links(F):
    """Map-only candidate links for the facts graphs that have no blocking rule."""
    from scipy.spatial import cKDTree

    pairs = set()
    buckets = defaultdict(list)
    for i, f in enumerate(F):
        keys = [("colour", x) for x in f.colours or {}]
        keys += [("arrival", x) for x in f.arrivals or ()]
        keys.extend((field, value) for field in ("ext", "kind_pic", "people")
                    if (value := getattr(f, field)) is not None and value != "")
        for key in keys:
            buckets[key].append(i)
    for ids in buckets.values():
        if len(ids) > 1:
            # A ring preserves connectivity and keeps broad categories linear in their size.
            pairs.update(tuple(sorted((i, j))) for i, j in zip(ids, ids[1:] + ids[:1]) if i != j)

    for field in ("t", "sharp", "brightness"):
        ordered = sorted((getattr(f, field), i) for i, f in enumerate(F) if getattr(f, field) is not None)
        pairs.update(tuple(sorted((i, j))) for (_, i), (_, j) in zip(ordered, ordered[1:]))

    points = [(i, f.gps) for i, f in enumerate(F) if f.gps and np.isfinite(f.gps).all()]
    if len(points) > 1:
        # Chord distance on the sphere finds the geographic neighbours across the date line too.
        ids, coords = zip(*points)
        lat, lon = np.radians(coords).T
        xyz = np.column_stack((np.cos(lat) * np.cos(lon), np.cos(lat) * np.sin(lon), np.sin(lat)))
        _, neighbours = cKDTree(xyz).query(xyz, k=min(NEIGHBOURS + 1, len(ids)))
        pairs.update(tuple(sorted((ids[i], ids[j]))) for i, row in enumerate(neighbours)
                     for j in row if i != j)

    # Give each point one archive-wide comparison so the overview includes disagreement
    # even when the training candidates for a point are all its closest neighbours.
    pairs.update(tuple(sorted((i, i + len(F) // 2))) for i in range((len(F) + 1) // 2) if len(F) > 1)
    return pairs


def edge_subset(scores, endpoints, count, limit=4, *, attractive=False):
    """Keep a small, symmetric union of each file's strongest directed links."""
    known = np.flatnonzero(np.isfinite(scores) & ((scores > 0) if attractive else (scores != 0)))
    ordered = known[np.argsort(-np.abs(scores[known]), kind="stable")]
    degree = np.zeros(count, dtype=np.int32)
    chosen = []
    for k in ordered:
        a, b = endpoints[k]
        if degree[a] < limit or degree[b] < limit:
            chosen.append(int(k))
            degree[a] += 1
            degree[b] += 1
    return chosen


def layout_points(count, links, strengths):
    """Embed each component using three weighted-distance landmarks, then pack in 2D."""
    from scipy.sparse import csr_matrix
    from scipy.sparse.csgraph import connected_components, dijkstra

    if count == 0:
        return []
    network = csr_matrix((1 / strengths, (links[:, 0], links[:, 1])), shape=(count, count))
    network = network + network.T
    size, memberships = connected_components(network)
    components = [[] for _ in range(size)]
    for i, component in enumerate(memberships):
        components[component].append(i)
    components.sort(key=lambda members: (-len(members), members[0]))
    points = np.empty((count, 2))

    def embed(ids):
        if len(ids) == 1:
            return np.array([[0.5, 0.5]])
        graph = network[ids][:, ids]
        start = int(dijkstra(graph, indices=0).argmax())
        da = dijkstra(graph, indices=start)
        finish = int(da.argmax())
        db = dijkstra(graph, indices=finish)
        span = da[finish]
        x = (da * da - db * db + span * span) / (2 * span)
        height = da * da - x * x
        top = int(height.argmax())
        if height[top] <= 1e-9:
            y = np.full(len(ids), 0.5)
        else:
            dc = dijkstra(graph, indices=top)
            y = (da * da - dc * dc + da[top] ** 2 - 2 * x * x[top]) / (2 * math.sqrt(height[top]))
        xy = np.column_stack((x, y))
        spread = np.ptp(xy, axis=0)
        scale = max(float(spread.max()), 1e-9)
        xy = (xy - (xy.min(axis=0) + spread / 2)) / scale * 0.82 + 0.5
        # Tied measurements can put several files at exactly the same place. Spread
        # such points slightly so they can be selected separately when zoomed.
        coincident = defaultdict(list)
        for i, position in enumerate(xy.round(6)):
            coincident[tuple(position)].append(i)
        for tied in coincident.values():
            if len(tied) > 1:
                angle = np.arange(len(tied)) * math.pi * (3 - math.sqrt(5))
                radius = 0.035 * np.sqrt((np.arange(len(tied)) + 1) / len(tied))
                xy[tied] += np.column_stack((np.cos(angle), np.sin(angle))) * radius[:, None]
        return xy

    def pack(groups, x, y, w, h):
        if len(groups) == 1:
            ids = groups[0]
            points[ids] = embed(ids) * (w, h) + (x, y)
            return
        mass = np.cumsum([len(ids) for ids in groups])
        # Split rectangles by their number of files. This gives a single isolated
        # point the same allotted area as a point in a connected component.
        middle = max(1, min(len(groups) - 1, int(np.searchsorted(mass, mass[-1] / 2)) + 1))
        share = float(mass[middle - 1] / mass[-1])
        if w >= h:
            cut = w * share
            pack(groups[:middle], x, y, cut, h)
            pack(groups[middle:], x + cut, y, w - cut, h)
        else:
            cut = h * share
            pack(groups[:middle], x, y, w, cut)
            pack(groups[middle:], x, y + cut, w, h - cut)

    pack(components, 0, 0, 1, 1)
    return points.round(6).tolist()


def visual_votes(values):
    """Translate normalized display strengths to the legend without conflating unknown and neutral."""
    return [round(float(v) * 99) if np.isfinite(v) else None for v in values]


class ArchiveMap:
    def __init__(self, records, dates, parents, label_names=None):
        self.records = records
        self.label_names = label_names or {}
        self.token = uuid4().hex
        self.index = {f.id: i for i, f in enumerate(records)}
        self.nodes = [{"id": f.id, "name": f.names[0] if f.names else f.id[:12],
                       "date": (dates.get(f.id) or "")[:19], "ext": f.ext, "kind": f.kind}
                      for f in records]
        signals = [ArchiveLook() if isinstance(g, G.Look) else g for g in fusion.event_graphs()]
        self.raw = {g.name: g for g in [*signals, G.SharedLabels(parents), G.Arrival(), G.ImageQuality(), G.People()]}
        for graph in self.raw.values():
            graph.prepare(records)
        self.options = [{"id": SUMMARY, "label": "Усі графи", "group": "Збірні"}]
        self.options += [{"id": k, "label": v, "group": "Збірні"} for k, v in QUESTIONS.items()]
        self.options += [{"id": "raw:" + name, "label": name, "group": "Окремі"} for name in self.raw]

        # The same exact nearest neighbours serve both questions. Only the outing
        # candidate rule applies its time window.
        look = G.look_candidates(records)
        outing = G.candidates(records, by_rule=True, k_look=0)
        outing["look"] = {(a, b) for a, b in look if records[a].t is None or records[b].t is None
                          or abs(records[a].t - records[b].t) <= 7 * G.DAY}
        outing_pairs = sorted(set().union(*outing.values()))
        outing_model, _ = fusion.learn_outing(records, outing_pairs, outing)
        question = fusion.SAME_THING
        thing_graphs = question.graphs(parents)
        thing = question.candidates(records, thing_graphs, look_pairs=look)
        thing_pairs = sorted(set().union(*thing.values()))
        thing_model, _ = fusion.learn(records, thing_pairs, graphs=thing_graphs, by_rule=thing, question=question)
        self.models = {"outing": outing_model, "thing": thing_model}
        self.cutoffs = {"outing": 0.5, "thing": question.cutoff(records, thing_model, thing["labels"])}

        links = sorted(set(outing_pairs) | set(thing_pairs) | local_links(records))
        self.links = np.asarray(links, dtype=np.int32).reshape(-1, 2)
        # Chunk pair evidence so intermediates scale with the working batch.
        columns = defaultdict(list)
        for first in range(0, len(links), 16_384):
            for key, values in self.score(links[first:first + 16_384]).items():
                columns[key].append(values.astype(np.float32))
        self.scores = {o["id"]: np.concatenate(columns[o["id"]]) if columns[o["id"]] else np.empty(0)
                       for o in self.options}
        self.layouts = {}

    def score(self, pairs):
        votes = defaultdict(list)
        scores = {}
        graph_list = list(self.raw.values())
        raw_levels = fusion._levels(self.records, pairs, graph_list)
        for i, g in enumerate(graph_list):
            if isinstance(g, ArchiveLook):
                values = np.array([np.clip(float(self.records[a].look @ self.records[b].look), -1, 1)
                                   if level >= 0 else np.nan for (a, b), level in zip(pairs, raw_levels[:, i])])
            else:
                values = score_levels(g, raw_levels[:, i])
            scores["raw:" + g.name] = values
            votes[g.family].append(values)
        for key, model in self.models.items():
            levels = fusion._levels(self.records, pairs, model.graphs)
            if len(pairs):
                p = model.score(levels)
                eps = np.finfo(float).eps
                cutoff = min(1 - eps, max(eps, self.cutoffs[key]))
                # Convert odds relative to this question's decision boundary. This puts
                # both questions on the same display scale with neutral at their own cut.
                total = (p - cutoff) / (p + cutoff - 2 * p * cutoff)
                scores[key] = np.where((levels >= 0).any(axis=1), total, np.nan)
            else:
                scores[key] = np.empty(0)
            for c, (g, weights) in enumerate(zip(model.graphs, model.weights())):
                level = levels[:, c]
                votes[g.family].append(np.where(level >= 0, np.tanh(weights[np.maximum(level, 0)] / 2), np.nan))
        scores[SUMMARY] = combine_families(votes)
        return scores

    def overview(self, key):
        scores = self.scores[key]
        totals = np.zeros(len(self.records))
        counts = np.zeros(len(self.records), dtype=int)
        known = np.isfinite(scores)
        for endpoint in self.links[known].T:
            np.add.at(totals, endpoint, scores[known])
            np.add.at(counts, endpoint, 1)
        values = np.divide(totals, counts, out=np.full(len(totals), np.nan), where=counts > 0)
        return visual_votes(values), counts.tolist()

    def positions(self, key):
        if key not in self.layouts:
            scores = self.scores[key]
            edges = edge_subset(scores, self.links, len(self.records), limit=NEIGHBOURS, attractive=True)
            self.layouts[key] = layout_points(len(self.records), self.links[edges], scores[edges])
        return self.layouts[key]

    def lines(self, key):
        scores = self.scores[key]
        edges = edge_subset(scores, self.links, len(self.records))
        # Keep the overview legible. Selecting a point checks every other file.
        if len(edges) > 16_000:
            edges = [edges[i] for i in np.linspace(0, len(edges) - 1, 16_000, dtype=int)]
        return [[int(a), int(b), round(float(scores[k]) * 99)] for k in edges for a, b in [self.links[k]]]

    def focus(self, key, anchor):
        a = self.index[anchor]
        others = [i for i in range(len(self.records)) if i != a]
        scores = self.score([(a, i) for i in others])[key]
        values = visual_votes(scores)
        values.insert(a, None)
        order = sorted((k for k, value in enumerate(scores) if np.isfinite(value) and value != 0),
                       key=lambda k: -abs(scores[k]))[:64]
        return values, [[a, others[k], values[others[k]]] for k in order]

    def detail(self, anchor, target):
        i, j = self.index[anchor], self.index[target]
        a, b = self.records[i], self.records[j]
        result = self.score([(i, j)])

        def measure(graph):
            value = graph.level(a, b)
            if value is None:
                return None
            text = graph.levels[value]
            if isinstance(graph, G.SharedLabels):
                label = self.label_names.get(graph.witness(a, b))
                if label:
                    text = f"{label} · {text}"
            if isinstance(graph, G.Place):
                km = G.km(a.gps, b.gps)
                text = f"{km * 1000:.0f} м" if km < 1 else f"{km:.2f} км"
            if isinstance(graph, G.Time):
                gap = abs(a.t - b.t)
                if gap >= G.DAY:
                    text = f"{gap / G.DAY:.1f} діб · {text}"
                elif gap >= G.HOUR:
                    text = f"{gap / G.HOUR:.1f} год · {text}"
                elif gap >= G.MIN:
                    text = f"{gap / G.MIN:.1f} хв · {text}"
                else:
                    text = f"{gap:.0f} с · {text}"
            if isinstance(graph, G.Look):
                text = f"{text} · косинус {float(a.look @ b.look):.2f}"
            return text

        raw = [{"graph": name, "level": measure(g), "score": visual_votes(result["raw:" + name])[0]}
               for name, g in self.raw.items()]
        questions = {}
        for key, model in self.models.items():
            signals = []
            for g, weights in zip(model.graphs, model.weights()):
                level = g.level(a, b)
                signals.append({"graph": g.name, "level": measure(g),
                                "score": round(99 * math.tanh(float(weights[level]) / 2)) if level is not None else None})
            questions[key] = signals
        return {"scores": {key: visual_votes(values)[0] for key, values in result.items()},
                "signals": raw, "questions": questions}
