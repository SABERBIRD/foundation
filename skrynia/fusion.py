"""Fusion of many graphs into one answer (docs/fusion-graph.md).

For one question ("were these two files taken in one go?") every graph gives a level for a pair; every
level has two learned probabilities: m = how often it is seen for pairs that DO belong together, u = for
pairs that do not. The vote of a level is log(m / u); votes are added (Fellegi–Sunter record linkage).
- "don't know" (no GPS, no date) is no vote at all;
- no graph is ever sure: m and u stay inside [EPS, 1 − EPS], so one vote is at most about ±log(1/EPS);
  many graphs that say "rather not" outvote one that is very sure (the user's "hundred people" rule);
- the weights are learned from this archive itself by EM (Winkler): guess which pairs belong together,
  count the levels among them (m) and among the rest (u), re-score, repeat — so nobody has to mark files
  by hand. EM starts from u measured on random pairs (which almost never belong together, Splink's advice).

Groups are then formed without chains (docs/fusion-graph.md, point 6): pairs with P ≥ 0.5 make components;
inside each component the files are re-cut so that, on average, every piece's pairs are more likely
together than not (average linkage at 0.5) — A~B~C~…~Z does not make A and Z one event.
"""

import hashlib
import math
from copy import deepcopy
from dataclasses import dataclass
import time

import numpy as np

from . import graphs as G

EPS = 1e-3          # no probability below 0.1 % or above 99.9 % → one vote ≤ ±6.9
ROUNDS = 40         # EM rounds at most; usually converges in 10–20
TOL = 1e-4


def _levels(F, pairs, graphs):
    """[pairs × graphs] level index, −1 = unknown."""
    L = np.full((len(pairs), len(graphs)), -1, np.int16)
    for r, (i, j) in enumerate(pairs):
        a, b = F[i], F[j]
        for c, g in enumerate(graphs):
            v = g.level(a, b)
            if v is not None:
                L[r, c] = v
    return L


def _dist(L, w, n_levels):
    """Weighted share of each level per graph (unknown ignored), smoothed and kept inside [EPS, 1 − EPS]."""
    out = []
    for c, k in enumerate(n_levels):
        col = L[:, c]
        known = col >= 0
        cnt = np.bincount(col[known], weights=w[known], minlength=k).astype("float64") + 0.5
        p = cnt / cnt.sum()
        p = np.clip(p, EPS, 1 - EPS)
        out.append(p / p.sum())
    return out


class Model:
    """Learned m, u and prior for one question on one archive."""

    def __init__(self, graphs, m, u, prior, rounds, pairs):
        self.graphs, self.m, self.u, self.prior, self.rounds, self.pairs = graphs, m, u, prior, rounds, pairs

    def weights(self):
        return [graph.votes(np.log(self.m[c] / self.u[c])) for c, graph in enumerate(self.graphs)]

    def score(self, L):
        """P(together) for rows of levels."""
        W = self.weights()
        s = np.full(len(L), math.log(self.prior / (1 - self.prior)))
        for c in range(len(self.graphs)):
            col = L[:, c]
            known = col >= 0
            s[known] += W[c][col[known]]
        return 1.0 / (1.0 + np.exp(-s))

    @classmethod
    def from_table(cls, rows, prior, graphs=None, params=None):
        """Rebuild a learned model from `table()` rows (kept in meta) without learning again. A table from
        an older run (fewer graphs or levels) is refused — the caller recomputes."""
        graphs = graphs or G.EVENT_GRAPHS
        for g in graphs:
            g.set_params((params or {}).get(g.name, {}))
        by = {(r["graph"], r["level"]): r for r in rows}
        m, u = [], []
        for g in graphs:
            m.append(np.array([by[(g.name, lv)]["m"] for lv in g.levels], "float64"))
            u.append(np.array([by[(g.name, lv)]["u"] for lv in g.levels], "float64"))
        return cls(graphs, m, u, prior, 0, 0)

    def table(self):
        """For the page / journal: graph, level, m, u, vote."""
        rows = []
        weights = self.weights()
        for c, g in enumerate(self.graphs):
            for k, name in enumerate(g.levels):
                rows.append({"graph": g.name, "level": name, "m": round(float(self.m[c][k]), 7),
                             "u": round(float(self.u[c][k]), 7), "vote": round(float(weights[c][k]), 2)})
        return rows


def _non_increasing(v, w):
    """Weighted isotonic regression (pool adjacent violators): the closest non-increasing sequence."""
    blocks = []                                    # [value, weight, length]
    for x, wt in zip(v, w):
        blocks.append([float(x), float(wt), 1])
        while len(blocks) > 1 and blocks[-2][0] < blocks[-1][0]:
            b = blocks.pop()
            a = blocks[-1]
            tot = a[1] + b[1]
            a[0] = (a[0] * a[1] + b[0] * b[1]) / tot
            a[1], a[2] = tot, a[2] + b[2]
    out = []
    for val, _wt, n in blocks:
        out += [val] * n
    return np.array(out)


