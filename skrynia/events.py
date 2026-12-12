"""Project fused groups onto event labels and retain the user's statements."""

import json
import re
from datetime import datetime

from . import db

MODEL = "events-v1"


def _load(con):
    items = {}
    for fid, date, extra in con.execute("""
        SELECT id,taken_at,extra FROM files WHERE trashed_at IS NULL AND taken_at IS NOT NULL
        AND json_extract(extra,'$.project') IS NULL
        """):
        items[fid] = {"t": datetime.fromisoformat(date), "rel": json.loads(extra).get("date_reliability", 0.1),
                      "series": [], "folders": set()}
    for fid, name in con.execute("""SELECT fl.file_id,l.name FROM label_statements fl
        JOIN label_details l ON l.id=fl.label_id JOIN label_details p ON p.id=l.parent_id
        WHERE fl.source='signal' AND p.name='Серія назви'"""):
        if fid in items:
            items[fid]["series"].append((name, "", None))
    for fid, rel in con.execute("SELECT file_id,rel FROM origins"):
        if fid in items and "/" in rel:
            items[fid]["folders"].add(rel.rsplit("/",1)[0])
    return items


MONTHS = ["січня", "лютого", "березня", "квітня", "травня", "червня", "липня", "серпня", "вересня",
          "жовтня", "листопада", "грудня"]


def human_date(lo, hi) -> str:
    """«14 лютого 2020», «3–5 липня 2021», «31 жовтня – 3 грудня 2019»."""
    if lo.date() == hi.date():
        return f"{lo.day} {MONTHS[lo.month - 1]} {lo.year}"
    if (lo.year, lo.month) == (hi.year, hi.month):
        return f"{lo.day}–{hi.day} {MONTHS[lo.month - 1]} {lo.year}"
    if lo.year == hi.year:
        return f"{lo.day} {MONTHS[lo.month - 1]} – {hi.day} {MONTHS[hi.month - 1]} {lo.year}"
    return f"{lo:%d.%m.%Y} – {hi:%d.%m.%Y}"


def _name(con, members, items):
    """Назва події: спершу ЩО (папка, якщо більшість файлів з однієї змістовної папки), потім КОЛИ
    людською мовою. Справжню назву («фотосесія сумки Вуді») згодом дасть модель/розповідь."""
    ts = sorted(items[m]["t"] for m in members)
    lo, hi = ts[0], ts[-1]
    when = human_date(lo, hi)
    counts = {}
    for m in members:
        for f in items[m]["folders"]:
            last = f.rsplit("/", 1)[-1]
            counts[last] = counts.get(last, 0) + 1
    from .names import is_generic_folder
    good = [(c, n) for n, c in counts.items() if c >= 0.6 * len(members) and not is_generic_folder(n)]
    if not good:
        # кожен виріб у своїй папці («Фотосесія 2022/Окуляри», «Фотосесія 2022/Сумка») — назва за спільною батьківською
        up = {}
        for m in members:
            for f in {f.rsplit("/", 1)[0] for f in items[m]["folders"]
                      if f.count("/") >= 2 and not is_generic_folder(f.rsplit("/", 1)[-1])}:
                last = f.rsplit("/", 1)[-1]
                up[last] = up.get(last, 0) + 1
        good = [(c, n) for n, c in up.items() if c >= 0.6 * len(members) and not is_generic_folder(n)]
    if max(items[m]["rel"] for m in members) < 0.3:
        # дати лише з імпорту — у назві не дата, а серія/папка
        ser = {}
        for m in members:
            for s, _f, _n in items[m]["series"]:
                ser[s] = ser.get(s, 0) + 1
        what = max(ser, key=ser.get).replace("{дата}", "").replace("#", "…") if ser else "без дати"
        return (f"{what} · {max(good)[1]}" if good else what), lo, hi
    return f"{max(good)[1]} · {when}" if good else when, lo, hi


def _sub_name(parent_lo, parent_hi, part, items):
    ts = [items[m]["t"] for m in part]
    lo, hi = min(ts), max(ts)
    day = "" if parent_lo.date() == parent_hi.date() else f"{lo:%Y-%m-%d} "
    return f"{day}{lo:%H:%M}–{hi:%H:%M}" if lo.date() == hi.date() else f"{lo:%Y-%m-%d} – {hi:%Y-%m-%d}"


