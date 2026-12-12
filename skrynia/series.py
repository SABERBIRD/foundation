"""Review recurring subjects across separate Stage 3 outings."""
from collections import Counter, defaultdict
from dataclasses import dataclass
from datetime import datetime
from itertools import combinations
import json
import math
from statistics import median

import numpy as np
from scipy.spatial import cKDTree

from . import db, fusion, graphs


@dataclass
class Visit:
    files: list
    look: np.ndarray | None
    gps: np.ndarray | None
    labels: set
    calendar: dict


def summarise(frames):
    looks = [f.look for f in frames if f.look is not None]
    centre = np.mean(looks, axis=0) if looks else None
    if centre is not None:
        length = np.linalg.norm(centre)
        centre = centre / length if length else None
    positions = [f.gps for f in frames if f.gps is not None]
    labels = Counter(label for f in frames for label in (f.user_labels or ()))
    times = [f.t for f in frames if f.t is not None]
    calendar = {}
    if times:
        date = datetime.fromtimestamp(median(times))
        calendar.update(weekday=date.weekday(), day=date.day, month=date.month,
                        season=date.month % 12 // 3, year=date.year, anniversary=(date.month, date.day))
    clocks = [f.t for f in frames if f.t is not None and f.reliable]
    if clocks:
        calendar["hour"] = datetime.fromtimestamp(median(clocks)).hour
    return Visit(sorted(f.id for f in frames), centre, np.median(positions, axis=0) if positions else None,
                 {label for label, count in labels.items() if 2 * count >= len(frames)}, calendar)


def neighbours(visits, attr, radius):
    indices = [i for i, v in enumerate(visits) if getattr(v, attr) is not None]
    if not indices:
        return
    points = np.stack([getattr(visits[i], attr) for i in indices])
    if attr == "gps":
        lat, lon = np.radians(points).T
        points = np.column_stack((np.cos(lat)*np.cos(lon), np.cos(lat)*np.sin(lon), np.sin(lat)))
        radius = 2 * math.sin(radius / 2)
    for i, j in cKDTree(points).query_pairs(radius, output_type="ndarray"):
        yield indices[i], indices[j]


def calendar_levels(a, b):
    for key in a:
        if key not in b:
            continue
        if key == "anniversary" and a["year"] == b["year"]:
            continue
        match = (a[key] - b[key]) % 24 in (0, 1, 23) if key == "hour" else a[key] == b[key]
        yield key, match


def calendar_weights(visits, examples, controls):
    """Fit separate, smoothed likelihood ratios from content anchors and background pairs."""
    def frequencies(pairs):
        counts = Counter()
        for a, b in pairs:
            counts.update(calendar_levels(visits[a].calendar, visits[b].calendar))
        return counts

    positive, background = frequencies(examples), frequencies(controls)
    weights = {}
    for key, match in positive:
        n = positive[key, True] + positive[key, False]
        m = background[key, True] + background[key, False]
        if m:
            base = (background[key, match] + 1) / (m + 2)
            observed = (positive[key, match] + 4 * base) / (n + 4)
            weights[key, match] = math.tanh(math.log(observed / base))
    return weights


def find(visits):
    # Block pairs on a comparable subject. A calendar-only pair cannot enter a series.
    signals = defaultdict(set)
    for pair in neighbours(visits, "look", math.sqrt(2 * (1 - .83))):
        signals[pair].add("вигляд")
    for pair in neighbours(visits, "gps", .3 / 6371):
        signals[pair].add("місце")
    labels = defaultdict(list)
    for i, visit in enumerate(visits):
        for label in visit.labels:
            labels[label].append(i)
    rarity = {label: 1 - (len(indices) - 1) / max(1, len(visits) - 1)
              for label, indices in labels.items()}
    for label, indices in labels.items():
        # Broad labels can support a visual or spatial candidate. Avoid expanding a ubiquitous
        # label into every pair when even the strongest calendar vote could not qualify it.
        if rarity[label] + .4 >= .95:
            for pair in combinations(indices, 2):
                signals[pair].add("мітки")

    def label_vote(a, b):
        return max((rarity[label] for label in a.labels & b.labels), default=0.)

    anchors = [pair for pair, cues in signals.items() if len(cues) >= 2]
    controls = sorted(graphs.random_pairs(len(visits), 10000))
    weights = calendar_weights(visits, anchors, controls)
    edges = {}
    for pair, cues in signals.items():
        a, b = (visits[i] for i in pair)
        calendar = sum(weights.get(level, 0.) for level in calendar_levels(a.calendar, b.calendar))
        shared = label_vote(a, b)
        look = float(a.look @ b.look) if "вигляд" in cues else 0.
        content = look + .75 * ("місце" in cues) + shared
        # Bound the combined contribution of correlated dates. Strong matching content can
        # recur on a different schedule. A common label alone supplies almost no evidence.
        score = content + .4 * math.tanh(calendar)
        if score >= .95 or shared >= .95:
            edges[pair] = score

    owners = list(range(len(visits)))
    groups = {i: {i} for i in owners}
    for a, b in sorted(edges, key=lambda pair: (-edges[pair], pair)):
        x, y = owners[a], owners[b]
        if x == y or not all(tuple(sorted((i, j))) in edges for i in groups[x] for j in groups[y]):
            continue
        for j in groups[y]:
            owners[j] = x
        groups[x].update(groups.pop(y))
    return [[visits[i].files for i in sorted(group)] for group in groups.values() if len(group) > 1]


def review(con):
    revision = fusion.thing_revision(con)
    row = con.execute("SELECT value FROM meta WHERE key='fusion_series'").fetchone()
    cached = json.loads(row[0]) if row else {}
    if cached.get("inputs") == revision:
        return
    outings = fusion.review_events(con, "outing")
    facts = {f.id: f for f in fusion.SAME_THING.load(con)}
    visits = []
    for session in outings["sessions"]:
        frames = [facts[f] for p in session for f in outings["groups"][p] if f in facts]
        if frames:
            visits.append(summarise(frames))
    groups = find(visits)
    now = db.now()

    def signature(group):
        return tuple(sorted(tuple(sorted(visit)) for visit in group))

    previous = {signature(g["visits"]): g["found"] for g in cached.get("groups", [])}
    result = {"inputs": revision, "groups": [
        {"visits": group, "found": previous.get(signature(group), now)} for group in groups]}
    with con:
        con.execute("BEGIN IMMEDIATE")
        if fusion.thing_revision(con) == revision:
            con.execute("INSERT OR REPLACE INTO meta VALUES('fusion_series',?)", (db.dumps(result),))
