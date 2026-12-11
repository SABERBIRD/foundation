"""Fixture generator for archive states made by the retired event heuristics."""

import json
import math
from datetime import datetime

from skrynia import db
from skrynia.dups import DSU
from skrynia.events import _label_name, _name, _sub_name, _sync, _versions

LINK = 0.5
TIGHT_FOLDER_DAYS = 14
SUB_MIN_GAP = 5 * 60
SUB_FACTOR = 4
SUB_MIN_SIZE = 3
CLIP_SAME = 0.88
CLIP_DIFF = 0.55
CLIP_DROP = 0.10
DAY_GAP_H = 3
DAY_CLIP = 0.80
DAY_CLIP_WEAK = 0.72
DAY_CLIP_ROOT = 0.65
STRONG_REL = 0.9


def _km(a, b):
    la1, lo1, la2, lo2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    h = math.sin((la2 - la1) / 2) ** 2 + math.cos(la1) * math.cos(la2) * math.sin((lo2 - lo1) / 2) ** 2
    return 6371 * 2 * math.asin(min(1, math.sqrt(h)))


def _load(con):
    rows = con.execute("""SELECT f.id, f.taken_at, f.date_source, f.extra, f.kind FROM files f
                          WHERE f.trashed_at IS NULL AND f.taken_at IS NOT NULL
                          AND json_extract(f.extra, '$.project') IS NULL""").fetchall()
    items = {}
    for r in rows:
        ex = json.loads(r["extra"] or "{}")
        items[r["id"]] = {
            "id": r["id"], "t": datetime.fromisoformat(r["taken_at"]), "src": r["date_source"],
            "rel": ex.get("date_reliability", 0.1), "has_time": ex.get("date_has_time", True),
            "gps": tuple(ex["gps"]) if ex.get("gps") else None, "kind": r["kind"],
            "camera": None, "series": [], "folders": set(),
        }
    for r in con.execute("""SELECT fl.file_id, p.name AS facet, l.name, fl.value FROM legacy_file_labels fl
                            JOIN legacy_labels l ON l.id=fl.label_id JOIN legacy_labels p ON p.id=l.parent_id
                            WHERE fl.source='signal' AND p.name IN ('Камера','Серія назви')"""):
        it = items.get(r["file_id"])
        if not it:
            continue
        if r["facet"] == "Камера":
            it["camera"] = r["name"]
        else:
            v = json.loads(r["value"] or "{}")
            it["series"].append((r["name"], v.get("folder", ""), v.get("n")))
    try:
        from skrynia import clip
        for fid, v in clip.vectors(con).items():
            if fid in items:
                items[fid]["vec"] = v
    except Exception:          # без numpy/CLIP — без схожості вигляду
        pass
    for r in con.execute("SELECT file_id, rel FROM origins"):
        it = items.get(r["file_id"])
        if it and "/" in r["rel"]:
            it["folders"].add(r["rel"].rsplit("/", 1)[0])
    return items


def _tight_folders(items) -> dict:
    """Папка «тісна», якщо її файли з надійними датами вкладаються в TIGHT_FOLDER_DAYS днів."""
    span = {}
    for it in items.values():
        if it["rel"] < 0.7:
            continue
        for f in it["folders"]:
            lo, hi = span.get(f, (it["t"], it["t"]))
            span[f] = (min(lo, it["t"]), max(hi, it["t"]))
    return {f: (hi - lo).days <= TIGHT_FOLDER_DAYS for f, (lo, hi) in span.items()}