def _label_name(con, part, members):
    """Твоя мітка, що описує саме цю частину зйомки (сумка на фотосесії): стоїть на ≥ 80% файлів
    частини й майже не стоїть на решті події. Під-подія бере її назву, але сама мітка лишається
    окремою — її 2000 інших фото в під-подію не потрапляють. Мітка-людина на всій події не підходить."""
    if len(part) < 2:
        return None
    pset, rest = set(part), set(members) - set(part)
    q = ",".join("?" * len(members))
    counts = {}
    for lid, name, fid in con.execute(f"""SELECT l.id, l.name, fl.file_id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                                         WHERE l.type IN ('tag','entity','collection') AND fl.sign=1
                                         AND (fl.source='user' OR fl.model='suggest') AND fl.file_id IN ({q})""", members):
        c = counts.setdefault(lid, [name, set(), set()])
        (c[1] if fid in pset else c[2]).add(fid)
    best = None
    for name, inside, outside in counts.values():
        cover = len(inside) / len(pset)
        spill = len(outside) / len(rest) if rest else 0
        if cover >= 0.8 and spill <= 0.2 and (best is None or cover - spill > best[0]):
            best = (cover - spill, name)
    return best[1] if best else None


def _match_groups(groups, history):
    """Maximise shared pictures across eligible matches, with one label per group."""
    from collections import Counter, defaultdict

    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import min_weight_full_bipartite_matching

    if not groups or not history:
        return {}
    owners = defaultdict(list)
    labels = sorted(history)
    columns = {lid: c for c, lid in enumerate(labels)}
    for lid in labels:
        for picture in history[lid]:
            owners[picture].append(lid)

    rows, cols, costs = [], [], []
    for index, pictures in enumerate(groups):
        overlaps = Counter(lid for picture in pictures for lid in owners.get(picture, ()))
        for lid, shared in sorted(overlaps.items()):
            # Retain the existing 30% overlap eligibility rule. Maximise shared pictures
            # globally amongst those candidates so competing groups cannot steal a name.
            if shared / (len(pictures) + len(history[lid]) - shared) >= 0.3:
                rows.append(index)
                cols.append(columns[lid])
                costs.append(-shared)
        rows.append(index)
        cols.append(len(labels) + index)
        costs.append(1)  # A private dummy column allows this group to remain unmatched.
    matrix = coo_matrix((costs, (rows, cols)), shape=(len(groups), len(labels) + len(groups))).tocsr()
    row_ids, col_ids = min_weight_full_bipartite_matching(matrix)
    return {int(row): labels[col] for row, col in zip(row_ids, col_ids) if col < len(labels)}


