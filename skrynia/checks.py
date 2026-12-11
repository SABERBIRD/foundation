"""Твої мітки: перевірка й поширення. Людина теж помиляється: «точно так» — найвища вага,
але не 100%. Система нічого не перезаписує й не питає — лише ставить «Невпевнено» з причиною:

- файл позначено міткою, але він зовсім не схожий на решту (зайвий випадково) — за CLIP;
- файл не позначено, але він, найімовірніше, теж сюди — мітка пропонується автоматично
  («можливо, теж …»), рішення — за користувачем одним натиском:
    * за подією: у тій самій зйомці більшість уже позначено (так новий архів чату з фотографом
      підтягнеться до мітки «WAR»: його фото потраплять у ті самі події);
    * за виглядом (CLIP): дуже схожий на позначені (та сама сумка, сфотографована завтра).
- Мітка може мати **період** (з … по …): поза ним вона сама не поширюється — «WAR» закінчився.

Довіра росте з твоїми рішеннями. Кожне «належить / ні» на пропозиції рахується (labels.extra.learn).
Коли мітку вже позначено на ≥ TRUST_MARKED файлах, ти розглянув ≥ TRUST_DECISIONS пропозицій і
відхилив ≤ 10% — система ставить мітку сама, без «?» (звичайна авто-мітка). Варто відхилити кілька —
довіра падає, і нові знову йдуть з «?». Файли, дуже схожі на ті, що ти відхилив, не пропонуються зовсім.
"""

import json

from . import db

MODEL = "suggest"
MIN_MARKED = 4          # для перевірки за виглядом: з меншою кількістю «середнє» ще нічого не каже
OUTLIER_MAX = 0.70      # нижче цього (і нижче середнього − 2σ) — «не схожий на решту»
SUGGEST_MIN = 0.85      # вище цього (і не нижче найменш схожого позначеного) — «можливо, теж»
SUGGEST_LIMIT = 60
EVENT_SHARE = 0.5       # частка позначених файлів у події, з якої пропонуємо решту
TRUST_MARKED = 8        # довіра: стільки твоїх позначок …
TRUST_DECISIONS = 5     # … стільки розглянутих пропозицій …
TRUST_NO_SHARE = 0.10   # … і відхилено не більше цієї частки
NEGATIVE_SIM = 0.92     # дуже схожий на відхилений тобою — не пропонувати
SPREAD_SHARE = 0.8      # у зйомці мітка вже на ≥ 80% файлів …
SPREAD_SIM = 0.85       # … і решта виглядає так само (CLIP) — мітка ставиться сама, без питання
SPREAD = "spread"


def _in_period(taken, period) -> bool:
    if not period or not taken:
        return True
    lo, hi = period.get("from"), period.get("to")
    d = taken[:10]
    return (not lo or d >= lo) and (not hi or d <= hi)


