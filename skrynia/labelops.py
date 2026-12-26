"""Explicit operations on labels and candidate pairs for human review."""

import json
import re

from . import checks, db, label_schema, tree

SAME_FILES = 0.8
USER_TYPES = ("tag", "entity", "collection")


def norm(name: str) -> str:
    return " ".join(re.findall(r"[^\W_]+", name.lower()))


def combine(a: str, b: str) -> str:
    """Спільна назва: «Мій кіт» + «Вася» → «Мій кіт Вася»; «Енн/Вуді» + «Енн|Вуді» → «Енн/Вуді»;
    «Ювілей» + «Ювілей 50 років» → «Ювілей 50 років». Дату події (« · …») не беремо."""
    a, b = a.split(" · ")[0].strip(), b.split(" · ")[0].strip()
    na, nb = norm(a), norm(b)
    if na == nb or nb in na:
        return a
    if na in nb:
        return b
    have = set(na.split())
    extra = [w for w in re.findall(r"[^\s]+", b) if norm(w) and norm(w) not in have]
    return (a + " " + " ".join(extra)).strip()[:80]


def _is_mine(row) -> bool:
    if row["type"] in USER_TYPES:
        return True
    try:
        return bool(json.loads(row["extra"] or "{}").get("renamed"))
    except ValueError:
        return False


def _files(con, lid) -> set:
    return {r[0] for r in con.execute("SELECT file_id FROM applied_statements WHERE label_id=? AND sign=1", (lid,))}


def _dismiss(con, fids):
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    dismissed = json.loads(row[0]) if row else []
    dismissed.append(sorted(fids))
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('dismissed_events', ?)", (db.dumps(dismissed[-500:]),))
    label_schema.sync_meta(con, "dismissed_events")


def _undismiss(con, fids: set):
    row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
    if row:
        kept = [d for d in json.loads(row[0]) if len(set(d) & fids) < 0.5 * max(1, len(set(d)))]
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('dismissed_events', ?)", (db.dumps(kept),))
        label_schema.sync_meta(con, "dismissed_events")


def _move(con, src_id, tgt_id) -> list[str]:
    """Move memberships without upgrading their attribution."""
    fids = sorted(_files(con, src_id))
    statements = {r["file_id"]: r for r in con.execute(
        """SELECT file_id,sign,confidence,statement_source,attribution FROM applied_statements
           WHERE label_id=? AND source='user' AND model=''""",
        (src_id,))}
    verified_targets = {r[0] for r in con.execute(
        "SELECT file_id FROM trusted_label_statements WHERE label_id=?", (tgt_id,))}
    weight = checks.statement_weight(con, tgt_id)
    for fid in sorted(set(fids) | statements.keys()):
        if fid in verified_targets:
            continue
        prior = statements.get(fid)
        db.assign(con, fid, tgt_id, "user", sign=prior["sign"] if prior else 1,
                  confidence=prior["confidence"] if prior else weight,
                  statement_source=(prior["statement_source"] or "set") if prior else "set",
                  attribution=prior["attribution"] if prior else "archive")
    return fids


def _drop(con, lid):
    """Видалити мітку (і під-події, і сумніви щодо неї)."""
    unsure = db.label_id(con, "service", db.UNCERTAIN)
    ids = [lid] + [r[0] for r in con.execute("SELECT id FROM label_details WHERE parent_id=? AND type='event'", (lid,))]
    for i in ids:
        con.execute("DELETE FROM label_statements WHERE label_id=?", (i,))
        con.execute("DELETE FROM label_statements WHERE label_id=? AND json_extract(value,'$.мітка')=?", (unsure, i))
        con.execute("DELETE FROM label_details WHERE id=?", (i,))


def _free(con, type_, name, lid):
    base_, k = name, 2
    while con.execute("SELECT 1 FROM label_details WHERE type=? AND parent_id=0 AND name=? AND id<>?",
                      (type_, name, lid)).fetchone():
        name, k = f"{base_} ({k})", k + 1
    return name


def _set_name(con, lid, name, type_):
    ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (lid,)).fetchone()[0])
    ex["renamed"] = True
    ex.pop("aliases", None)
    con.execute("UPDATE label_details SET name=?, extra=? WHERE id=?", (_free(con, type_, name, lid), db.dumps(ex), lid))