def _sync(con, groups, parent_id, best, vetoed, last_batch, stats, versions=None):
    """Записати групи як мітки-події під parent_id: приєднати до наявних (перетин ≥ 30%),
    нові створити, зниклі прибрати. groups: [(members, name, lo, hi)]."""
    versions = versions or {}

    def picture(fid):
        return versions.get(fid, (fid, None))[0]

    rejected = {}
    for fid, lid in vetoed:
        rejected.setdefault(lid, set()).add(picture(fid))
    existing = {}
    # склад події — і що зібрала система, і що позначив ти (твоя подія «Ювілей 50 років» підхоплює свою зйомку)
    for r in con.execute("""SELECT fl.label_id, fl.file_id FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                            WHERE l.type='event' AND l.parent_id=? AND ((fl.source='model' AND fl.model=? AND fl.sign=1) OR fl.source='user')""",
                         (parent_id, MODEL)):
        existing.setdefault(r["label_id"], set()).add(r["file_id"])
    for r in con.execute("SELECT id FROM label_details WHERE type='event' AND parent_id=?", (parent_id,)):
        existing.setdefault(r["id"], set())
    history = {lid: {picture(f) for f in fs} for lid, fs in existing.items()}
    group_pictures = [{picture(f) for f in members} for members, _, _, _ in groups]
    matches = _match_groups(group_pictures, history)
    used, out = set(), []
    for index, (members, name, lo, hi) in enumerate(groups):
        mset = set(members)
        pictures = group_pictures[index]
        lid = matches.get(index)
        if lid is not None:
            ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (lid,)).fetchone()[0])
            # незалежна перевірка = з минулого групування додались файли поруч у часі (±1 день),
            # і подія знову зібралась так само
            grew = bool(con.execute("""SELECT 1 FROM files WHERE batch_id > ? AND taken_at
                                       BETWEEN datetime(?, '-1 day') AND datetime(?, '+1 day') LIMIT 1""",
                                    (ex.get("last_batch", 0), lo.isoformat(), hi.isoformat())).fetchone())
            if ex.get("ai_title") and parent_id == 0:
                name = f"{ex['ai_title']} · {human_date(lo, hi)}"
            elif ex.get("ai_title") and parent_id and re.match(r"^(\d{4}-\d\d-\d\d )?\d\d:\d\d", name):
                name = ex["ai_title"]          # частина зйомки: що знято (від моделі зору) замість часу
            if not ex.get("renamed") and not con.execute(
                    "SELECT 1 FROM label_details WHERE type='event' AND parent_id=? AND name=? AND id<>?",
                    (parent_id, name, lid)).fetchone():
                con.execute("UPDATE label_details SET name=? WHERE id=?", (name, lid))
            for gone in existing[lid] - mset:
                db.unassign(con, gone, lid, "model", MODEL)
                db.clear_uncertain(con, gone, f"events:{lid}")
        else:
            if parent_id and pictures <= rejected.get(parent_id, set()):
                continue
            base, k = name, 2
            while con.execute("SELECT 1 FROM label_details WHERE type='event' AND parent_id=? AND name=?",
                              (parent_id, name)).fetchone():
                name, k = f"{base} ({k})", k + 1
            lid = db.label_id(con, "event", name, parent_id)
            ex, grew = {}, False
            stats["new"] += 1
        used.add(lid)
        confs = []
        blocked = rejected.get(lid, set()) | rejected.get(parent_id, set())
        for m in members:
            if picture(m) in blocked:
                con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='model'", (m, lid))
                db.clear_uncertain(con, m, f"events:{lid}")
                continue
            c = min(0.99, round(best.get(m, 0.5), 2))
            prev = con.execute("SELECT 1 FROM label_statements WHERE file_id=? AND label_id=? AND source='model' AND model=?",
                               (m, lid, MODEL)).fetchone()
            db.assign(con, m, lid, "model", model=MODEL, confidence=c, confirm=bool(prev) and grew)
            db.clear_uncertain(con, m, f"events:{lid}")
            confs.append(c)
        ex.update({"start": lo.isoformat(), "end": hi.isoformat(), "size": len(confs),
                   "confidence": round(sum(confs) / max(1, len(confs)), 2), "last_batch": last_batch})
        con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), lid))
        out.append((lid, members))
    for lid, old in existing.items():
        if lid in used:
            continue
        if not parent_id and "named_kept" in stats and con.execute("""
            SELECT 1 FROM label_details l WHERE l.id=? AND json_extract(l.extra,'$.renamed')
            AND EXISTS (SELECT 1 FROM label_statements fl WHERE fl.label_id=l.id AND fl.sign=1
                        AND NOT EXISTS (SELECT 1 FROM label_statements no WHERE no.label_id=l.id
                           AND no.file_id=fl.file_id AND no.source='user' AND no.sign=-1))
            """, (lid,)).fetchone():
            from . import labelops
            labelops.to_tag(con, lid)
            stats["named_kept"] += 1
            continue
        for m in old:
            db.unassign(con, m, lid, "model", MODEL)
            db.clear_uncertain(con, m, f"events:{lid}")
        _drop_if_empty(con, lid)
    return out


def _drop_if_empty(con, lid):
    """Remove obsolete events while preserving the history of rejected files."""
    for (kid,) in con.execute("SELECT id FROM label_details WHERE parent_id=? AND type='event'", (lid,)).fetchall():
        con.execute("DELETE FROM label_statements WHERE label_id=? AND source='model' AND model=?", (kid, MODEL))
        _drop_if_empty(con, kid)
    if not con.execute("SELECT 1 FROM label_statements WHERE label_id=? AND (sign=1 OR source='user')", (lid,)).fetchone() and \
            not con.execute("SELECT 1 FROM label_details WHERE parent_id=?", (lid,)).fetchone():
        con.execute("DELETE FROM label_statements WHERE label_id=?", (lid,))
        con.execute("DELETE FROM label_details WHERE id=?", (lid,))


def drop_empty_events(con) -> int:
    """Remove empty leaf events that have no user statements."""
    n = 0
    for (lid,) in con.execute("""SELECT id FROM label_details l WHERE type='event' AND NOT EXISTS
                                 (SELECT 1 FROM label_statements fl WHERE fl.label_id=l.id AND (fl.sign=1 OR fl.source='user'))
                                 AND NOT EXISTS (SELECT 1 FROM label_details k WHERE k.parent_id=l.id)""").fetchall():
        con.execute("DELETE FROM label_statements WHERE label_id=?", (lid,))
        con.execute("DELETE FROM label_details WHERE id=?", (lid,))
        n += 1
    return n