def user_marks(con) -> dict:
    try:
        import numpy as np
        from . import clip
        vecs = clip.vectors(con)
    except Exception:
        np, vecs = None, {}
    # пропозиції попереднього формату
    con.execute("DELETE FROM legacy_file_labels WHERE source='model' AND model='clip-suggest'")
    taken = {r[0]: r[1] for r in con.execute("SELECT id, taken_at FROM files")}
    events = {}
    for r in con.execute("""SELECT fl.label_id, fl.file_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                            WHERE l.type='event' AND l.parent_id=0 AND fl.sign=1 AND fl.source<>'user'"""):
        events.setdefault(r[0], set()).add(r[1])
    stats = {"labels": 0, "outliers": 0, "suggested": 0}
    labels = con.execute("""SELECT fl.label_id, l.name, l.extra FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                            WHERE fl.source='user' AND fl.sign=1 AND l.type NOT IN ('space','event')
                            GROUP BY fl.label_id""").fetchall()
    active = set()
    for lab in labels:
        lid, name = lab["label_id"], lab["name"]
        lex = json.loads(lab["extra"] or "{}")
        period = lex.get("period")
        learn = lex.get("learn", {})
        decided = learn.get("так", 0) + learn.get("ні", 0)
        yes = {r[0] for r in con.execute(
            "SELECT file_id FROM legacy_file_labels WHERE label_id=? AND source='user' AND sign=1", (lid,))}
        no = {r[0] for r in con.execute(
            "SELECT file_id FROM legacy_file_labels WHERE label_id=? AND source='user' AND sign=-1", (lid,))}
        stats["labels"] += 1
        active.add(lid)
        trusted = (len(yes) >= TRUST_MARKED and decided >= TRUST_DECISIONS
                   and learn.get("ні", 0) <= TRUST_NO_SHARE * decided)
        negatives = [vecs[f] for f in no if f in vecs]
        fresh = {}                                    # File → (confidence, reason, evidence).

        # 1) за подією: більшість зйомки вже з цією міткою → решта зйомки, мабуть, теж.
        # Майже вся зйомка (≥ 80%) і решта на вигляд така сама → мітка ставиться сама (з «Повернути» в журналі);
        # інакше — пропозиція з «?».
        spread = []
        already = {r[0] for r in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND model=?", (lid, SPREAD))}
        for members in events.values():
            marked = members & yes
            if len(marked) >= 2 and len(marked) >= EVENT_SHARE * len(members):
                c_ev = None
                if np is not None and len(marked) >= SPREAD_SHARE * len(members):
                    mv = [vecs[f] for f in marked if f in vecs]
                    if len(mv) >= 2:
                        c_ev = np.stack(mv).mean(axis=0)
                        c_ev /= np.linalg.norm(c_ev)
                        floor_ev = max(SPREAD_SIM, min(float(v @ c_ev) for v in mv) - 0.02)
                for f in members - yes - no:
                    if not _in_period(taken.get(f), period) or f in already:
                        continue
                    if c_ev is not None and f in vecs and float(vecs[f] @ c_ev) >= floor_ev:
                        spread.append(f)
                        continue
                    fresh[f] = (0.7, f"можливо, теж «{name}» — та сама зйомка, більшість її файлів уже з цією міткою",
                                {"graph": "event", "marked": len(marked), "members": len(members)})
        if spread:
            for f in spread:
                db.assign(con, f, lid, "model", model=SPREAD, confidence=0.85)
                fresh.pop(f, None)
            db.log(con, "spread", "label", lid, {"name": name, "files": spread,
                                                  "чому": "та сама зйомка, майже всі її файли вже з міткою, і ці виглядають так само"})
            stats["spread"] = stats.get("spread", 0) + len(spread)

        # 2) за виглядом (CLIP)
        marked = [f for f in yes if f in vecs]
        if np is not None and len(marked) >= MIN_MARKED:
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
            floor = max(SUGGEST_MIN, float(sims.min()))
            ids = list(vecs)
            s_all = np.stack([vecs[f] for f in ids]) @ c
            n = 0
            for i in s_all.argsort()[::-1]:
                if float(s_all[i]) < floor or n >= SUGGEST_LIMIT:
                    break
                f = ids[i]
                if f in yes or f in no or f in already or f in spread or not _in_period(taken.get(f), period):
                    continue
                if negatives and max(float(vecs[f] @ v) for v in negatives) >= NEGATIVE_SIM:
                    continue                  # схожий на те, що ти вже відхилив
                n += 1
                if f not in fresh or fresh[f][0] < float(s_all[i]):
                    fresh[f] = (round(float(s_all[i]), 3), f"можливо, теж «{name}» — дуже схожий на позначені",
                                {"graph": "CLIP", "similarity": float(s_all[i]), "marked": len(marked)})

        for f, (conf, why, evidence) in list(fresh.items())[:500]:
            db.assign(con, f, lid, "model", model=MODEL, confidence=conf, value=evidence)
            if trusted:
                db.clear_uncertain(con, f, f"suggest:{lid}")      # довіра є — ставить сама
                stats["auto"] = stats.get("auto", 0) + 1
            else:
                db.mark_uncertain(con, f, f"suggest:{lid}", why, conf, about=lid)
        stats["suggested"] += len(fresh)
        for (f,) in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND source='model' AND model=?",
                                (lid, MODEL)).fetchall():
            if f not in fresh:
                db.unassign(con, f, lid, "model", MODEL)
                db.clear_uncertain(con, f, f"suggest:{lid}")
    # пропозиції для міток, де вже нема твоїх позначок, — прибрати
    for (f, lid) in con.execute("SELECT file_id, label_id FROM legacy_file_labels WHERE source='model' AND model=?",
                                (MODEL,)).fetchall():
        if lid not in active:
            db.unassign(con, f, lid, "model", MODEL)
            db.clear_uncertain(con, f, f"suggest:{lid}")
    con.commit()
    return stats