def learn(F, pairs, graphs=None, rnd_pairs=None, trace=None, by_rule=None,
          monotone=True, question=None) -> tuple[Model, np.ndarray]:
    """Learn m, u and the prior for one question on this archive, without anyone marking files.

    The procedure Splink recommends for Fellegi–Sunter, because plain EM on the candidate pairs failed
    on the synthetic archive (tests/bench_fusion.py) in two ways:
    - with u from random pairs and m learned on the candidates, every candidate looked "together"
      (prior → 0.98): the candidates were CHOSEN by time and folder, so of course they agree on them;
    - with both m and u learned on the candidates, EM split "photos from the Canon" from "the rest"
      instead of "together" from "not together".
    So:
    1. u — how often a level happens by chance — from random pairs (almost none belong together); fixed.
    2. m — how often a level happens for pairs that do belong together — by EM in sessions, one per
       blocking rule: on the pairs chosen by time, m is learned for every graph EXCEPT time; on the pairs
       chosen by folder, for every graph except the folder; and so on. A graph is never taught on pairs it
       chose itself. Each session has its own prior (its share of pairs that belong together).
    3. The prior for any two files of the archive: the expected number of pairs that belong together,
       divided by all pairs.
    `pairs` are the candidates to score; `by_rule` = graphs.candidates(F, by_rule=True)."""
    graphs = graphs or G.EVENT_GRAPHS
    for g in graphs:
        g.prepare(F)                                  # e.g. «вигляд»: levels calibrated on random pairs
    nl = [len(g.levels) for g in graphs]
    by_rule = by_rule if by_rule is not None else G.candidates(F, by_rule=True)
    rnd_pairs = rnd_pairs if rnd_pairs is not None else G.random_pairs(len(F), min(50000, 10 * len(F)))
    random_levels = _levels(F, rnd_pairs, graphs)
    u = _dist(random_levels, np.ones(len(rnd_pairs)), nl)
    if question:
        def index_of(rule):
            return next(i for i, graph in enumerate(graphs) if graph.rule == rule)

        visual = index_of("look")
        if graphs[visual].examples:
            controls = np.ones(len(random_levels), dtype=bool)
            for rule, levels in question.seed_levels.items():
                controls &= ~np.isin(random_levels[:, index_of(rule)], levels)
            u[visual] = _dist(random_levels[controls, visual:visual + 1], np.ones(int(controls.sum())),
                              [nl[visual]])[0]
    # Start of m: co-training seeds. Pairs that one graph is sure about at its closest level (same camera
    # within a minute; same folder with neighbouring numbers) teach the OTHER graphs what "together"
    # looks like. Plain EM from a guessed start collapsed (every pair "not together", flat weights).
    L_all = _levels(F, pairs, graphs)
    seed_levels = question.seed_levels if question else {"time": (0,), "folder": (0,)}
    own = {rule: np.array([pair in selected for pair in pairs], dtype=bool)
           for rule, selected in by_rule.items()} if question else {}
    seeds = {g.rule: np.isin(L_all[:, c], seed_levels[g.rule])
             for c, g in enumerate(graphs) if g.rule in seed_levels}
    m, anchors = [], []
    for c, g in enumerate(graphs):
        teach = np.zeros(len(pairs), bool)
        for rule, subset in seeds.items():
            if rule != g.rule:
                teach |= subset
        if g.rule in own:
            teach &= ~own[g.rule]
        count = int(teach.sum())
        if count >= 20 or (question and count):
            estimate = _dist(L_all[teach][:, [c]], np.ones(count), [nl[c]])[0]
            m.append(estimate)
            anchors.append((estimate, count))
        elif question:
            m.append(u[c].copy())
            anchors.append(None)
        else:
            p = np.array([0.5 ** x for x in range(nl[c])], "float64")
            m.append(p / p.sum())
            anchors.append(None)
    sessions = []
    positions = {pair: i for i, pair in enumerate(pairs)} if question else {}
    for rule, prs in by_rule.items():
        if len(prs) >= 50 or (question and prs):
            ordered = sorted(prs)
            if question:
                ix = [positions[pair] for pair in ordered]
                levels = L_all[ix]
                eligible = [~own[g.rule][ix] if g.rule in own else np.ones(len(ix), dtype=bool)
                            for g in graphs]
                scored = levels.copy()
                for c, g in enumerate(graphs):
                    if g.rule == rule:
                        scored[:, c] = -1
            else:
                levels = scored = _levels(F, ordered, graphs)
                eligible = [np.full(len(ordered), g.rule != rule) for g in graphs]
            sessions.append((rule, levels, scored, eligible))
    seen = [np.zeros(n, dtype=int) for n in nl]
    for _, levels, _, eligible in sessions:
        for c, mask in enumerate(eligible):
            known = levels[mask, c]
            seen[c] += np.bincount(known[known >= 0], minlength=nl[c])
    rounds = 0
    training = {}
    for _ in range(3):
        got = [[anchor] if question and anchor else [] for anchor in anchors]
        for rule, levels, scored, eligible in sessions:
            mm = [x.copy() for x in m]
            prior = 0.5
            for _r in range(ROUNDS):
                rounds += 1
                p = Model(graphs, mm, u, prior, 0, 0).score(scored)
                if question:
                    for c, mask in enumerate(eligible):
                        if mask.any():
                            mm[c] = _dist(levels[mask, c:c + 1], p[mask], [nl[c]])[0]
                else:
                    new = _dist(levels, p, nl)
                    for c, g in enumerate(graphs):
                        if g.rule != rule:
                            mm[c] = new[c]
                prior_ = float(np.clip(p.mean(), EPS, 1 - EPS))
                if abs(prior_ - prior) < TOL:
                    break
                prior = prior_
            for c, g in enumerate(graphs):
                mask = eligible[c]
                if mask.any():
                    got[c].append((mm[c], float(p[mask].sum()) if question else len(levels) * prior))
                    if trace is not None and question:
                        training.setdefault(rule, {})[g.name] = int(mask.sum())
        for c in range(len(graphs)):
            if got[c]:
                w = np.array([x[1] for x in got[c]]) + 1e-9
                avg = sum(x[0] * wi for x, wi in zip(got[c], w)) / w.sum()
                m[c] = avg / avg.sum()
    # order by closeness (graph.monotone): pool adjacent violators on the votes, weighted by how often each
    # level was seen — the learned weights stay the archive's own, only an impossible order is removed
    cnt = [np.bincount(L_all[:, c][L_all[:, c] >= 0], minlength=nl[c]).astype("float64") + 1.0
           for c in range(len(graphs))]
    for c, g in enumerate(graphs if monotone else []):   # off: the votes exactly as learned (user's switch)
        changed = False
        v = np.log(m[c] / u[c])
        for run in g.monotone:
            idx = list(run)
            new = _non_increasing(v[idx], cnt[c][idx])
            if not np.allclose(new, v[idx]):
                v[idx] = new
                changed = True
        if changed:
            m[c] = u[c] * np.exp(v)
            m[c] = np.clip(m[c] / m[c].sum(), EPS, 1 - EPS)
            m[c] = m[c] / m[c].sum()
    # levels learning cannot see (Picture "the same picture"): the graph's stated vote, until enough are seen
    for c, g in enumerate(graphs):
        for lvl, vote in g.unseen.items():
            if np.ndim(seen[c]) and seen[c][lvl] < 20:
                m[c][lvl] = min(0.5, u[c][lvl] * math.exp(vote))
                m[c] = m[c] / m[c].sum()
    # prior for two files of the archive: expected pairs together / all pairs (fixed point)
    L = L_all
    n_all = max(1, len(F) * (len(F) - 1) // 2)
    lam = min(0.5, max(len(pairs), 1) / n_all)
    for _ in range(30):
        p = Model(graphs, m, u, lam, 0, 0).score(L)
        lam_ = float(np.clip(p.sum() / n_all, 1e-9, 0.5))
        if abs(lam_ - lam) < 1e-9 + 1e-3 * lam:
            lam = lam_
            break
        lam = lam_
    model = Model(graphs, m, u, lam, rounds, len(pairs))
    if trace is not None:
        trace.append({"step": "навчання ваг (EM)", "pairs": len(pairs), "random": len(rnd_pairs), "rounds": rounds,
                      "sessions": [r for r, *_ in sessions], "prior": float(f"{lam:.3g}")})
        if question:
            trace[-1]["training"] = training
    return model, L


def groups(F, pairs, P, model, max_full=2500, score=None, cutoff=0.5) -> list[list[int]]:
    """Events from pair probabilities, without chains. Returns lists of indices into F (singles included).
    `score(L)` scores pairs not among the candidates (default: the model's own score)."""
    score = score or model.score
    from scipy.cluster.hierarchy import fcluster, linkage
    n = len(F)
    parent = list(range(n))

    def find(x):
        while parent[x] != x:
            parent[x] = parent[parent[x]]
            x = parent[x]
        return x
    for (i, j), p in zip(pairs, P):
        if p >= cutoff:
            parent[find(i)] = find(j)
    comps = {}
    for i in range(n):
        comps.setdefault(find(i), []).append(i)
    out = []
    known = {pr: p for pr, p in zip(pairs, P)}
    def exact(mem):
        # Condensed distance vector for scipy, filled in rows to bound transient pair data.
        k = len(mem)
        distances = np.empty(k * (k - 1) // 2)
        start = 0
        for i, left in enumerate(mem[:-1]):
            row = [(min(left, right), max(left, right)) for right in mem[i + 1:]]
            pending = [pair for pair in row if pair not in known]
            new = iter(score(_levels(F, pending, model.graphs))) if pending else iter(())
            distances[start:start + len(row)] = [
                1.0 - (known[pair] if pair in known else next(new)) for pair in row
            ]
            start += len(row)
        lab = fcluster(linkage(distances, "average"), t=1.0 - cutoff, criterion="distance")
        partition = {}
        for member, cluster in zip(mem, lab):
            partition.setdefault(cluster, []).append(member)
        return list(partition.values())

    def divide(mem):
        if len(mem) <= 1:
            return [mem]
        if len(mem) <= max_full:
            return exact(mem)
        # Square-root sampling keeps the cross-check linear in component size at a fixed memory cap.
        # Sample deterministically across the component; every remaining file must agree on average
        # with the anchors of the cluster it is placed in.
        width = max(2, min(len(mem), math.isqrt(max_full)))
        anchors = [mem[i * len(mem) // width] for i in range(width)]
        anchor_groups = exact(anchors)
        buckets = [group.copy() for group in anchor_groups]
        anchor_set = set(anchors)
        rejected = []
        for i in mem:
            if i in anchor_set:
                continue
            probs = score(_levels(F, [(i, j) for j in anchors], model.graphs))
            by_anchor = dict(zip(anchors, probs))
            averages = [sum(by_anchor[j] for j in group) / len(group) for group in anchor_groups]
            best = max(range(len(averages)), key=averages.__getitem__)
            if averages[best] >= cutoff:
                buckets[best].append(i)
            else:
                rejected.append(i)
        result = []
        for bucket in buckets:
            # Each accepted member was checked against the sampled cluster's average. Recurse on
            # oversized mixed clusters to check more of their pairs.
            if len(buckets) == 1 and not rejected:
                result.append(bucket)
            else:
                result.extend(divide(bucket))
        if rejected:
            # If the sample explains almost none of the component, bound the next checks by halves.
            # Otherwise resample the outliers together so a rare scene can form a group of its own.
            if len(rejected) > len(mem) // 2:
                middle = len(rejected) // 2
                result.extend(divide(rejected[:middle]))
                result.extend(divide(rejected[middle:]))
            else:
                result.extend(divide(rejected))
        return result

    for mem in comps.values():
        out.extend(divide(mem))
    return out


def _gmm1(x, k, rounds=300):
    """1-D Gaussian mixture by EM: (weights, means, sds, log-likelihood)."""
    mu = np.quantile(x, np.linspace(0.1, 0.95, k))
    sd = np.full(k, x.std() / k + 1e-3)
    w = np.full(k, 1.0 / k)
    ll = -np.inf
    for _ in range(rounds):
        pdf = w / (sd * math.sqrt(2 * math.pi)) * np.exp(-0.5 * ((x[:, None] - mu) / sd) ** 2) + 1e-300
        tot = pdf.sum(1, keepdims=True)
        ll_ = float(np.log(tot).sum())
        r = pdf / tot
        n = r.sum(0) + 1e-9
        mu = (r * x[:, None]).sum(0) / n
        sd = np.sqrt((r * (x[:, None] - mu) ** 2).sum(0) / n) + 1e-2
        w = n / n.sum()
        if ll_ - ll < 1e-6:
            break
        ll = ll_
    return w, mu, sd, ll


def rhythm(ts) -> float | None:
    """The pause that separates two outings, learned from this archive's own clock (no hand-set hours).

    Pauses between consecutive pictures come in humps on a log scale: bursts (seconds), inside an outing
    (minutes), between outings (hours to weeks). A Gaussian mixture is fitted by EM with 2–4 humps (the
    number chosen by BIC); the outing boundary is where a pause becomes as likely to belong to the LONGEST
    hump as to the one below it (the adaptive gap idea of photo event clustering: Platt et al., PhotoTOC
    2003; Cooper et al., ACM TOMCCAP 2005)."""
    fit = _pause_fit(ts)
    return fit[0] if fit else None


def _pause_fit(ts):
    t = np.unique(np.asarray([x for x in ts if x is not None], "float64"))
    if len(t) < 20:
        return None
    x = np.log1p(np.diff(t))
    best = None
    for k in (2, 3, 4):
        if len(x) < 10 * k:
            break
        w, mu, sd, ll = _gmm1(x, k)
        bic = (3 * k - 1) * math.log(len(x)) - 2 * ll
        if best is None or bic < best[0]:
            best = (bic, w, mu, sd)
    _, w, mu, sd = best
    order = np.argsort(mu)
    hi, lo = order[-1], order[-2]
    grid = np.linspace(mu[lo], mu[hi], 2000)
    a = w[lo] / sd[lo] * np.exp(-0.5 * ((grid - mu[lo]) / sd[lo]) ** 2)
    b = w[hi] / sd[hi] * np.exp(-0.5 * ((grid - mu[hi]) / sd[hi]) ** 2)
    k = int(np.argmax(b >= a)) if (b >= a).any() else len(grid) - 1
    gap = float(np.expm1(grid[k]))
    # Fit a survival probability for a gap of at least this size among the shorter modes.
    # It provides the tail likelihood for reliable clocks in the outing question.
    short = order[:-1]
    tails = [0.5 * math.erfc((grid[k] - mu[i]) / (math.sqrt(2) * sd[i])) for i in short]
    inside = float(np.dot(w[short], tails) / w[short].sum())
    return gap, inside


class OutingTime(G.Time):
    """One time vote. A learned long-gap level replaces the ordinary reliable-time level."""

    levels = G.Time.levels + ["довша за вивчену паузу між зйомками"]

    def __init__(self):
        self.gap = None
        self.inside = None

    def prepare(self, F):
        fit = _pause_fit(f.t for f in F if f.reliable)
        if fit is not None:
            self.gap, self.inside = fit

    def params(self):
        return {"gap": self.gap, "inside": self.inside}

    def set_params(self, params):
        self.gap = params.get("gap")
        self.inside = params.get("inside")

    def level(self, a, b):
        level = super().level(a, b)
        if self.gap is not None and level is not None and a.reliable and b.reliable:
            if abs(a.t - b.t) > self.gap:
                return len(self.levels) - 1
        return level


def event_graphs(outing=False):
    graphs = deepcopy(G.EVENT_GRAPHS)
    if outing:
        graphs[0] = OutingTime()
    return graphs


def learn_outing(F, pairs, by_rule, trace=None):
    graphs = event_graphs(outing=True)
    model, levels = learn(F, pairs, graphs=graphs, by_rule=by_rule, trace=trace)
    time_graph = graphs[0]
    if time_graph.inside is not None:
        # Keep other time levels in their learned proportions. Use the fitted shorter-mode
        # tail as a ceiling on m for this level; u still comes from random archive pairs.
        mass = min(model.m[0][-1], max(EPS, time_graph.inside))
        model.m[0][:-1] *= (1 - mass) / model.m[0][:-1].sum()
        model.m[0][-1] = mass
    return model, levels


def sessions(F, parts, trace=None):
    """Level 1 over the parts of level 2: outings (user, 2026-12-08: time means the outing, the folder the
    product). Why not one more learned Fellegi–Sunter question: nothing but time itself shows that two
    pictures in different product folders were one outing, so EM taught on folder-chosen pairs learns
    "same part" again (tried on the synthetic archive: not one part joined).
    So: pictures with a clock that knows the moment are laid on one time line; a pause longer than the
    learned `rhythm` ends an outing. A part is never split — it joins the outing where most of its timed
    pictures are; a part without such pictures (copy dates only) stays its own outing, so a dump folder
    copied on one day never becomes one."""
    timed = sorted((F[i].t, p) for p, part in enumerate(parts) for i in part
                   if F[i].t is not None and F[i].reliable)
    gap = rhythm([t for t, _ in timed])
    run_of, run, last = {}, 0, None
    votes = {}
    for t, p in timed:
        if last is not None and gap is not None and t - last > gap:
            run += 1
        last = t
        votes.setdefault(p, {})
        votes[p][run] = votes[p].get(run, 0) + 1
    by = {}
    for p in range(len(parts)):
        key = ("run", max(votes[p], key=votes[p].get)) if p in votes and gap is not None else ("own", p)
        by.setdefault(key, []).append(p)
    out = sorted(by.values(), key=lambda ps: -sum(len(parts[p]) for p in ps))
    if trace is not None:
        trace.append({"step": "зйомки (рівень 1)", "pause": round(gap) if gap else None,
                      "outings": sum(1 for ps in out if sum(len(parts[p]) for p in ps) > 1)})
    return out, gap


def mark_outings_changed(con, *, refresh_probes=False):
    row = con.execute("""
        INSERT INTO meta(key,value) VALUES('fusion_outings_generation','1')
        ON CONFLICT(key) DO UPDATE SET value=CAST(value AS INTEGER)+1 RETURNING value
        """).fetchone()
    if refresh_probes:
        con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('fusion_outings_probe_generation',?)", (row[0],))


def _fact_hash(f):
    """Detect changes that can affect grouping, including restored files and new embeddings."""
    raw = [f.ext, f.w, f.h, f.t, f.t_src, f.camera, f.gps, f.paths, f.names, f.seqs, f.pixel, f.dhash,
           sorted((f.colours or {}).items()), f.kind_pic]
    h = hashlib.blake2b(repr(raw).encode(), digest_size=16)
    if f.look is not None:
        h.update(f.look.tobytes())
    return h.hexdigest()


def revisit_outings(F, previous, model, hashes, trace):
    """Regroup changed files and old groups they can reach under the saved weights."""
    positions = {f.id: i for i, f in enumerate(F)}
    old_hashes = previous["fact_hashes"]
    old_groups = previous["groups"]
    original_group = {fid: k for k, group in enumerate(old_groups) for fid in group}
    changed = {fid for fid in old_hashes.keys() | hashes.keys() if old_hashes.get(fid) != hashes.get(fid)}
    touched = {original_group[fid] for fid in changed if fid in original_group}
    frontier = {positions[fid] for fid in changed if fid in positions}
    for k in touched:
        frontier.update(positions[fid] for fid in old_groups[k] if fid in positions)
    active = set()
    compared = {}
    while frontier:
        active.update(frontier)
        pairs = sorted(G.candidates(F, focus=frontier) - compared.keys())
        if pairs:
            compared.update(zip(pairs, model.score(_levels(F, pairs, model.graphs))))
        frontier = set()
        for a, b in pairs:
            if compared[a, b] < 0.5:
                continue
            for i in (a, b):
                if i in active:
                    continue
                group = original_group.get(F[i].id)
                if group is None:
                    frontier.add(i)
                elif group not in touched:
                    touched.add(group)
                    frontier.update(positions[fid] for fid in old_groups[group] if fid in positions)
        frontier.difference_update(active)
    out = [[positions[fid] for fid in group] for k, group in enumerate(old_groups) if k not in touched]
    members = sorted(active)
    if members:
        ix = {i: k for k, i in enumerate(members)}
        pairs = [pair for pair in compared if pair[0] in active and pair[1] in active]
        local_pairs = [(ix[a], ix[b]) for a, b in pairs]
        clusters = groups([F[i] for i in members], local_pairs, [compared[pair] for pair in pairs], model)
        out.extend([members[i] for i in group] for group in clusters)
    trace.append({"step": "оновлені зйомки", "files": len(active), "groups": len(touched), "pairs": len(compared)})
    return out


def events(con, trace=None, monotone=True, outing=False, previous=None) -> dict:
    """Compute both current and review-only outings. A review may reuse unchanged groups."""
    from . import facts
    t0 = time.time()
    trace = [] if trace is None else trace
    F = facts.load(con)
    trace.append({"step": "факти", "files": len(F), "s": round(time.time() - t0, 1)})
    hashes = {f.id: _fact_hash(f) for f in F} if outing else {}
    member_support = {}
    if outing and previous and "fact_hashes" in previous:
        model = Model.from_table(previous["weights"], previous["prior"], graphs=event_graphs(outing=True),
                                 params=previous["params"])
        gs = revisit_outings(F, previous, model, hashes, trace)
        trace.append({"step": "перевірка нових графів", "graphs": next(
            (row["graphs"] for row in previous["trace"] if row["step"] == "перевірка нових графів"), [])})
    else:
        t1 = time.time()
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        trace.append({"step": "пари-кандидати", "pairs": len(pairs), "s": round(time.time() - t1, 1)})
        t1 = time.time()
        if outing:
            model, L = learn_outing(F, pairs, by_rule, trace=trace)
        else:
            model, L = learn(F, pairs, trace=trace, by_rule=by_rule, monotone=monotone)
        P = model.score(L)
        trace[-1]["s"] = round(time.time() - t1, 1)
        gs = groups(F, pairs, P, model)
        if outing:
            trace.append({"step": "перевірка нових графів", "graphs": G.probe_graphs(F, pairs, model.graphs)})
    sizes = sorted((len(g) for g in gs), reverse=True)
    trace.append({"step": "групи без ланцюжків", "events": sum(1 for n in sizes if n > 1),
                  "largest": sizes[0] if sizes else 0})
    if outing:
        outs, gap = [[i] for i in range(len(gs))], None
    else:
        outs, gap = sessions(F, gs, trace)
    parts, sess = [], []
    for ps in outs:
        if sum(len(gs[p]) for p in ps) < 2:
            continue
        sess.append(list(range(len(parts), len(parts) + len(ps))))
        parts.extend(sorted((gs[p] for p in ps), key=len, reverse=True))
    if not outing:
        # Mean posterior among observed neighbours within this outing. Each compared pair
        # contributes once per endpoint. Missing evidence is neutral.
        owners = {i: outing_no for outing_no, ps in enumerate(outs) for part in ps for i in gs[part]}
        totals = np.zeros(len(F))
        counts = np.zeros(len(F), dtype=int)
        for (a, b), probability in zip(pairs, P):
            if a in owners and owners[a] == owners.get(b):
                totals[a] += probability
                totals[b] += probability
                counts[a] += 1
                counts[b] += 1
        member_support = {F[i].id: round(float(totals[i]/counts[i]), 5) for i in owners if counts[i]}
    return {"ids": [f.id for f in F], "groups": [[F[i].id for i in g] for g in parts], "sessions": sess,
            "pause": gap, "outing": outing, "fact_hashes": hashes, "member_support": member_support,
            "weights": model.table(), "params": {g.name: g.params() for g in model.graphs}, "prior": model.prior,
            "trace": trace, "seconds": round(time.time() - t0, 1)}


@dataclass(frozen=True)
class Question:
    key: str
    seed_levels: dict[str, tuple[int, ...]]

    def graphs(self, parents=None):
        # Reuse the archive's established graph families with fresh question-specific state.
        variants = {G.Look: G.ThingLook, G.Picture: G.ThingPicture}
        graphs = [variants[type(graph)]() if type(graph) in variants else graph for graph in event_graphs()]
        return [*graphs, G.SharedLabels(parents)]

    def candidates(self, F, graphs, neighbours=8, look_pairs=None):
        labels = next(g for g in graphs if isinstance(g, G.SharedLabels))
        labels.prepare(F)
        picture = G.picture_candidates(F)
        shared = labels.candidates(F, neighbours)
        visual = next(g for g in graphs if isinstance(g, G.ThingLook))
        same_picture = next(g for g in graphs if isinstance(g, G.Picture))
        visual.examples = shared | {(a, b) for a, b in picture if same_picture.level(F[a], F[b]) == 0}
        # Reserve independent examples before choosing visual candidates. The visual
        # rule does not select or teach itself on those reserved pairs.
        if look_pairs is None:
            look_pairs = G.look_candidates(F, k=neighbours)
        look = look_pairs - shared - picture
        return {"look": look, "picture": picture, "labels": shared}

    def affinities(self, F, trace=None, parents=None, omit_shared=False):
        graphs = self.graphs(parents)
        by_rule = self.candidates(F, graphs)
        pairs = sorted(set().union(*by_rule.values()))
        model, levels = learn(F, pairs, graphs=graphs, by_rule=by_rule, trace=trace, question=self)
        cutoff = self.cutoff(F, model, by_rule["labels"])
        if trace is not None:
            trace[-1]["cutoff"] = cutoff
        if omit_shared:
            levels[:, next(i for i, graph in enumerate(graphs) if isinstance(graph, G.SharedLabels))] = -1
        return model, pairs, model.score(levels), cutoff

    def analyse(self, F, trace=None, parents=None):
        model, pairs, scores, cutoff = self.affinities(F, trace, parents)
        return groups(F, pairs, scores, model, cutoff=cutoff), model, pairs

    def cutoff(self, F, model, marked_pairs):
        visual = next(g for g in model.graphs if isinstance(g, G.ThingLook))
        marks = next(g for g in model.graphs if isinstance(g, G.SharedLabels))
        picture = next(g for g in model.graphs if isinstance(g, G.Picture))
        # The same 20-example floor used for learned co-training seeds. Explicitly marked
        # objects calibrate cross-view matches. Copies are a fallback since their sites,
        # dates and formatting may all differ even though their pixels represent one frame.
        examples = marked_pairs if len(marked_pairs) >= 20 else visual.examples
        if len(examples) < 20:
            return 0.5
        controls = [(a, b) for a, b in G.random_pairs(len(F), min(50_000, 10 * len(F)))
                    if marks.level(F[a], F[b]) not in self.seed_levels["labels"]
                    and picture.level(F[a], F[b]) not in self.seed_levels["picture"]]

        def without_seeds(pairs):
            levels = _levels(F, pairs, model.graphs)
            for c, graph in enumerate(model.graphs):
                if graph.rule in self.seed_levels:
                    levels[:, c] = -1
            return model.score(levels)

        cutoff = G.separation_cut(without_seeds(sorted(examples)), without_seeds(controls))
        return cutoff if cutoff is not None else 0.5

    def load(self, con, user_id=1):
        from . import facts

        F = facts.load(con, include_sensitive=False)
        endorsed = {}
        for fid, label in con.execute("""
            SELECT s.file_id,s.label_id FROM trusted_label_statements s
            JOIN labels l ON l.id=s.label_id
            WHERE s.value>0 AND s.user_id=? AND (l.level='shared' OR l.author IS NULL OR l.author=?)
            """, (user_id, user_id)):
            endorsed.setdefault(fid, set()).add(label)
        for f in F:
            f.user_labels = frozenset(endorsed.get(f.id, ()))
        return F

    @staticmethod
    def label_parents(con):
        parents = {}
        for child, parent in con.execute("""
            SELECT from_id,to_id FROM label_links
            WHERE direction='from_to' AND confirmed=1 AND strength>0 AND source='user'
            ORDER BY from_id,to_id
        """):
            parents.setdefault(child, []).append(parent)
        return parents

    def review(self, con, user_id=1):
        t0 = time.perf_counter()
        F = self.load(con, user_id)
        trace = []
        parents = self.label_parents(con)
        results, model, pairs = self.analyse(F, trace, parents)
        grouped = sorted((g for g in results if len(g) > 1), key=lambda group: (-len(group), group[0]))
        return {"question": self.key, "files": len(F), "pairs": len(pairs),
                "groups": [[F[i].id for i in g] for g in grouped],
                "weights": model.table(), "prior": model.prior, "trace": trace,
                "params": {g.name: g.params() for g in model.graphs},
                "seconds": round(time.perf_counter() - t0, 1)}

    def restore(self, result):
        return Model.from_table(result["weights"], result["prior"], graphs=self.graphs(), params=result["params"])


SAME_THING = Question("same-thing", {"labels": (0, 1, 2), "picture": (0,)})


def explain(F, A, B, model, max_pairs=20000, seed=1) -> dict:
    """Why two pieces are apart (A, B = lists of indices into F) or, with B None, why one piece holds
    together: for the pairs between them, the average P (the very number the grouping compares with 0.5)
    and, per graph, its average vote and the level it sees most often. A page aid, nothing is changed."""
    from bisect import bisect_right

    count = len(A) * (len(A) - 1) // 2 if B is None else len(A) * len(B)
    ranks = (np.random.default_rng(seed).choice(count, max_pairs, replace=False)
             if count > max_pairs else range(count))
    if B is None:
        offsets = [i * (2 * len(A) - i - 1) // 2 for i in range(len(A))]
        prs = []
        for k in ranks:
            i = bisect_right(offsets, k) - 1
            prs.append((A[i], A[i + 1 + int(k) - offsets[i]]))
    else:
        prs = [(A[k // len(B)], B[k % len(B)]) for k in ranks]
    if not prs:
        return {"pairs": 0}
    L = _levels(F, prs, model.graphs)
    P = model.score(L)
    W = model.weights()
    rows = []
    for c, g in enumerate(model.graphs):
        col = L[:, c]
        known = col >= 0
        if not known.any():
            rows.append({"graph": g.name, "known": 0.0, "vote": 0.0, "level": "не знає", "share": 1.0})
            continue
        cnt = np.bincount(col[known], minlength=len(g.levels))
        top = int(cnt.argmax())
        rows.append({"graph": g.name, "known": round(float(known.mean()), 3),
                     "vote": round(float(W[c][col[known]].sum() / len(col)), 2),   # unknown counts as 0
                     "level": g.levels[top], "share": round(float(cnt[top] / known.sum()), 3)})
    def kinds(ix):
        out = {}
        for i in ix:
            k = getattr(F[i], "kind_pic", None) or "не знає"
            out[k] = out.get(k, 0) + 1
        return dict(sorted(out.items(), key=lambda x: -x[1]))
    return {"pairs": len(prs), "p_avg": round(float(P.mean()), 3), "p_max": round(float(P.max()), 3),
            "start": round(math.log(model.prior / (1 - model.prior)), 2), "graphs": rows,
            "kinds_a": kinds(A), "kinds_b": kinds(B) if B is not None else None}


def compare(con, groups_ids) -> dict:
    """Agreement with today's events (pairs of files): how many pairs of a new event are also together
    in an old one (precision against old), and how many old pairs the new events keep (recall)."""
    old = {}
    for r in con.execute("""SELECT fl.file_id, l.id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                            WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1"""):
        old.setdefault(r[0], r[1])
    new = {}
    for k, g in enumerate(groups_ids):
        for f in g:
            new[f] = k

    def pairs_of(assign):
        by = {}
        for f, k in assign.items():
            by.setdefault(k, []).append(f)
        return sum(len(v) * (len(v) - 1) // 2 for v in by.values())
    both = {}
    for f in set(old) & set(new):
        both.setdefault((old[f], new[f]), 0)
        both[(old[f], new[f])] += 1
    agree = sum(c * (c - 1) // 2 for c in both.values())
    po, pn = pairs_of(old), pairs_of(new)
    return {"old_events": len(set(old.values())), "new_events": len(groups_ids),
            "pairs_old": po, "pairs_new": pn, "pairs_both": agree,
            "new_also_old": round(agree / pn, 3) if pn else None, "old_kept": round(agree / po, 3) if po else None}


def review_events(con, mode, rebuild=False):
    """Share the same validated outing snapshot between diagnostics and series detection."""
    import json
    from . import db
    free, outing = mode == "free", mode == "outing"
    key = {"free": "fusion_events_free", "outing": "fusion_outings"}.get(mode, "fusion_events")
    graphs = event_graphs(outing)
    row = con.execute("SELECT value FROM meta WHERE key=?", (key,)).fetchone()
    res = json.loads(row[0]) if row else None
    if res is not None and {w["graph"] for w in res.get("weights", [])} != {g.name for g in graphs} \
            or res is not None and len(res.get("weights", [])) != sum(len(g.levels) for g in graphs):
        res = None                       # computed by an older version (other graphs / levels): recompute
    if res is not None and "sessions" not in res:
        res = None
    revisions = dict(con.execute("SELECT key,value FROM meta WHERE key IN "
                                 "('fusion_outings_generation','fusion_outings_probe_generation')")) if outing else {}
    generation = int(revisions.get("fusion_outings_generation", 0))
    previous_generation = (res or {}).get("generation", 0)
    dirty = outing and generation != previous_generation
    refresh_probes = int(revisions.get("fusion_outings_probe_generation", 0)) > previous_generation
    if rebuild or res is None or dirty:
        previous = None if rebuild or refresh_probes else res
        res = events(con, monotone=not free, outing=outing, previous=previous)
        if outing:
            res["generation"] = generation
        res["compare"] = compare(con, [[f for p in ps for f in res["groups"][p]] for ps in res["sessions"]])
        res["computed"] = db.now()
        with con:
            con.execute("INSERT OR REPLACE INTO meta(key,value) SELECT ?,? WHERE ?=0 OR "
                        "coalesce((SELECT cast(value AS INTEGER) FROM meta WHERE key='fusion_outings_generation'),0)=?",
                        (key, db.dumps(res), outing, generation))
    return res


def thing_revision(con):
    row = con.execute("SELECT value FROM meta WHERE key='fusion_outings_generation'").fetchone()
    return [con.execute("SELECT coalesce(max(id),0) FROM decisions").fetchone()[0], int(row[0]) if row else 0]


def review_same_thing(con, force=False):
    """Refresh the review after archive changes; publish a complete snapshot atomically."""
    import json
    from . import db
    revision = thing_revision(con)
    row = con.execute("SELECT value FROM meta WHERE key='fusion_same_thing'").fetchone()
    cached = json.loads(row[0]) if row else {}
    if not force and cached.get("inputs") == revision and cached.get("computed"):
        return cached
    result = SAME_THING.review(con)
    computed = db.now()
    previous = {frozenset(ids): cached.get("found_at", {}).get(ids[0], cached.get("computed", computed))
                for ids in cached.get("groups", []) if ids}
    result.update(inputs=revision, computed=computed,
                  found_at={ids[0]: previous.get(frozenset(ids), computed) for ids in result["groups"]})
    with con:
        con.execute("""INSERT OR REPLACE INTO meta(key,value)
                       SELECT 'fusion_same_thing',? WHERE
                       (SELECT coalesce(max(id),0) FROM decisions)=? AND
                       coalesce((SELECT cast(value AS INTEGER) FROM meta WHERE key='fusion_outings_generation'),0)=?""",
                    (db.dumps(result), *revision))
    return result