def merge(con, src_id: str, tgt_id: str, name: str | None = None) -> tuple[str, list[str]]:
    """Злити дві мітки в одну зі спільною назвою. Повертає (id, файли).
    Якщо одна з них — подія, результат — подія (її зйомка, «Поруч», під-події лишаються).
    Ознака (папка) не видаляється — це зчитане з файлу; її файли отримують мітку."""
    src = con.execute("SELECT * FROM label_details WHERE id=?", (src_id,)).fetchone()
    tgt = con.execute("SELECT * FROM label_details WHERE id=?", (tgt_id,)).fetchone()
    if not src or not tgt or src_id == tgt_id:
        return tgt_id, []
    if src["type"] == "facet":                          # папка → лише файли
        fids = _move(con, src_id, tgt_id)
        db.log(con, "merge", "label", tgt_id, {"from": src["name"], "files": len(fids)})
        db.enqueue(con, "recheck", "", tgt_id, priority=90)
        return tgt_id, fids
    is_ev = lambda r: r["type"] == "event" and r["parent_id"] == 0  # noqa: E731
    keep, gone = (src, tgt) if is_ev(src) and not is_ev(tgt) else (tgt, src)
    if name:
        new_name = name
    elif _is_mine(keep) and _is_mine(gone):
        new_name = combine(keep["name"], gone["name"])        # обидві твої — спільна назва
    else:
        new_name = (keep if _is_mine(keep) else gone)["name"].split(" · ")[0]   # твоя назва важливіша за автоматичну
    fids = _move(con, gone["id"], keep["id"])
    if is_ev(gone):
        _dismiss(con, _files(con, gone["id"]) or set(fids))      # набір цієї події більше не збирається окремо
    lex = json.loads(keep["extra"] or "{}")
    gex = json.loads(gone["extra"] or "{}")
    learn = lex.setdefault("learn", {})
    for k, v in gex.get("learn", {}).items():
        learn[k] = learn.get(k, 0) + v
    con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(lex), keep["id"]))
    con.execute("""INSERT OR IGNORE INTO label_aliases SELECT ?,user_id,alias,folded,name_key
                   FROM label_aliases WHERE label_id=?""", (keep["id"], gone["id"]))
    _drop(con, gone["id"])
    _set_name(con, keep["id"], new_name, keep["type"])
    db.log(con, "merge", "label", keep["id"], {"from": [src["name"], tgt["name"]], "name": new_name, "files": len(fids)})
    db.enqueue(con, "recheck", "", keep["id"], priority=90)
    return keep["id"], fids


def to_event(con, tag_id: str) -> str | None:
    """Мітка → подія з цією назвою. Відхилені раніше набори для цих файлів забуваються."""
    tag = con.execute("SELECT * FROM label_details WHERE id=?", (tag_id,)).fetchone()
    if not tag or tag["type"] not in USER_TYPES:
        return None
    fs = _files(con, tag_id)
    _undismiss(con, fs)
    extra = json.loads(tag["extra"])
    extra.update(renamed=True, made_by="user", kind="подія")
    con.execute("UPDATE label_details SET type='event',name=?,extra=? WHERE id=?",
                (_free(con, "event", tag["name"], tag_id), db.dumps(extra), tag_id))
    db.log(con, "to-event", "label", tag_id, {"from": tag["name"], "files": len(fs)})
    db.enqueue(con, "regroup", "", 0, priority=40)
    return tag_id


def to_tag(con, ev_id: str) -> str | None:
    """Stop treating a label as an outing while preserving its identity and statements."""
    ev = con.execute("SELECT * FROM label_details WHERE id=?", (ev_id,)).fetchone()
    if not ev or ev["type"] != "event" or ev["parent_id"] != 0:
        return None
    name = ev["name"].split(" · ")[0] if not _is_mine(ev) else ev["name"]
    fids = _files(con, ev_id)
    _dismiss(con, fids)
    con.execute("DELETE FROM file_labels WHERE rowid IN "
                "(SELECT statement_row FROM event_candidates WHERE label_id=?)", (ev_id,))
    extra = json.loads(ev["extra"])
    if extra.get("kind") == "подія":
        extra.pop("kind")
    extra["made_by"] = "user"
    con.execute("UPDATE label_details SET type='tag',name=?,extra=? WHERE id=?",
                (_free(con, "tag", name, ev_id), db.dumps(extra), ev_id))
    # Keep child labels and their statements. They remain linked to the converted label.
    db.log(con, "to-tag", "label", ev_id, {"from": ev["name"], "files": len(fids)})
    db.enqueue(con, "recheck", "", ev_id, priority=90)
    return ev_id