def _pair_score(a, b, tight) -> float:
    rel = min(a["rel"], b["rel"])
    gap_h = abs((a["t"] - b["t"]).total_seconds()) / 3600
    if a["has_time"] and b["has_time"]:
        ts = 1.0 if gap_h <= 1 else 0.75 if gap_h <= 3 else 0.45 if gap_h <= 8 else 0.0
    else:
        ts = 0.55 if a["t"].date() == b["t"].date() else 0.0
    score = ts * rel
    if ts > 0:
        if a["camera"] and a["camera"] == b["camera"]:
            score += 0.1
        shared = a["folders"] & b["folders"]
        if any(tight.get(f) for f in shared):
            score += 0.2
        elif shared and a["has_time"] and b["has_time"] and gap_h <= 0.25:
            score += 0.15          # same folder, minutes apart — even with weak dates (file mtime) it is one set
        if a["gps"] and b["gps"]:
            d = _km(a["gps"], b["gps"])
            if d <= 1:
                score += 0.2
            elif d > 30 and gap_h < 2:
                score -= 0.3
    va, vb = a.get("vec"), b.get("vec")
    if va is not None and vb is not None and ts > 0:
        cos = float(va @ vb)
        if cos >= CLIP_SAME:
            score += 0.15          # той самий вигляд (та сама сцена/річ)
        elif cos < CLIP_DIFF:
            score -= 0.15          # зовсім інше, хоч і поруч у часі
    for sa, fa, na in a["series"]:
        for sb, fb, nb in b["series"]:
            if sa == sb and fa == fb and na is not None and nb is not None and 0 < abs(na - nb) <= 3:
                if ts * rel >= 0.3:
                    score += 0.35          # номери поспіль підсилюють близький надійний час
                elif rel < 0.3 or gap_h <= 48:
                    score += 0.55          # дат нема (лише імпорт) — номери головний сигнал
                # надійні дати за роки одна від одної: це серія назв (Аватар 1…8), а не подія
                break
        else:
            continue
        break
    return min(score, 1.0)


def _components(items, tight):
    dsu = DSU()
    best = {}
    order = sorted(items.values(), key=lambda x: x["t"])

    def link(a, b, s):
        if s >= LINK:
            dsu.union(a["id"], b["id"])
            for x in (a["id"], b["id"]):
                best[x] = max(best.get(x, 0), s)

    # сусіди за часом (кілька найближчих, щоб серія з двох камер теж зшивалась)
    for i, a in enumerate(order):
        for b in order[i + 1:i + 6]:
            if (b["t"] - a["t"]).total_seconds() > 8 * 3600 and b["has_time"] and a["has_time"]:
                break
            link(a, b, _pair_score(a, b, tight))
    # серії за номером (коли дати ненадійні — напр. лише дата копіювання)
    by_series = {}
    for it in items.values():
        for s, folder, n in it["series"]:
            if n is not None:
                by_series.setdefault((s, folder), []).append((n, it))
    for members in by_series.values():
        members.sort(key=lambda x: x[0])
        for (na, a), (nb, b) in zip(members, members[1:]):
            if 0 < nb - na <= 3:
                link(a, b, _pair_score(a, b, tight))
    groups = {}
    for x in best:
        groups.setdefault(dsu.find(x), []).append(x)
    return [g for g in groups.values() if len(g) >= 2], best