def _versions(con, include_trashed=False):
    """Групи копій/версій: файл → (група, оригінал групи)."""
    out, mains = {}, {}
    for r in con.execute("""SELECT fl.file_id, fl.label_id, fl.value FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                            JOIN files f ON f.id=fl.file_id
                            WHERE l.type IN ('copies','similar') AND fl.source='model'
                            AND (f.trashed_at IS NULL OR ?)""", (include_trashed,)):
        out[r["file_id"]] = r["label_id"]
        if r["value"] and "головна" in r["value"]:
            mains[r["label_id"]] = r["file_id"]
    if include_trashed:
        # A deduplicated version can outlive the group that originally linked it.
        replacements = dict(con.execute("SELECT id, json_extract(extra,'$.dedupe.лишено') FROM files "
                                        "WHERE json_extract(extra,'$.dedupe.лишено') IS NOT NULL"))
        for fid, kept in replacements.items():
            seen = {fid}
            while kept not in out and kept in replacements and kept not in seen:
                seen.add(kept)
                kept = replacements[kept]
            if fid not in out:
                out[fid] = out.setdefault(kept, kept)
    return {f: (g, mains.get(g)) for f, g in out.items()}


def dismissal_outweighs(members, dismissed, support, trust):
    """Combine the graph odds with the strongest applicable negative statement.

    Jaccard overlap discounts a decision as the proposed outing changes. Identical
    dismissals describe one observation even if recorded several times.
    """
    group = set(members)
    overlap = max((len(group & past) / len(group | past) for past in dismissed if past), default=0)
    if not overlap:
        return False
    p = min(.99, max(.01, sum(support.get(fid, .5) for fid in group) / len(group)))
    # The overlapping part has already been reviewed. Only the changed part adds
    # independent evidence in favour of repeating the proposal.
    return (p / (1-p)) ** (1-overlap) <= (trust / (1-trust)) ** overlap


def regroup_fused(con) -> dict:
    """«Події» from the fused graphs (user, 2026-12-08: retire the old events): an outing is an event,
    its parts are sub-events (only when there are two or more). Existing events are matched by overlap,
    so names (yours, the vision model's) stay; old events nothing matches go — except those you named,
    which become your labels with all their files."""
    from . import fusion
    items = _load(con)
    res = fusion.events(con)
    res["compare"] = fusion.compare(con, [[f for p in ps for f in res["groups"][p]] for ps in res["sessions"]])
    res["computed"] = db.now()
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('fusion_events', ?)", (db.dumps(res),))
    fusion.mark_outings_changed(con)
    vg = _versions(con, include_trashed=True)
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    dismissed = [set(x) for x in json.loads(row[0])] if row else []
    last_batch = con.execute("SELECT COALESCE(MAX(id), 0) FROM batches").fetchone()[0]
    vetoed = {(r["file_id"], r["label_id"]) for r in con.execute(
        "SELECT file_id, label_id FROM label_statements WHERE source='user' AND sign=-1")}
    stats = {"events": 0, "sub": 0, "new": 0, "files": 0, "uncertain": 0, "named_kept": 0}
    from . import checks
    history = checks.feedback(con)
    event_ids = {r[0] for r in con.execute("SELECT id FROM label_details WHERE type='event'")}
    # Deleted events still have their classification in the recorded decision.
    event_ids.update(r[0] for r in con.execute("""
        SELECT DISTINCT j.value FROM decisions d,json_each(d.label_uuids) j
        WHERE json_extract(d.evidence,'$.labels[0].type')='event'"""))
    trust = checks.learn_trust([(p, answer, 1) for lid in event_ids
                                for p, answer, _ in history.get(lid, ())])
    best = res.get("member_support", {})
    groups, parts_of = [], []
    for ps in res["sessions"]:
        parts = [[f for f in res["groups"][p] if f in items] for p in ps]
        parts = [p for p in parts if p]
        members = [f for p in parts for f in p]
        if len({vg[m][0] if m in vg else m for m in members}) < 2:
            continue                                   # one picture (or its versions) is not an event
        if dismissal_outweighs(members, dismissed, best, trust):
            continue                                   # «Це не подія»
        name, lo, hi = _name(con, members, items)
        groups.append((members, name, lo, hi))
        parts_of.append(parts)
    tops = _sync(con, groups, 0, best, vetoed, last_batch, stats, vg)
    stats["events"] = len(tops)
    stats["files"] = sum(len(m) for _, m in tops)
    for (lid, members), parts in zip(tops, parts_of):
        sub = []
        if len(parts) > 1:
            ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (lid,)).fetchone()[0])
            plo, phi = datetime.fromisoformat(ex["start"]), datetime.fromisoformat(ex["end"])
            for part in parts:
                ts = [items[m]["t"] for m in part]
                folder_ = _name(con, part, items)[0]
                folder_ = folder_.split(" · ")[0] if " · " in folder_ else None
                nm = _label_name(con, part, members) or folder_ or _sub_name(plo, phi, part, items)
                sub.append((part, nm, min(ts), max(ts)))
        stats["sub"] += len(_sync(con, sub, lid, best, vetoed, last_batch, stats, vg))
    stats["dropped_empty"] = drop_empty_events(con)
    return stats