# ---------------------------------------------------------------- вид мітки

# Що це за мітка — змінюється будь-коли («Куб»: геометрія → бренд → мем → подія). Подія — особливий вид:
# має часові рамки й «Поруч» за зйомкою. Решта — підпис групи на картці файлу.
KINDS = ["мітка", "подія", "людина", "тварина", "виріб", "бренд", "місце", "проєкт", "документ"]
KIND_GROUP = {"людина": "Люди", "тварина": "Тварини", "виріб": "Вироби", "бренд": "Бренди", "місце": "Місця",
              "проєкт": "Проєкти", "документ": "Документи"}


def group_of(kind: str | None) -> str:
    if not kind or kind == "мітка":
        return "Мітки"
    return KIND_GROUP.get(kind, kind[:1].upper() + kind[1:])


def period_from_files(con, lid) -> dict | None:
    """Приблизні часові рамки з дат файлів мітки (спершу надійні дати; немає — будь-які)."""
    rows = con.execute("""SELECT f.taken_at, f.date_source FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                          WHERE fl.label_id=? AND fl.sign=1 AND f.taken_at IS NOT NULL""", (lid,)).fetchall()
    good = [r[0] for r in rows if r[1] in ("exif", "video", "filename", "email", "document")] or [r[0] for r in rows]
    if not good:
        return None
    return {"from": min(good)[:10], "to": max(good)[:10], "auto": True}


def set_kind(con, lid: str, kind: str) -> str | None:
    """Змінити вид мітки. → подія: мітка стає подією з рамками з дат своїх файлів.
    Подія → інший вид: стає звичайною міткою цього виду. Повертає id (може змінитись)."""
    kind = (kind or "мітка").strip().lower()[:30] or "мітка"
    lab = con.execute("SELECT * FROM label_details WHERE id=?", (lid,)).fetchone()
    if not lab:
        return None
    is_event = lab["type"] == "event" and lab["parent_id"] == 0
    if kind == "подія" and not is_event:
        if lab["type"] not in USER_TYPES:
            return lid
        lid = to_event(con, lid)
    elif kind != "подія" and is_event:
        lid = to_tag(con, lid)
    ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (lid,)).fetchone()[0])
    ex["kind"] = kind
    if kind not in tree.KIND_BRANCH:
        label_schema.ensure_slice(con, label_schema.slice_name("tag", kind, None),
                                  label_schema.ensure_slice(con, tree.NEUTRAL))
    if kind == "подія":
        per = period_from_files(con, lid)
        if per and not (ex.get("period") and not ex["period"].get("auto")):
            ex["period"] = per                       # приблизні рамки; твої власні не чіпаються
            ex.setdefault("start", per["from"] + "T00:00:00")
            ex.setdefault("end", per["to"] + "T23:59:59")
    con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), lid))
    db.log(con, "kind", "label", lid, {"kind": kind})
    return lid


