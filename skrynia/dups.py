"""Дублікати без нейромереж (processing.md → «Дублікати»).

1. Хеш файлу — точні копії: це один запис у files, копії видно в origins.
2. Хеш пікселів — ті самі пікселі, інші метадані → мітка «копії», головна копія — з метаданими.
3. Перцептивний хеш (dHash) — стиснуті/зменшені копії → мітка «схожі» з впевненістю за відстанню.
Повні копії зберігаються один раз — це не видалення.
"""

import json

from . import db, names
from .images import hamming

SAME_SHOT_CLIP = 0.85    # той самий кадр (час з EXIF до секунди), але обрізаний — CLIP не мусить бути ≥ 0,92

SIMILAR_MAX = 5          # біт із 64
ASPECT_TOL = 0.03        # версія — те саме співвідношення сторін (±3%)
CLIP_VERSION = 0.92      # і, якщо є CLIP, майже той самий вигляд
MIN_BITS = 8
MODEL = "dups-v1"


class DSU:
    def __init__(self):
        self.p = {}

    def find(self, x):
        self.p.setdefault(x, x)
        while self.p[x] != x:
            self.p[x] = self.p[self.p[x]]
            x = self.p[x]
        return x

    def union(self, a, b):
        ra, rb = self.find(a), self.find(b)
        if ra != rb:
            self.p[max(ra, rb)] = min(ra, rb)


def _meta_richness(con, fid):
    r = con.execute("SELECT data FROM results WHERE file_id=? AND step='image'", (fid,)).fetchone()
    d = json.loads(r[0]) if r else {}
    return (d.get("tags", 0), "gps" in d, "taken" in d)


def _rebuild(con, type_, groups, conf_of):
    """Перебудувати групи міток типу type_ (лише автоматичні призначення)."""
    old = {r["id"] for r in con.execute("SELECT id FROM labels WHERE type=?", (type_,))}
    con.execute(f"DELETE FROM file_labels WHERE source='model' AND model=? AND label_id IN "
                f"(SELECT id FROM labels WHERE type=?)", (MODEL, type_))
    used = set()
    for members in groups:
        members = sorted(members)
        main = max(members, key=lambda m: (_meta_richness(con, m), m))
        # назва за головним файлом: «Версії · IMG_20220608_181710.jpg» замість хешу
        o = con.execute("SELECT rel FROM origins WHERE file_id=? ORDER BY id LIMIT 1", (main,)).fetchone()
        title = ("Копії" if type_ == "copies" else "Версії") + " · " + (o[0].rsplit("/", 1)[-1] if o else main[:12])
        lid = db.label_id(con, type_, title, extra={"key": members[0][:12]})
        if lid in used:
            lid = db.label_id(con, type_, f"{title} ({main[:6]})")
        used.add(lid)
        for m in members:
            db.assign(con, m, lid, "model", model=MODEL, confidence=conf_of(m, members),
                      value={"головна": True} if m == main else None)
    for lid in old - used:
        if not con.execute("SELECT 1 FROM file_labels WHERE label_id=?", (lid,)).fetchone():
            con.execute("DELETE FROM labels WHERE id=?", (lid,))


def _shot(r):
    """Що відомо про момент зйомки: камера, час з EXIF до секунди, частки секунди, номер у серії назв."""
    if r["date_source"] != "exif" or not r["taken_at"]:
        return None
    try:
        ex = json.loads(r["extra"] or "{}")
    except ValueError:
        ex = {}
    if not ex.get("camera"):
        return None
    stem = (r["rel"] or "").rsplit("/", 1)[-1].rsplit(".", 1)[0]
    return {"camera": ex["camera"], "taken": r["taken_at"][:19], "subsec": ex.get("subsec"),
            "series": names.series(stem) if stem else None}


def _other_frame(a, b) -> bool:
    """Два різні кадри тієї самої камери: інший час зйомки, інші частки секунди
    або сусідні номери в тій самій серії назв (DSC_0277 / DSC_0278)."""
    if not a or not b or a["camera"] != b["camera"]:
        return False
    if a["taken"] != b["taken"]:
        return True
    if a["subsec"] and b["subsec"] and a["subsec"] != b["subsec"]:
        return True
    sa, sb = a["series"], b["series"]
    return bool(sa and sb and sa[0] == sb[0] and sa[1] != sb[1])


