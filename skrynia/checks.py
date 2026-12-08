"""Перевірка ручних міток за виглядом (CLIP). Людина теж помиляється: «точно так» — найвища вага,
але не 100%. Система нічого не перезаписує й не питає — лише ставить «Невпевнено» з причиною:

- файл позначено міткою, але він зовсім не схожий на решту файлів з нею (зайвий випадково);
- файл не позначено, але він дуже схожий на позначені (забули сусідній) — мітка пропонується
  автоматично («можливо, теж …»), рішення — за користувачем одним натиском.
"""

from . import db

MODEL = "clip-suggest"
MIN_MARKED = 4          # з меншою кількістю позначених «середнє» ще нічого не каже
OUTLIER_MAX = 0.70      # нижче цього (і нижче середнього − 2σ) — «не схожий на решту»
SUGGEST_MIN = 0.85      # вище цього (і не нижче найменш схожого позначеного) — «можливо, теж»
SUGGEST_LIMIT = 30


def user_marks(con) -> dict:
    try:
        import numpy as np
        from . import clip
        vecs = clip.vectors(con)
    except Exception:
        return {"labels": 0}
    if not vecs:
        return {"labels": 0}
    stats = {"labels": 0, "outliers": 0, "suggested": 0}
    labels = con.execute("""SELECT fl.label_id, l.name FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                            WHERE fl.source='user' AND fl.sign=1 AND l.type<>'space'
                            GROUP BY fl.label_id HAVING COUNT(*) >= ?""", (MIN_MARKED,)).fetchall()
    for lab in labels:
        lid, name = lab["label_id"], lab["name"]
        yes = [r[0] for r in con.execute(
            "SELECT file_id FROM file_labels WHERE label_id=? AND source='user' AND sign=1", (lid,))]
        no = {r[0] for r in con.execute(
            "SELECT file_id FROM file_labels WHERE label_id=? AND source='user' AND sign=-1", (lid,))}
        marked = [f for f in yes if f in vecs]
        if len(marked) < MIN_MARKED:
            continue
        stats["labels"] += 1
        m = np.stack([vecs[f] for f in marked])
        c = m.mean(axis=0)
        c /= np.linalg.norm(c)
        sims = m @ c
        mean, std = float(sims.mean()), float(sims.std())
        for f, s in zip(marked, sims):
            if s < min(OUTLIER_MAX, mean - 2 * std):
                db.mark_uncertain(con, f, f"user:{lid}",
                                  f"ти позначив «{name}», але файл не схожий на решту з цією міткою", float(s), about=lid)
                stats["outliers"] += 1
            else:
                db.clear_uncertain(con, f, f"user:{lid}")
        # схожі, але не позначені
        floor = max(SUGGEST_MIN, float(sims.min()))
        ids = list(vecs)
        allm = np.stack([vecs[f] for f in ids])
        s_all = allm @ c
        order = s_all.argsort()[::-1]
        fresh = set()
        for i in order:
            if float(s_all[i]) < floor or len(fresh) >= SUGGEST_LIMIT:
                break
            f = ids[i]
            if f in yes or f in no:
                continue
            fresh.add(f)
            db.assign(con, f, lid, "model", model=MODEL, confidence=round(float(s_all[i]), 3))
            db.mark_uncertain(con, f, f"suggest:{lid}", f"можливо, теж «{name}» — дуже схожий на позначені",
                              float(s_all[i]), about=lid)
        stats["suggested"] += len(fresh)
        for (f,) in con.execute("SELECT file_id FROM file_labels WHERE label_id=? AND source='model' AND model=?",
                                (lid, MODEL)).fetchall():
            if f not in fresh:
                db.unassign(con, f, lid, "model", MODEL)
                db.clear_uncertain(con, f, f"suggest:{lid}")
    # пропозиції для міток, де вже нема ручних позначок — прибрати
    for (f, lid) in con.execute("""SELECT file_id, label_id FROM file_labels WHERE source='model' AND model=?
                                   AND label_id NOT IN (SELECT label_id FROM file_labels WHERE source='user' AND sign=1
                                   GROUP BY label_id HAVING COUNT(*) >= ?)""", (MODEL, MIN_MARKED)).fetchall():
        db.unassign(con, f, lid, "model", MODEL)
        db.clear_uncertain(con, f, f"suggest:{lid}")
    con.commit()
    return stats