def _split(members, items):
    """Під-події: розрізати подію на великих паузах (≥ 5 хв і ≥ 4× медіанної паузи).
    Частини з < 3 файлів приєднуються до ближчої сусідньої. Файли без надійного часу
    лишаються лише в батьківській події."""
    timed = sorted((m for m in members if items[m]["has_time"] and items[m]["rel"] >= 0.4),
                   key=lambda m: items[m]["t"])
    if len(timed) < 8:
        return []
    gaps = [(items[b]["t"] - items[a]["t"]).total_seconds() for a, b in zip(timed, timed[1:])]
    med = sorted(gaps)[len(gaps) // 2]
    thr = max(SUB_MIN_GAP, SUB_FACTOR * med)
    # схожість сусідніх кадрів (CLIP): різке падіння = змінилась модель/річ
    sims = [float(items[a]["vec"] @ items[b]["vec"]) if items[a].get("vec") is not None
            and items[b].get("vec") is not None else None for a, b in zip(timed, timed[1:])]
    known = sorted(x for x in sims if x is not None)
    med_sim = known[len(known) // 2] if len(known) >= 5 else None
    parts, cur = [], [timed[0]]
    for m, g, sim in zip(timed[1:], gaps, sims):
        # вигляд різко змінився І була хоч якась пауза (фотограф міняє сумку/модель) — межа
        visual = (med_sim is not None and sim is not None and sim < med_sim - CLIP_DROP
                  and g >= max(60, 2 * med))
        if g >= thr or visual:
            parts.append(cur)
            cur = []
        cur.append(m)
    parts.append(cur)
    # дрібні частини — до ближчого сусіда
    changed = True
    while changed and len(parts) > 1:
        changed = False
        for i, p in enumerate(parts):
            if len(p) >= SUB_MIN_SIZE:
                continue
            left = (items[p[0]]["t"] - items[parts[i - 1][-1]]["t"]).total_seconds() if i > 0 else None
            right = (items[parts[i + 1][0]]["t"] - items[p[-1]]["t"]).total_seconds() if i + 1 < len(parts) else None
            j = i - 1 if right is None or (left is not None and left <= right) else i + 1
            lo, hi = sorted((i, j))
            parts[lo:hi + 1] = [parts[lo] + parts[hi]]
            changed = True
            break
    return parts if len(parts) >= 2 else []


def _centroid(members, items):
    vs = [items[m]["vec"] for m in members if items[m].get("vec") is not None]
    if not vs:
        return None
    import numpy as np
    c = np.stack(vs).mean(axis=0)
    return c / np.linalg.norm(c)


def _parent_folders(members, items, root_ok=False) -> set:
    """Спільні батьківські папки групи (не корінь імпорту): «byLEUS/Фотосесія 2022/Окуляри» → «byLEUS/Фотосесія 2022»."""
    out = None
    for m in members:
        from skrynia.names import is_generic_folder
        ps = {f.rsplit("/", 1)[0] for f in items[m]["folders"] if f.count("/") >= (1 if root_ok else 2)}
        ps = {p for p in ps if not is_generic_folder(p.rsplit("/", 1)[-1])}
        out = ps if out is None else out & ps
    return out or set()


def _group_info(g, items) -> dict:
    ts = [items[m]["t"] for m in g]
    return {"g": g, "lo": min(ts), "hi": max(ts), "c": _centroid(g, items),
            "timed": all(items[m]["has_time"] for m in g),
            "rel": max(items[m]["rel"] for m in g), "parents": _parent_folders(g, items),
            "roots": _parent_folders(g, items, root_ok=True)}


def join_check(cur, x) -> dict:
    """Whether group x continues the shoot `cur` (same day, same look or folder) — with the numbers,
    so the event page can explain why two groups stayed separate."""
    weak = cur["rel"] < STRONG_REL and x["rel"] < STRONG_REL
    gap_h = (x["lo"] - cur["hi"]).total_seconds() / 3600
    same_day = x["lo"].date() == cur["hi"].date()
    if weak or not (x["timed"] and cur["timed"]):
        gap_ok = same_day
    else:
        gap_ok = gap_h <= DAY_GAP_H
    look = float(x["c"] @ cur["c"]) if x["c"] is not None and cur["c"] is not None else None
    folder = bool(x["parents"] & cur["parents"])
    root = bool(x["roots"] & cur["roots"])
    if weak:
        ok_look = look is not None and (look >= DAY_CLIP_WEAK or (root and look >= DAY_CLIP_ROOT))
    else:
        ok_look = look is not None and look >= DAY_CLIP
    dated = x["rel"] >= 0.3 and cur["rel"] >= 0.3
    return {"ok": dated and gap_ok and (ok_look or folder), "gap_h": round(gap_h, 1), "same_day": same_day,
            "look": None if look is None else round(look, 2), "folder": folder, "root": root, "weak": weak,
            "dated": dated}


def _merge_days(comps, items):
    """One shoot made of many small groups (each product — 2–3 frames, a pause between products) is one
    event, and the groups become its sub-events. Neighbouring groups of one day merge when they look alike
    (same studio/background, CLIP) or share a parent folder (see join_check). Returns [(files, parts|None)]."""
    info = sorted((_group_info(g, items) for g in comps), key=lambda x: x["lo"])
    clusters = []
    for x in info:
        # any earlier shoot of the same day may continue (products are not always shot in one run)
        cur = next((c for c in reversed(clusters[-12:]) if join_check(c, x)["ok"]), None)
        if cur:
            cur["parts"].append(x["g"])
            cur["hi"] = max(cur["hi"], x["hi"])
            cur["rel"] = max(cur["rel"], x["rel"])
            cur["parents"] |= x["parents"]
            cur["roots"] |= x["roots"]
            if x["c"] is not None:
                cur["c"] = _centroid([m for p in cur["parts"] for m in p], items)
            continue
        clusters.append({**x, "parts": [x["g"]]})
    return [([m for p in c["parts"] for m in p], c["parts"] if len(c["parts"]) >= 2 else None) for c in clusters]


def regroup(con) -> dict:
    items = _load(con)
    tight = _tight_folders(items)
    comps, best = _components(items, tight)
    vg = _versions(con)
    # подія — щонайменше два РІЗНІ знімки: два файли однієї картинки (Logo.png + Logo.jpg) — не подія
    comps = [g for g in comps if len({vg[m][0] if m in vg else m for m in g}) >= 2]
    # «Це не подія» від користувача: такий набір більше не збирається (перетин ≥ 70%)
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    dismissed = [set(x) for x in json.loads(row[0])] if row else []
    if dismissed:
        comps = [g for g in comps if not any(len(set(g) & d) >= 0.7 * len(set(g) | d) for d in dismissed)]
    last_batch = con.execute("SELECT COALESCE(MAX(id), 0) FROM batches").fetchone()[0]
    vetoed = {(r["file_id"], r["label_id"]) for r in con.execute(
        "SELECT file_id, label_id FROM legacy_file_labels WHERE source='user' AND sign=-1")}
    solid = {(r["file_id"], r["label_id"]) for r in con.execute(
        "SELECT file_id, label_id FROM legacy_file_labels WHERE source='user' AND sign=1")}
    # старий формат причин сумніву (до під-подій)
    con.execute("""DELETE FROM legacy_file_labels WHERE source='model' AND model='events'
                   AND label_id IN (SELECT id FROM legacy_labels WHERE type='service')""")
    stats = {"events": 0, "sub": 0, "new": 0, "files": 0, "uncertain": 0, "_solid": solid}

    groups, origs = [], []
    by_group = {}
    for f, (g, _main) in vg.items():
        by_group.setdefault(g, []).append(f)
    # назви старих подій — щоб група, яка стала під-подією, не втратила свою назву (твою чи від моделі)
    old_names = {}
    for r in con.execute("SELECT id, name, extra FROM legacy_labels WHERE type='event' AND parent_id=0").fetchall():
        ex = json.loads(r["extra"] or "{}")
        from skrynia.vision import language_problem
        if ex.get("renamed") or (ex.get("ai_title") and not language_problem(ex["ai_title"])):
            fs = frozenset(x[0] for x in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1", (r["id"],)))
            old_names[fs] = r["name"] if ex.get("renamed") else ex["ai_title"]
    merged = _merge_days(comps, items)
    parts_of = []
    for members, parts in sorted(merged, key=lambda x: min(items[m]["t"] for m in x[0])):
        parts_of.append(parts)
        name, lo, hi = _name(con, members, items)
        # версії (оброблена для сайту, стиснута в месенджері) — теж у події свого оригіналу
        expanded = list(members)
        for m in members:
            g, main = vg.get(m, (None, None))
            if g is not None and main == m:
                for other in by_group[g]:
                    if other not in expanded:
                        expanded.append(other)
                        best[other] = max(best.get(other, 0), 0.8)
        groups.append((expanded, name, lo, hi))
        origs.append(members)
    tops = _sync(con, groups, 0, best, vetoed, last_batch, stats, vg)
    stats["events"] = len(tops)
    stats["files"] = sum(len(m) for _, m in tops)

    for (lid, _expanded), members, given in zip(tops, origs, parts_of):
        ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0])
        plo, phi = datetime.fromisoformat(ex["start"]), datetime.fromisoformat(ex["end"])
        parts = given or _split(members, items)
        sub = []
        for part in parts:
            ts = [items[m]["t"] for m in part]
            pset = set(part)
            old = next((n for fs, n in old_names.items() if len(fs & pset) >= 0.8 * max(len(fs), len(pset))), None)
            folder_ = _name(con, part, items)[0] if given else ""
            folder_ = folder_.split(" · ")[0] if " · " in folder_ else None     # своя папка виробу → її назва
            name = _label_name(con, part, members) or (old.split(" · ")[0] if old else None) \
                or folder_ or _sub_name(plo, phi, part, items)
            sub.append((part, name, min(ts), max(ts)))
        stats["sub"] += len(_sync(con, sub, lid, best, vetoed, last_batch, stats, vg))
    del stats["_solid"]
    con.commit()
    return stats