def refresh(con) -> dict:
    rows = con.execute("""SELECT id, pixel_hash, dhash, width, height, taken_at, date_source, extra,
                                 (SELECT rel FROM origins o WHERE o.file_id=files.id ORDER BY o.id LIMIT 1) AS rel
                          FROM files WHERE pixel_hash IS NOT NULL AND trashed_at IS NULL""").fetchall()
    shot = {r["id"]: _shot(r) for r in rows}
    try:
        from . import clip
        vecs = clip.vectors(con)
    except Exception:
        vecs = {}
    by_px = {}
    for r in rows:
        by_px.setdefault(r["pixel_hash"], []).append(r["id"])
    copies = [v for v in by_px.values() if len(v) > 1]
    _rebuild(con, "copies", copies, lambda m, g: 1.0)

    # схожі: один представник на групу пікселів; кандидати — спільна «смуга» з 8 біт
    reps = {}
    for r in rows:
        reps.setdefault(r["pixel_hash"], r)
    # майже однотонні (скріни, слайди на білому) дають майже нульовий dHash — для схожості непридатні
    reps = [r for r in reps.values() if r["dhash"] and MIN_BITS <= bin(int(r["dhash"], 16)).count("1") <= 64 - MIN_BITS]
    bands = {}
    for r in reps:
        h = int(r["dhash"], 16)
        for b in range(8):
            bands.setdefault((b, (h >> (b * 8)) & 0xFF), []).append(r)
    dsu = DSU()
    dist = {}
    for bucket in bands.values():
        if len(bucket) < 2 or len(bucket) > 500:      # надто загальна смуга (однотонні) — пропуск
            continue
        for i in range(len(bucket)):
            for j in range(i + 1, len(bucket)):
                a, b = bucket[i], bucket[j]
                d = hamming(a["dhash"], b["dhash"])
                if d > SIMILAR_MAX:
                    continue
                if _other_frame(shot[a["id"]], shot[b["id"]]):
                    continue          # сусідні кадри серії (DSC_0277 / DSC_0278) — не версії
                # різні кадри однієї зйомки на тому самому фоні теж мають близький dHash —
                # версія ж має ті самі пропорції й майже той самий вигляд
                ra = a["width"] / a["height"] if a["height"] else 0
                rb = b["width"] / b["height"] if b["height"] else 0
                if not ra or not rb or abs(ra - rb) / max(ra, rb) > ASPECT_TOL:
                    continue
                va, vb = vecs.get(a["id"]), vecs.get(b["id"])
                if va is not None and vb is not None and float(va @ vb) < CLIP_VERSION:
                    continue
                if True:
                    dsu.union(a["id"], b["id"])
                    for x in (a["id"], b["id"]):
                        dist[x] = min(dist.get(x, 64), d)
    # той самий кадр: та сама камера й час з EXIF до секунди (оброблена/обрізана копія
    # зберігає час зйомки, а dHash після обрізання вже інший)
    by_shot = {}
    for r in {r["pixel_hash"]: r for r in rows}.values():
        s = shot[r["id"]]
        if s:
            by_shot.setdefault((s["camera"], s["taken"]), []).append(r["id"])
    for ids in by_shot.values():
        for i in range(len(ids)):
            for j in range(i + 1, len(ids)):
                a, b = ids[i], ids[j]
                if _other_frame(shot[a], shot[b]):
                    continue
                va, vb = vecs.get(a), vecs.get(b)
                if va is not None and vb is not None and float(va @ vb) < SAME_SHOT_CLIP:
                    continue
                dsu.union(a, b)
                for x in (a, b):
                    dist[x] = min(dist.get(x, 64), 2)

    # ті самі пікселі, але різний EXIF-поворот → версії одна одної (повернута)
    by_raw = {}
    for r in rows:
        by_raw.setdefault(r["pixel_hash"].split(":")[0], {}).setdefault(r["pixel_hash"], r["id"])
    for variants in by_raw.values():
        ids = list(variants.values())
        for x in ids[1:]:
            dsu.union(ids[0], x)
        if len(ids) > 1:
            for x in ids:
                dist[x] = 0
    groups = {}
    for x in dist:
        groups.setdefault(dsu.find(x), []).append(x)
    similar = [g for g in groups.values() if len(g) > 1]
    _rebuild(con, "similar", similar, lambda m, g: round(1 - dist.get(m, 0) / 10, 2))
    con.commit()
    return {"copies": len(copies), "similar": len(similar)}
