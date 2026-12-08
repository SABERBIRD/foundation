"""Операції з мітками: об'єднання й пошук «однакових» міток.

- merge(src → tgt): файли (і твої «так/ні») переходять до цільової, стара назва — псевдонім.
  Подія, злита з міткою, перестає бути подією (набір запам'ятовується).
- Однакові назви з точністю до розділових знаків і регістру («Енн/Вуді», «Енн|Вуді», «енн вуді»)
  зливаються автоматично — це очевидно одне й те саме.
- Мітки, що стоять майже на тих самих файлах (≥ 80% спільних), пропонуються до об'єднання
  на сторінці «Мітки» — тут рішення за тобою (може бути «WAR» і «Сумка Енн» на тих самих фото).
"""

import json
import re

from . import db

SAME_FILES = 0.8
USER_TYPES = ("tag", "entity", "collection")


def norm(name: str) -> str:
    return " ".join(re.findall(r"[^\W_]+", name.lower()))


def _is_mine(row) -> bool:
    if row["type"] in USER_TYPES:
        return True
    try:
        return bool(json.loads(row["extra"] or "{}").get("renamed"))
    except ValueError:
        return False


def _dismiss(con, fids):
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    dismissed = json.loads(row[0]) if row else []
    dismissed.append(sorted(fids))
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('dismissed_events', ?)", (db.dumps(dismissed[-500:]),))


def merge(con, src_id: int, tgt_id: int) -> list[str]:
    """Злити мітку src у tgt. Повертає файли, яких це торкнулось."""
    src = con.execute("SELECT * FROM labels WHERE id=?", (src_id,)).fetchone()
    tgt = con.execute("SELECT * FROM labels WHERE id=?", (tgt_id,)).fetchone()
    if not src or not tgt or src_id == tgt_id:
        return []
    fids = [r[0] for r in con.execute("SELECT DISTINCT file_id FROM file_labels WHERE label_id=? AND sign=1", (src_id,))]
    for fid in fids:
        db.assign(con, fid, tgt_id, "user", confidence=0.9)
        con.execute("UPDATE file_labels SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'", (fid, tgt_id))
    for (fid,) in con.execute("SELECT file_id FROM file_labels WHERE label_id=? AND source='user' AND sign=-1",
                              (src_id,)).fetchall():
        db.assign(con, fid, tgt_id, "user", sign=-1, confidence=0.9)
        con.execute("UPDATE file_labels SET solid=1 WHERE file_id=? AND label_id=? AND source='user'", (fid, tgt_id))
    tex = json.loads(tgt["extra"] or "{}")
    sex = json.loads(src["extra"] or "{}")
    tex["aliases"] = sorted(set(tex.get("aliases", []) + [src["name"]] + sex.get("aliases", [])) - {tgt["name"]})
    learn = tex.setdefault("learn", {})
    for k, v in sex.get("learn", {}).items():
        learn[k] = learn.get(k, 0) + v
    con.execute("UPDATE labels SET extra=? WHERE id=?", (db.dumps(tex), tgt_id))
    unsure = db.label_id(con, "service", db.UNCERTAIN)
    drop = []
    if src["type"] == "event" and src["parent_id"] == 0:
        _dismiss(con, fids)
        drop = [src_id] + [r[0] for r in con.execute("SELECT id FROM labels WHERE parent_id=? AND type='event'", (src_id,))]
    elif _is_mine(src):
        drop = [src_id]
    for i in drop:                         # автоматичну ознаку (папку) не видаляємо — це зчитане з файлу
        con.execute("DELETE FROM file_labels WHERE label_id=?", (i,))
        con.execute("DELETE FROM file_labels WHERE label_id=? AND json_extract(value,'$.мітка')=?", (unsure, i))
        con.execute("DELETE FROM labels WHERE id=?", (i,))
    db.log(con, "merge", "label", tgt_id, {"from": src["name"], "into": tgt["name"], "files": len(fids)})
    db.enqueue(con, "recheck", "", tgt_id, priority=90)
    return fids


def auto_merge_same_names(con) -> int:
    """Твої мітки з однаковою назвою (без урахування розділових знаків і регістру) — злити.
    Лишається та, що на більшій кількості файлів (при рівності — старша)."""
    rows = con.execute(f"""SELECT l.*, (SELECT COUNT(*) FROM file_labels fl WHERE fl.label_id=l.id AND fl.sign=1) AS n
                           FROM labels l WHERE l.type IN ({",".join("?" * len(USER_TYPES))})""", USER_TYPES).fetchall()
    groups = {}
    for r in rows:
        groups.setdefault(norm(r["name"]), []).append(r)
    merged = 0
    for same in groups.values():
        if len(same) < 2:
            continue
        same.sort(key=lambda r: (-r["n"], r["id"]))
        for r in same[1:]:
            merge(con, r["id"], same[0]["id"])
            merged += 1
    con.commit()
    return merged


def similar_pairs(con, limit: int = 30) -> list[tuple]:
    """Пари міток (твоїх і подій) майже на тих самих файлах: [(src_row, tgt_row, частка)]."""
    rows = con.execute("""SELECT l.* FROM labels l WHERE l.type IN ('tag','entity','collection','event')
                          AND l.parent_id=0""").fetchall()
    byid = {r["id"]: r for r in rows}
    files = {}
    for lid, fid in con.execute("""SELECT fl.label_id, fl.file_id FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                   WHERE fl.sign=1 AND l.parent_id=0
                                   AND l.type IN ('tag','entity','collection','event')"""):
        files.setdefault(lid, set()).add(fid)
    sets = {lid: (byid[lid], s) for lid, s in files.items() if len(s) >= 2 and lid in byid}
    by_file = {}
    for lid, (_r, s) in sets.items():
        for f in s:
            by_file.setdefault(f, []).append(lid)
    seen, out = set(), []
    for lids in by_file.values():
        for i in range(len(lids)):
            for j in range(i + 1, len(lids)):
                a, b = sorted((lids[i], lids[j]))
                if (a, b) in seen:
                    continue
                seen.add((a, b))
                (ra, sa), (rb, sb) = sets[a], sets[b]
                if ra["type"] == "event" and rb["type"] == "event":
                    continue
                share = len(sa & sb) / len(sa | sb)
                if share >= SAME_FILES:
                    # зливаємо в твою мітку (подію — у мітку)
                    src, tgt = (ra, rb) if (not _is_mine(ra) or (len(sa) < len(sb) and _is_mine(rb))) else (rb, ra)
                    out.append((src, tgt, share))
    out.sort(key=lambda x: -x[2])
    return out[:limit]
