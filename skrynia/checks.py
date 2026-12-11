"""Learn label proposals from explicit decisions on the same-thing neighbourhood."""

from collections import defaultdict
import json

from . import db, decisions

SESSION_LIMIT = 3
DERIVED = "label-link"


def adjacency(records, pairs, probabilities, cutoff):
    """Positive affinity above the question's learned boundary."""
    links = defaultdict(dict)
    for (a, b), probability in zip(pairs, probabilities):
        if probability >= cutoff and probability > 0:
            weight = min(.99, float(probability))
            x, y = records[a].id, records[b].id
            links[x][y] = links[y][x] = weight
    return links


def influence(anchors, links):
    """Two steps of propagation. Count each anchor once using its strongest path."""
    reached = defaultdict(dict)
    for seed, value in anchors.items():
        immediate = links.get(seed, {})
        paths = dict(immediate)
        for via, first in immediate.items():
            for fid, second in links.get(via, {}).items():
                paths[fid] = max(paths.get(fid, 0), first * second)
        for fid, strength in paths.items():
            if fid not in anchors:
                reached[fid][seed] = value * strength
    return reached


def learn_trust(observations):
    """Binary Dawid–Skene reliability with an independent pre-answer archive prior."""
    trust = .9
    for _ in range(40):
        held = 0.0
        for probability, answer, weight in observations:
            agree = probability if answer else 1 - probability
            held += weight * (trust * agree / (trust * agree + (1 - trust) * (1 - agree)))
        estimate = (9 + held) / (10 + sum(weight for _, _, weight in observations))
        if abs(estimate - trust) < 1e-6:
            return estimate
        trust = estimate
    return trust


def feedback(con):
    """Read the review evidence saved before each new explicit answer."""
    history = defaultdict(list)
    for row in con.execute("""
        SELECT action,label_uuids AS labels,evidence FROM decisions
        WHERE user_id=1 AND id>coalesce((SELECT CAST(value AS INTEGER) FROM meta WHERE key='label_learning_after'),0)
          AND answered_proposal=1 AND action IN ('confirm','reject')
        ORDER BY id
        """):
        labels = json.loads(row["labels"])
        proposals = json.loads(row["evidence"]).get("proposals", [])
        if len(labels) != 1:
            continue
        for p in proposals:
            if p.get("learning"):
                history[labels[0]].append((p["prior"], row["action"] == "confirm", p["sign"]))
    return history


def linked_history(con, history):
    peers = defaultdict(dict)
    for a, b, strength in con.execute("""
        SELECT k.from_id,k.to_id,k.strength FROM label_links k
        WHERE k.confirmed=1 AND k.strength>0
        """):
        peers[a][b] = peers[b][a] = strength
    return {lid: [(prob, answer, sign, weight)
                  for peer, weight in {lid: 1.0, **peers[lid]}.items()
                  for prob, answer, sign in history.get(peer, ())]
            for lid in set(peers) | history.keys()}


def statement_weight(con, lid):
    history = linked_history(con, feedback(con)).get(lid, ())
    return min(.99, learn_trust([(prior, answer, weight) for prior, answer, _, weight in history]))


def propose(anchors, existing, links, histories, eligible=None):
    """Rank unresolved memberships by uncertainty times influence on unreviewed neighbours."""
    for lid, marks in anchors.items():
        history = histories.get(lid, ())
        trust = learn_trust([(p, a, w) for p, a, _, w in history])
        anchored = {fid: max(-.99, min(.99, trust if mark > 0 else -trust)) for fid, mark in marks.items()}
        for fid, evidence in influence(anchored, links).items():
            if eligible is not None and not eligible(lid, fid):
                continue
            mass = sum(abs(v) for v in evidence.values())
            score = sum(evidence.values()) / (1 + mass)
            desired = 1 if score > 0 else -1
            if not score or ((fid, lid) in existing) == (desired == 1):
                continue
            relevant = [(answer == (sign == 1), weight) for _, answer, sign, weight in history if sign == desired]
            acceptance = (1 + sum(weight for accepted, weight in relevant if accepted)) / (
                2 + sum(weight for _, weight in relevant))
            confidence = min(abs(score) * acceptance, max(0.0, trust - .01))
            # If the same examples disagree, the sign of the stronger evidence is the proposal.
            # A vote with no confidence never occupies a session slot.
            if round(99 * confidence) == 0:
                continue
            onward = sum(weight for target, weight in links.get(fid, {}).items() if target not in marks)
            priority = confidence * (1 - confidence) * (1 + onward)
            top = sorted(evidence.items(), key=lambda item: (-abs(item[1]), item[0]))[:SESSION_LIMIT]
            yield fid, lid, desired, confidence, (1 + score) / 2, priority, db.dumps(top)


