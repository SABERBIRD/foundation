"""Group possible duplicates for review. Refresh never trashes files or transfers their labels.

Byte-identical imports share one file record with all original paths.
"""

import json

from . import db, names
from .images import hamming

SIMILAR_MAX = 5          # dHash: біт із 64 — стиснута/зменшена версія
ASPECT_TOL = 0.03        # версія — те саме співвідношення сторін (±3%)
CLIP_VERSION = 0.92      # і, якщо є CLIP, майже той самий вигляд
SAME_SHOT_CLIP = 0.85    # той самий кадр (час з EXIF до секунди), але обрізаний
MIN_BITS = 8
BURST_GAP = 2            # с між сусідніми кадрами серії «удар в удар»
BURST_CLIP = 0.93        # сусідні кадри серії — майже той самий вигляд…
BURST_CLIP_ALL = 0.90    # …і кожен з кожним (щоб повільна зміна сцени не злипалась у ланцюжок)
MODEL = "dups-v2"
TITLE = "Дублікати"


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


def _extra(r) -> dict:
    try:
        return json.loads(r["extra"] or "{}")
    except ValueError:
        return {}


def _shot(r):
    """Що відомо про момент зйомки: камера, час з EXIF до секунди, частки секунди, номер у серії назв."""
    if r["date_source"] != "exif" or not r["taken_at"]:
        return None
    ex = _extra(r)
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


def _seconds(iso: str) -> float:
    from datetime import datetime
    return datetime.fromisoformat(iso[:19]).timestamp()


# ---------------------------------------------------------------- групи

def _groups(con, rows, vecs):
    """Компоненти «той самий знімок або кадр тієї самої серії». Повертає (групи, як пов'язано)."""
    shot = {r["id"]: _shot(r) for r in rows}
    dsu, how = DSU(), {}

    def link(a, b, kind):
        dsu.union(a, b)
        for x in (a, b):
            if kind == "серія" or x not in how:
                how.setdefault(x, kind)

    # 1. ті самі пікселі
    by_px = {}
    for r in rows:
        by_px.setdefault(r["pixel_hash"], []).append(r["id"])
    for ids in by_px.values():
        for x in ids[1:]:
            link(ids[0], x, "копія")
    reps = list({r["pixel_hash"]: r for r in rows}.values())     # один представник на пікселі

    # 2. ті самі пікселі, інший EXIF-поворот
    by_raw = {}
    for r in reps:
        by_raw.setdefault(r["pixel_hash"].split(":")[0], []).append(r["id"])
    for ids in by_raw.values():
        for x in ids[1:]:
            link(ids[0], x, "версія")

    # 3. стиснута/зменшена версія: близький dHash, ті самі пропорції, той самий вигляд
    good = [r for r in reps if r["dhash"] and MIN_BITS <= bin(int(r["dhash"], 16)).count("1") <= 64 - MIN_BITS]
    bands = {}
    for r in good:
        h = int(r["dhash"], 16)
        for b in range(8):
            bands.setdefault((b, (h >> (b * 8)) & 0xFF), []).append(r)
    for bucket in bands.values():
        if len(bucket) < 2 or len(bucket) > 500:      # надто загальна смуга (однотонні) — пропуск
            continue
        for i in range(len(bucket)):
            for j in range(i + 1, len(bucket)):
                a, b = bucket[i], bucket[j]
                if hamming(a["dhash"], b["dhash"]) > SIMILAR_MAX or _other_frame(shot[a["id"]], shot[b["id"]]):
                    continue
                ra = a["width"] / a["height"] if a["height"] else 0
                rb = b["width"] / b["height"] if b["height"] else 0
                if not ra or not rb or abs(ra - rb) / max(ra, rb) > ASPECT_TOL:
                    continue
                va, vb = vecs.get(a["id"]), vecs.get(b["id"])
                if va is not None and vb is not None and float(va @ vb) < CLIP_VERSION:
                    continue
                link(a["id"], b["id"], "версія")

    # 4. той самий кадр (камера + час з EXIF до секунди), навіть обрізаний
    by_shot = {}
    for r in reps:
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
                link(a, b, "версія")

    # 5. серія «удар в удар»: сусідні кадри тієї самої камери до 2 с, майже той самий вигляд.
    # Без CLIP серію не збираємо — лише час замало (за 2 с люди встигають змінити позу).
    by_cam = {}
    for r in reps:
        s = shot[r["id"]]
        if s and vecs.get(r["id"]) is not None:
            by_cam.setdefault(s["camera"], []).append((_seconds(s["taken"]), r["id"]))
    for frames in by_cam.values():
        frames.sort()
        run = []
        for t, fid in frames:
            if run and t - run[-1][0] <= BURST_GAP and \
                    float(vecs[fid] @ vecs[run[-1][1]]) >= BURST_CLIP and \
                    all(float(vecs[fid] @ vecs[o]) >= BURST_CLIP_ALL for _, o in run):
                run.append((t, fid))
                continue
            _close_run(run, dsu, link)
            run = [(t, fid)]
        _close_run(run, dsu, link)

    comp = {}
    for r in rows:
        comp.setdefault(dsu.find(r["id"]), []).append(r["id"])
    return [g for g in comp.values() if len(g) > 1], how


