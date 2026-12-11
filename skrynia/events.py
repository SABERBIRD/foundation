"""Групування в події й під-події без LLM (architecture.md → «Сигнали → мітки; групи — за схожістю міток»).

Кожен сигнал окремо слабкий, разом — сильні:
  час (з урахуванням надійності джерела дати), шаблон назви з номерами поспіль, та сама камера,
  «тісна» папка (її файли в межах кількох днів), близький GPS.
Папка-звалище (файли за роки) майже нічого не важить.

Пари файлів отримують бал зв'язку; зв'язані компоненти = події. Подія — мітка типу `event`,
призначення — джерело `model`, модель `events-v1`, з впевненістю. Слабко прив'язані файли
отримують «Невпевнено»; позначка знімається сама після кількох незалежних підтверджень
(подія знову зібралась так само після того, як поруч у часі додались нові файли).
«Залізобетон» користувача: «точно ні» виключає файл з події, «точно так» тримає його.

Під-події: велика подія (фотосесія) ріжеться на частини за паузами між кадрами — зазвичай це
зміна моделі/виробу. Згодом межі уточнюватиме схожість вигляду (CLIP).
Серія назв з надійними датами за роки (Аватар 1…8) — не подія: це лише мітка «Серія назви».
"""

import json
import math
import re
from datetime import datetime

from . import db
from .dups import DSU

MODEL = "events-v1"
LINK = 0.5              # мінімальний бал зв'язку
WEAK = 0.65             # нижче — «Невпевнено»
CONFIRM_TO_CLEAR = 3    # стільки підтверджень знімають сумнів
TIGHT_FOLDER_DAYS = 14
SUB_MIN_GAP = 5 * 60     # під-події: пауза ≥ 5 хв …
SUB_FACTOR = 4           # … і ≥ 4× медіанної паузи між кадрами
SUB_MIN_SIZE = 3
CLIP_SAME = 0.88         # косинус ембедингів CLIP: «той самий вигляд» (калібрувати на даних)
CLIP_DIFF = 0.55         # «зовсім інше»
CLIP_DROP = 0.10         # під-подія: схожість сусідніх кадрів упала на стільки нижче медіани
DAY_GAP_H = 3            # зйомка з кількох груп: між групами до 3 год (або той самий день, якщо лише дата) …
DAY_CLIP = 0.80          # … і той самий вигляд (студія, фон) — середні ембединги груп схожі
# Weak dates (file mtime / file name, e.g. product sets exported for a website on one day): the same
# calendar day is enough, and the look / folder test is looser — the real shoot time is unknown anyway.
DAY_CLIP_WEAK = 0.72
DAY_CLIP_ROOT = 0.65     # weak dates, only the import root is shared: still need some visual likeness
STRONG_REL = 0.9         # EXIF / video dates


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
        from . import clip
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
        from .names import is_generic_folder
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