def derive(con, files=None):
    """Follow directed positive links for retrieval and keep their provenance on each file."""
    from . import process

    params = {"files": db.dumps(list(files)) if files is not None else None, "model": DERIVED}
    wanted = {}
    for fid, target, roots in con.execute("""
        WITH RECURSIVE related(file_id,source,target) AS (
            SELECT file_id,label_id,label_id FROM trusted_label_statements WHERE user_id=1 AND value>0
              AND (:files IS NULL OR file_id IN (SELECT value FROM json_each(:files)))
            UNION
            SELECT r.file_id,r.source,k.to_id FROM related r JOIN label_links k ON k.from_id=r.target
            WHERE k.direction='from_to' AND k.strength>0
              AND NOT EXISTS (SELECT 1 FROM trusted_label_statements veto
                              WHERE veto.user_id=1 AND veto.file_id=r.file_id AND veto.label_id=k.to_id AND veto.value<0)
        )
        SELECT r.file_id,r.target,json_group_array(DISTINCT r.source)
        FROM related r
        JOIN labels l ON l.id=r.target JOIN files f ON f.id=r.file_id
        WHERE r.target<>r.source AND l.service=0 AND l.role IS NOT NULL AND f.trashed_at IS NULL
          AND NOT EXISTS (SELECT 1 FROM trusted_label_statements veto
                          WHERE veto.user_id=1 AND veto.file_id=r.file_id AND veto.label_id=r.target AND veto.value<0)
        GROUP BY r.file_id,r.target ORDER BY r.file_id,r.target
        """, params):
        wanted[fid, target] = tuple(sorted(json.loads(roots)))
    old = {(r[0], r[1]): tuple(json.loads(r[2])["from"]) for r in con.execute(
        """SELECT file_id,label_id,value FROM label_statements WHERE model=:model AND source='model'
           AND (:files IS NULL OR file_id IN (SELECT value FROM json_each(:files)))""", params)}
    changed = set()
    for key in old.keys() - wanted.keys():
        db.unassign(con, *key, "model", DERIVED)
        changed.add(key[0])
    for key, roots in wanted.items():
        if roots != old.get(key):
            db.assign(con, *key, "model", model=DERIVED, value={"from": roots}, confidence=.9)
            changed.add(key[0])
    for fid in changed:
        process.reindex_labels(con, fid)


def revision(con):
    return tuple(con.execute("""
        SELECT (SELECT coalesce(max(id),0) FROM decisions),
               (SELECT value FROM meta WHERE key='fusion_outings_generation')
        """).fetchone())


def user_marks(con, *, complete_tasks=False):
    """Publish a fresh set of unanswered suggestions, without writing any user marks."""
    from . import fusion

    generation = revision(con)
    active = defaultdict(dict)
    periods = {}
    for fid, lid, value, extra in con.execute("""
        SELECT s.file_id,s.label_id,s.value,l.extra FROM trusted_label_statements s
        JOIN label_details l ON l.id=s.label_id JOIN files f ON f.id=s.file_id
        WHERE s.user_id=1 AND f.trashed_at IS NULL AND f.sensitive=0 AND l.type<>'event'
        """):
        active[lid][fid] = value
        if lid not in periods:
            periods[lid] = json.loads(extra).get("period")
    rows = []
    if active:
        question = fusion.SAME_THING
        records = question.load(con)
        _, pairs, scores, cutoff = question.affinities(
            records, parents=question.label_parents(con), omit_shared=True)
        links = adjacency(records, pairs, scores, cutoff)
        current = {(fid, lid) for fid, lid in con.execute("""
            SELECT fl.file_id,fl.label_id FROM label_statements fl JOIN files f ON f.id=fl.file_id
            WHERE fl.sign=1 AND f.trashed_at IS NULL AND f.sensitive=0
              AND NOT EXISTS (SELECT 1 FROM label_statements no
                 WHERE no.file_id=fl.file_id AND no.label_id=fl.label_id AND no.source='user' AND no.sign<0)
            """)}
        dates = {r[0]: r[1] for r in con.execute("SELECT id,substr(taken_at,1,10) FROM files")}

        def eligible(lid, fid):
            period, d = periods[lid], dates.get(fid)
            return not period or not d or (period.get("from") or "") <= d <= (period.get("to") or "9999")

        rows = list(propose(active, current, links, linked_history(con, feedback(con)), eligible))
    with con:
        if not con.in_transaction:
            con.execute("BEGIN IMMEDIATE")
        if revision(con) != generation:
            return {"retry": True}
        derive(con)
        con.execute("DELETE FROM label_suggestions")
        con.executemany("INSERT INTO label_suggestions VALUES(?,?,?,?,?,?,?)", rows)
        if complete_tasks:
            con.execute("UPDATE tasks SET state='done',done_at=? WHERE kind='recheck' AND state='queued'", (db.now(),))
    return {"labels": len(active), "suggested": len(rows)}


def questions(con, session, hidden):
    """Reserve one batch per browser session, including the questions already answered."""
    if not session:
        return []
    with con:
        if not con.in_transaction:
            con.execute("BEGIN IMMEDIATE")
        rows = con.execute("""
            SELECT evidence,answered FROM decision_proposals
            WHERE session=? AND json_extract(evidence,'$.learning')=1 ORDER BY rowid
            """, (session,)).fetchall()
        if rows:
            pending = [json.loads(r[0]) for r in rows if not r[1]]
        else:
            pending = []
            for r in con.execute("""
                SELECT p.* FROM label_suggestions p JOIN files f ON f.id=p.file_id
                JOIN label_details l ON l.id=p.label_id
                WHERE f.sensitive=0 AND f.trashed_at IS NULL
                  AND NOT EXISTS (SELECT 1 FROM trusted_label_statements s
                                  WHERE s.user_id=1 AND s.file_id=p.file_id AND s.label_id=p.label_id)
                ORDER BY impact DESC,file_id,label_id
                """):
                if r["file_id"] in hidden:
                    continue
                details = {"learning": True, "sign": r["sign"], "prior": r["prior"],
                           "contributions": json.loads(r["evidence"])}
                files, labels = [r["file_id"]], [r["label_id"]]
                decisions.show(con, session, files, labels, "membership", r["score"], details)
                pending.append({"files": files, "labels": labels, "confidence": r["score"], **details})
                if len(pending) >= SESSION_LIMIT:
                    break
        return [p for p in pending if p["files"][0] not in hidden and con.execute("""
            SELECT 1 FROM files f,label_details l WHERE f.id=? AND l.id=?
            AND f.sensitive=0 AND f.trashed_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM trusted_label_statements s
                            WHERE s.user_id=1 AND s.file_id=f.id AND s.label_id=l.id)
            """, (p["files"][0], p["labels"][0])).fetchone()]