def _close_run(run, dsu, link):
    for _, fid in run[1:]:
        if dsu.find(fid) != dsu.find(run[0][1]):
            link(run[0][1], fid, "серія")


# ---------------------------------------------------------------- який лишити

def keep_flag(con, fid):
    ex = json.loads(con.execute("SELECT extra FROM files WHERE id=?", (fid,)).fetchone()[0] or "{}")
    ex["keep"] = True
    ex.pop("dedupe", None)
    con.execute("UPDATE files SET extra=? WHERE id=?", (db.dumps(ex), fid))


def keep_all(con, lid):
    """«Лишити всі» — група запам'ятовується й більше не пропонується."""
    members = sorted(r[0] for r in con.execute("""SELECT fl.file_id FROM legacy_file_labels fl JOIN files f ON f.id=fl.file_id
                                                  WHERE fl.label_id=? AND f.trashed_at IS NULL""", (lid,)))
    row = con.execute("SELECT value FROM meta WHERE key='dups_keep_all'").fetchone()
    sets = json.loads(row[0]) if row else []
    sets.append(members)
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('dups_keep_all', ?)", (db.dumps(sets[-2000:]),))
    _clear_unsure(con, lid)
    db.log(con, "keep-all", "label", lid, {"files": members}, user_id=1)


def _clear_unsure(con, lid):
    unsure = db.label_id(con, "service", db.UNCERTAIN)
    con.execute("""DELETE FROM legacy_file_labels WHERE label_id=? AND source='model' AND model='dups'
                   AND json_extract(value,'$.дублі')=?""", (unsure, lid))


def _propose(con, lid, active, dismissed):
    if len(active) < 2 or any(active <= group for group in dismissed):
        return
    unsure = db.label_id(con, "service", db.UNCERTAIN)
    for fid in sorted(active):
        db.assign(con, fid, unsure, "model", model="dups", confidence=0.5,
                  value={"дублі": lid, "чому": "можливий збіг — порівняй кадри"})


def refresh(con) -> dict:
    """Перебудувати групи дублікатів і вирішити, що лишити. Файли, які ти сам поклав у кошик,
    у групи не беруться; ті, що пішли в кошик як дублі, — беруться (для сервісної сторінки)."""
    rows = con.execute("""SELECT id, pixel_hash, dhash, width, height, size, taken_at, date_source, extra, trashed_at,
                                 (SELECT rel FROM origins o WHERE o.file_id=files.id ORDER BY o.id LIMIT 1) AS rel
                          FROM files WHERE pixel_hash IS NOT NULL AND json_extract(extra, '$.project') IS NULL
                          AND (trashed_at IS NULL OR json_extract(extra, '$.dedupe') IS NOT NULL)""").fetchall()
    try:
        from . import clip
        vecs = clip.vectors(con)
    except Exception:
        vecs = {}
    groups, how = _groups(con, rows, vecs)
    byid = {r["id"]: r for r in rows}

    # старі групи (копії/версії окремо) — прибрати
    for t in ("copies", "similar"):
        con.execute("DELETE FROM legacy_file_labels WHERE source='model' AND label_id IN (SELECT id FROM legacy_labels WHERE type=?)", (t,))
    con.execute("DELETE FROM legacy_file_labels WHERE source='model' AND model='dups'")
    used = set()
    saved = con.execute("SELECT value FROM meta WHERE key='dups_keep_all'").fetchone()
    dismissed = [set(group) for group in json.loads(saved[0])] if saved else []
    for members in groups:
        members = sorted(members)
        # назва — за часом зйомки, не за назвою файлу (назви файлів користувачу не потрібні)
        taken = min((byid[m]["taken_at"] or "") for m in members)
        title = f"{TITLE} · {taken[:16].replace('T', ' ')}" if taken else f"{TITLE} · {members[0][:8]}"
        lid = db.label_id(con, "similar", title)
        if lid in used:
            lid = db.label_id(con, "similar", f"{title} ({members[0][:6]})")
        used.add(lid)
        kept = {m for m in members if not byid[m]["trashed_at"]}
        _propose(con, lid, kept, dismissed)
        main = max(kept or members, key=lambda m: ((byid[m]["width"] or 0) * (byid[m]["height"] or 0), m))
        for m in members:
            db.assign(con, m, lid, "model", model=MODEL, confidence=1.0,
                      value={"як": how.get(m, "копія"), **({"головна": True} if m == main else {})})
    for (lid,) in con.execute("SELECT id FROM legacy_labels WHERE type IN ('copies','similar')").fetchall():
        if lid not in used and not con.execute("SELECT 1 FROM legacy_file_labels WHERE label_id=?", (lid,)).fetchone():
            con.execute("DELETE FROM legacy_labels WHERE id=?", (lid,))
    asks = con.execute("SELECT COUNT(DISTINCT json_extract(value,'$.дублі')) FROM legacy_file_labels WHERE model='dups'").fetchone()[0]
    con.commit()
    return {"groups": len(groups), "trashed": 0, "ask": asks}