def explain_neighbours(con, lid) -> list[dict]:
    """For the event page: other top-level events of the same day and why they were not merged with this one."""
    me = {r[0] for r in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1", (lid,))}
    ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0] or "{}")
    if not ex.get("start") or not me:
        return []
    items = _load(con)
    mine = [m for m in me if m in items]
    if not mine:
        return []
    a = _group_info(mine, items)
    out = []
    for r in con.execute("""SELECT id, name, extra FROM legacy_labels WHERE type='event' AND parent_id=0 AND id<>?
                            AND substr(json_extract(extra,'$.start'),1,10)=?""", (lid, ex["start"][:10])).fetchall():
        fs = [x[0] for x in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1", (r["id"],))
              if x[0] in items]
        if not fs:
            continue
        b = _group_info(fs, items)
        first, second = (a, b) if a["lo"] <= b["lo"] else (b, a)
        chk = join_check(first, second)
        srcs = sorted({items[m]["src"] for m in fs + mine})
        out.append({"id": r["id"], "name": r["name"], **chk, "src": srcs})
    return out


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
    for lid, name, fid in con.execute(f"""SELECT l.id, l.name, fl.file_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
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


def _sync(con, groups, parent_id, items, best, vetoed, last_batch, stats, versions=None):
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
    for r in con.execute("""SELECT fl.label_id, fl.file_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                            WHERE l.type='event' AND l.parent_id=? AND ((fl.source='model' AND fl.model=? AND fl.sign=1) OR fl.source='user')""",
                         (parent_id, MODEL)):
        existing.setdefault(r["label_id"], set()).add(r["file_id"])
    for r in con.execute("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=?", (parent_id,)):
        existing.setdefault(r["id"], set())
    history = {lid: {picture(f) for f in fs} for lid, fs in existing.items()}
    used, out = set(), []
    for members, name, lo, hi in groups:
        mset = set(members)
        cand, overlap = None, 0.0
        pictures = {picture(f) for f in mset}
        for lid, old in history.items():
            if lid in used or not old:
                continue
            j = len(pictures & old) / len(pictures | old)
            if j > overlap:
                cand, overlap = lid, j
        if cand is not None and overlap >= 0.3:
            lid = cand
            ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0])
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
                    "SELECT 1 FROM legacy_labels WHERE type='event' AND parent_id=? AND name=? AND id<>?",
                    (parent_id, name, lid)).fetchone():
                con.execute("UPDATE legacy_labels SET name=? WHERE id=?", (name, lid))
            for gone in existing[lid] - mset:
                db.unassign(con, gone, lid, "model", MODEL)
                db.clear_uncertain(con, gone, f"events:{lid}")
        else:
            if parent_id and pictures <= rejected.get(parent_id, set()):
                continue
            base, k = name, 2
            while con.execute("SELECT 1 FROM legacy_labels WHERE type='event' AND parent_id=? AND name=?",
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
                con.execute("DELETE FROM legacy_file_labels WHERE file_id=? AND label_id=? AND source='model'", (m, lid))
                db.clear_uncertain(con, m, f"events:{lid}")
                continue
            c = round(best.get(m, LINK), 2)
            if c < WEAK and _visual_support(m, members, items) >= CLIP_SAME - 0.03:
                c = max(c, 0.75)       # дата/назва слабкі, але на вигляд — та сама зйомка
            prev = con.execute("SELECT confirmations FROM legacy_file_labels WHERE file_id=? AND label_id=? AND source='model' AND model=?",
                               (m, lid, MODEL)).fetchone()
            db.assign(con, m, lid, "model", model=MODEL, confidence=c, confirm=bool(prev) and grew)
            conf_n = (prev["confirmations"] + (1 if grew else 0)) if prev else 1
            solid_yes = (m, lid) in stats["_solid"]
            if parent_id == 0 and c < WEAK and conf_n < CONFIRM_TO_CLEAR and not solid_yes:
                db.mark_uncertain(con, m, f"events:{lid}",
                                  f"не впевнена, що файл належить до події «{name}» (зв'язок {c:.2f})", c, about=lid)
                stats["uncertain"] += 1
            else:
                db.clear_uncertain(con, m, f"events:{lid}")
            confs.append(c)
        ex.update({"start": lo.isoformat(), "end": hi.isoformat(), "size": len(confs),
                   "confidence": round(sum(confs) / max(1, len(confs)), 2), "last_batch": last_batch})
        con.execute("UPDATE legacy_labels SET extra=? WHERE id=?", (db.dumps(ex), lid))
        out.append((lid, members))
    for lid, old in existing.items():
        if lid in used:
            continue
        for m in old:
            db.unassign(con, m, lid, "model", MODEL)
            db.clear_uncertain(con, m, f"events:{lid}")
        _drop_if_empty(con, lid)
    return out


def _drop_if_empty(con, lid):
    """Remove obsolete events while preserving the history of rejected files."""
    for (kid,) in con.execute("SELECT id FROM legacy_labels WHERE parent_id=? AND type='event'", (lid,)).fetchall():
        con.execute("DELETE FROM legacy_file_labels WHERE label_id=? AND source='model' AND model=?", (kid, MODEL))
        _drop_if_empty(con, kid)
    if not con.execute("SELECT 1 FROM legacy_file_labels WHERE label_id=? AND (sign=1 OR source='user')", (lid,)).fetchone() and \
            not con.execute("SELECT 1 FROM legacy_labels WHERE parent_id=?", (lid,)).fetchone():
        con.execute("DELETE FROM legacy_file_labels WHERE label_id=?", (lid,))
        con.execute("DELETE FROM legacy_labels WHERE id=?", (lid,))


def drop_empty_events(con) -> int:
    """Remove empty leaf events that have no user statements."""
    n = 0
    for (lid,) in con.execute("""SELECT id FROM legacy_labels l WHERE type='event' AND NOT EXISTS
                                 (SELECT 1 FROM legacy_file_labels fl WHERE fl.label_id=l.id AND (fl.sign=1 OR fl.source='user'))
                                 AND NOT EXISTS (SELECT 1 FROM legacy_labels k WHERE k.parent_id=l.id)""").fetchall():
        con.execute("DELETE FROM legacy_file_labels WHERE label_id=?", (lid,))
        con.execute("DELETE FROM legacy_labels WHERE id=?", (lid,))
        n += 1
    return n


def _versions(con, include_trashed=False):
    """Групи копій/версій: файл → (група, оригінал групи)."""
    out, mains = {}, {}
    for r in con.execute("""SELECT fl.file_id, fl.label_id, fl.value FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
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


def _visual_support(m, members, items) -> float:
    """Середня схожість файлу з 3 найсхожішими іншими файлами події (CLIP) або 0."""
    v = items.get(m, {}).get("vec")
    if v is None:
        return 0.0
    sims = sorted((float(v @ items[o]["vec"]) for o in members[:300]
                   if o != m and items.get(o, {}).get("vec") is not None), reverse=True)[:3]
    return sum(sims) / len(sims) if sims else 0.0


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
        from .vision import language_problem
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
    tops = _sync(con, groups, 0, items, best, vetoed, last_batch, stats, vg)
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
        stats["sub"] += len(_sync(con, sub, lid, items, best, vetoed, last_batch, stats, vg))
    del stats["_solid"]
    con.commit()
    return stats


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
    vg = _versions(con, include_trashed=True)
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    dismissed = [set(x) for x in json.loads(row[0])] if row else []
    last_batch = con.execute("SELECT COALESCE(MAX(id), 0) FROM batches").fetchone()[0]
    vetoed = {(r["file_id"], r["label_id"]) for r in con.execute(
        "SELECT file_id, label_id FROM legacy_file_labels WHERE source='user' AND sign=-1")}
    solid = {(r["file_id"], r["label_id"]) for r in con.execute(
        "SELECT file_id, label_id FROM legacy_file_labels WHERE source='user' AND sign=1")}
    stats = {"events": 0, "sub": 0, "new": 0, "files": 0, "uncertain": 0, "_solid": solid, "named_kept": 0}
    best = {}
    groups, parts_of = [], []
    for ps in res["sessions"]:
        parts = [[f for f in res["groups"][p] if f in items] for p in ps]
        parts = [p for p in parts if p]
        members = [f for p in parts for f in p]
        if len({vg[m][0] if m in vg else m for m in members}) < 2:
            continue                                   # one picture (or its versions) is not an event
        if any(len(set(members) & d) >= 0.7 * len(set(members) | d) for d in dismissed):
            continue                                   # «Це не подія»
        for m in members:
            best[m] = 1.0
        name, lo, hi = _name(con, members, items)
        groups.append((members, name, lo, hi))
        parts_of.append(parts)
    # events the user named and nothing matches any more → his labels (before _sync drops them)
    named = [r[0] for r in con.execute("""SELECT id FROM legacy_labels WHERE type='event' AND parent_id=0
                                        AND json_extract(extra, '$.renamed')""")]
    if named:
        sets = [{vg.get(f, (f, None))[0] for f in g[0]} for g in groups]
        for lid in named:
            fs = {x[0] for x in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1", (lid,))}
            history = fs | {x[0] for x in con.execute(
                "SELECT file_id FROM legacy_file_labels WHERE label_id=? AND source='user' AND sign=-1", (lid,))}
            history = {vg.get(f, (f, None))[0] for f in history}
            if fs and not any(len(history & g) / len(history | g) >= 0.3 for g in sets):
                from . import labelops
                labelops.to_tag(con, lid)
                stats["named_kept"] += 1
    tops = _sync(con, groups, 0, items, best, vetoed, last_batch, stats, vg)
    stats["events"] = len(tops)
    stats["files"] = sum(len(m) for _, m in tops)
    for (lid, members), parts in zip(tops, parts_of):
        sub = []
        if len(parts) > 1:
            ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0])
            plo, phi = datetime.fromisoformat(ex["start"]), datetime.fromisoformat(ex["end"])
            for part in parts:
                ts = [items[m]["t"] for m in part]
                folder_ = _name(con, part, items)[0]
                folder_ = folder_.split(" · ")[0] if " · " in folder_ else None
                nm = _label_name(con, part, members) or folder_ or _sub_name(plo, phi, part, items)
                sub.append((part, nm, min(ts), max(ts)))
        stats["sub"] += len(_sync(con, sub, lid, items, best, vetoed, last_batch, stats, vg))
    stats["dropped_empty"] = drop_empty_events(con)
    del stats["_solid"]
    return stats
