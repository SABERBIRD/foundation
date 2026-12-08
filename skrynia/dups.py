"""Дублікати без нейромереж (processing.md → «Дублікати»).

1. Хеш файлу — точні копії: це один запис у files, копії видно в origins.
2. Хеш пікселів — ті самі пікселі, інші метадані → мітка «копії», головна копія — з метаданими.
3. Перцептивний хеш (dHash) — стиснуті/зменшені копії → мітка «схожі» з впевненістю за відстанню.
Повні копії зберігаються один раз — це не видалення.
"""

import json

from . import db
from .images import hamming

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


def refresh(con) -> dict:
    rows = con.execute("""SELECT id, pixel_hash, dhash, width, height FROM files
                          WHERE pixel_hash IS NOT NULL AND trashed_at IS NULL""").fetchall()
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