def similar_pairs(con, limit: int = 30) -> list[tuple]:
    """Пари міток (твоїх і подій) майже на тих самих файлах: [(src_row, tgt_row, частка)]."""
    dist = _distinct(con)
    rows = con.execute("""SELECT l.* FROM label_details l WHERE l.type IN ('tag','entity','collection','event')
                          AND l.parent_id=0""").fetchall()
    byid = {r["id"]: r for r in rows}
    files = {}
    for lid, fid in con.execute("""SELECT fl.label_id, fl.file_id FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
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
                if not (_is_mine(ra) or _is_mine(rb)):
                    continue
                if frozenset((a, b)) in dist or part_of(ra) == b or part_of(rb) == a:
                    continue
                share = len(sa & sb) / len(sa | sb)
                if share >= SAME_FILES:
                    out.append((ra, rb, share))
    out.sort(key=lambda x: -x[2])
    return out[:limit]


# ---------------------------------------------------------------- зайві мітки (2026-12-08)
# Система сама переглядає свої й твої мітки після змін і зупиняється, коли міняти нічого:
#   - мітки на ТОЧНО тих самих файлах (≥ 3) — зливаються самі; у журналі — «Повернути» (розділити знову);
#   - майже ті самі файли — питання на «Невпевнено»: «Об'єднати» / «Це різні» (запам'ятовується);
#   - мітка цілком усередині іншої й помітно менша («Вуді» ⊂ «Сумки») — питання «це частина?»;
#     так → «Сумки › Вуді», і нова «Вуді» на файлі сама ставить «Сумки».
PART_MAX = 0.7          # частина — не більше 70% файлів цілого
MIN_FILES = 3


def _distinct(con) -> set:
    row = con.execute("SELECT value FROM meta WHERE key='labels_distinct'").fetchone()
    return {frozenset(p) for p in json.loads(row[0])} if row else set()


def mark_distinct(con, a: str, b: str) -> None:
    row = con.execute("SELECT value FROM meta WHERE key='labels_distinct'").fetchone()
    pairs = json.loads(row[0]) if row else []
    pairs.append(sorted((a, b)))
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('labels_distinct', ?)", (db.dumps(pairs[-2000:]),))
    label_schema.sync_meta(con, "labels_distinct")
    db.log(con, "distinct", "label", a, {"з": b}, user_id=1)


def _user_sets(con) -> dict:
    rows = {r["id"]: r for r in con.execute(
        f"SELECT * FROM label_details WHERE type IN ({','.join('?' * len(USER_TYPES))})", USER_TYPES)}
    sets = {}
    for lid, fid in con.execute(f"""SELECT fl.label_id, fl.file_id FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                                   JOIN files f ON f.id=fl.file_id WHERE fl.sign=1 AND f.trashed_at IS NULL
                                   AND (fl.source='user' OR fl.model='spread')
                                   AND l.type IN ({','.join('?' * len(USER_TYPES))})""", USER_TYPES):
        sets.setdefault(lid, set()).add(fid)
    # мітка проєкту (з імпорту) — не твоя мітка, її не зливаємо й не робимо частиною
    return {lid: (rows[lid], s) for lid, s in sets.items() if lid in rows and len(s) >= MIN_FILES
            and "project_root" not in (rows[lid]["extra"] or "")}


def part_of(row) -> str | None:
    try:
        return json.loads(row["extra"] or "{}").get("part_of")
    except ValueError:
        return None


def part_pairs(con, limit: int = 30) -> list[tuple]:
    """(частина, ціле): мітка цілком усередині іншої й не більше 70% її файлів."""
    sets, dist = _user_sets(con), _distinct(con)
    out = []
    for a, (ra, sa) in sets.items():
        if part_of(ra):
            continue
        for b, (rb, sb) in sets.items():
            if a == b or frozenset((a, b)) in dist or part_of(rb) == a:
                continue
            if sa <= sb and len(sa) <= PART_MAX * len(sb) and _could_be_part(ra, rb):
                out.append((ra, rb, len(sa), len(sb)))
    out.sort(key=lambda x: -x[2])
    return out[:limit]


NOT_PART = {"людина", "тварина", "бренд", "місце", "подія"}


def _kind(row) -> str:
    try:
        return json.loads(row["extra"] or "{}").get("kind") or "мітка"
    except ValueError:
        return "мітка"


def _could_be_part(child, parent) -> bool:
    """«Вуді» може бути різновидом «Сумки», а «Андрій» — ні: людина, тварина, бренд, місце не бувають
    «частиною» іншої мітки; і вид має збігатися (або бути невідомим в обох)."""
    kc, kp = _kind(child), _kind(parent)
    return kc not in NOT_PART and kp not in NOT_PART and (kc == kp or "мітка" in (kc, kp))


def set_part(con, child: str, parent: str) -> None:
    ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (child,)).fetchone()[0] or "{}")
    ex["part_of"] = parent
    con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), child))
    db.log(con, "part-of", "label", child, {"ціле": parent}, user_id=1)
    db.enqueue(con, "recheck", "", child, priority=90)


def unmerge(con, keep: str, data: dict) -> None:
    """«Повернути» автоматичне злиття: знову дві мітки на тих самих файлах; більше не зливати."""
    src = data["src"]
    new = db.label_id(con, src["type"], _free(con, src["type"], src["name"], 0), extra=json.loads(src["extra"] or "{}"))
    weight = checks.statement_weight(con, new)
    for fid in data["files"]:
        db.assign(con, fid, new, "user", confidence=weight)
        con.execute("UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'", (fid, new))
    if con.execute("SELECT 1 FROM label_details WHERE id=?", (keep,)).fetchone():
        con.execute("UPDATE label_details SET name=? WHERE id=?", (_free(con, "tag", data["tgt_name"], keep), keep))
        mark_distinct(con, keep, new)
