"""Операції з мітками: об'єднання, «подія чи мітка», однакові назви.

Принципи (від користувача):
- Злили дві мітки — лишається ОДНА, зі спільною назвою з обох («Вася» + «Мій кіт» → «Мій кіт Вася»),
  старі видаляються. Жодних прихованих псевдонімів, що копичаться: знайти можна пошуком за будь-яким
  словом назви («кіт», «Вася», «мій»).
- Подія чи мітка — система вирішує сама (файли з однієї зйомки/кількох днів → подія; розкидані
  за роками → мітка), а користувач може перемкнути одним натиском.
- Однакові назви з точністю до розділових знаків і регістру — одне й те саме, зливаються самі.
"""

import json
import re
from datetime import datetime

from . import db, label_schema, tree

SAME_FILES = 0.8
USER_TYPES = ("tag", "entity", "collection")
EVENT_DAYS = 3          # файли мітки вкладаються в стільки днів (надійні дати) — це, найімовірніше, подія


def norm(name: str) -> str:
    return " ".join(re.findall(r"[^\W_]+", name.lower()))


def base(name: str) -> str:
    """Назва без дати після « · »: «Ювілей 50 років · 10 серпня 2020» → «ювілей 50 років»."""
    return norm(name.split(" · ")[0])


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
    return {r[0] for r in con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1", (lid,))}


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
        """SELECT file_id,sign,confidence,statement_source,attribution FROM legacy_file_labels
           WHERE label_id=? AND source='user' AND model=''""",
        (src_id,))}
    verified_targets = {r[0] for r in con.execute(
        "SELECT file_id FROM trusted_label_statements WHERE legacy_id=?", (tgt_id,))}
    for fid in sorted(set(fids) | statements.keys()):
        if fid in verified_targets:
            continue
        prior = statements.get(fid)
        db.assign(con, fid, tgt_id, "user", sign=prior["sign"] if prior else 1,
                  confidence=prior["confidence"] if prior else 0.9,
                  statement_source=(prior["statement_source"] or "set") if prior else "set",
                  attribution=prior["attribution"] if prior else "archive")
    return fids


def _drop(con, lid):
    """Видалити мітку (і під-події, і сумніви щодо неї)."""
    unsure = db.label_id(con, "service", db.UNCERTAIN)
    ids = [lid] + [r[0] for r in con.execute("SELECT id FROM legacy_labels WHERE parent_id=? AND type='event'", (lid,))]
    for i in ids:
        con.execute("DELETE FROM legacy_file_labels WHERE label_id=?", (i,))
        con.execute("DELETE FROM legacy_file_labels WHERE label_id=? AND json_extract(value,'$.мітка')=?", (unsure, i))
        con.execute("DELETE FROM legacy_labels WHERE id=?", (i,))


def _free(con, type_, name, lid):
    base_, k = name, 2
    while con.execute("SELECT 1 FROM legacy_labels WHERE type=? AND parent_id=0 AND name=? AND id<>?",
                      (type_, name, lid)).fetchone():
        name, k = f"{base_} ({k})", k + 1
    return name


def _set_name(con, lid, name, type_):
    ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0])
    ex["renamed"] = True
    ex.pop("aliases", None)
    con.execute("UPDATE legacy_labels SET name=?, extra=? WHERE id=?", (_free(con, type_, name, lid), db.dumps(ex), lid))


def merge(con, src_id: int, tgt_id: int, name: str | None = None) -> tuple[int, list[str]]:
    """Злити дві мітки в одну зі спільною назвою. Повертає (id, файли).
    Якщо одна з них — подія, результат — подія (її зйомка, «Поруч», під-події лишаються).
    Ознака (папка) не видаляється — це зчитане з файлу; її файли отримують мітку."""
    src = con.execute("SELECT * FROM legacy_labels WHERE id=?", (src_id,)).fetchone()
    tgt = con.execute("SELECT * FROM legacy_labels WHERE id=?", (tgt_id,)).fetchone()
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
    con.execute("UPDATE legacy_labels SET extra=? WHERE id=?", (db.dumps(lex), keep["id"]))
    _drop(con, gone["id"])
    _set_name(con, keep["id"], new_name, keep["type"])
    db.log(con, "merge", "label", keep["id"], {"from": [src["name"], tgt["name"]], "name": new_name, "files": len(fids)})
    db.enqueue(con, "recheck", "", keep["id"], priority=90)
    return keep["id"], fids


def to_event(con, tag_id: int) -> int | None:
    """Мітка → подія з цією назвою. Відхилені раніше набори для цих файлів забуваються."""
    tag = con.execute("SELECT * FROM legacy_labels WHERE id=?", (tag_id,)).fetchone()
    if not tag or tag["type"] not in USER_TYPES:
        return None
    fs = _files(con, tag_id)
    _undismiss(con, fs)
    extra = json.loads(tag["extra"])
    extra.update(renamed=True, made_by="user", kind="подія")
    con.execute("UPDATE legacy_labels SET type='event',name=?,extra=? WHERE id=?",
                (_free(con, "event", tag["name"], tag_id), db.dumps(extra), tag_id))
    db.log(con, "to-event", "label", tag_id, {"from": tag["name"], "files": len(fs)})
    db.enqueue(con, "regroup", "", 0, priority=40)
    return tag_id


def to_tag(con, ev_id: int) -> int | None:
    """Stop treating a label as an outing while preserving its identity and statements."""
    ev = con.execute("SELECT * FROM legacy_labels WHERE id=?", (ev_id,)).fetchone()
    if not ev or ev["type"] != "event" or ev["parent_id"] != 0:
        return None
    name = ev["name"].split(" · ")[0] if not _is_mine(ev) else ev["name"]
    fids = _files(con, ev_id)
    _dismiss(con, fids)
    extra = json.loads(ev["extra"])
    if extra.get("kind") == "подія":
        extra.pop("kind")
    extra["made_by"] = "user"
    con.execute("UPDATE legacy_labels SET type='tag',name=?,extra=? WHERE id=?",
                (_free(con, "tag", name, ev_id), db.dumps(extra), ev_id))
    # Keep child labels and their statements. They remain linked to the converted label.
    db.log(con, "to-tag", "label", ev_id, {"from": ev["name"], "files": len(fids)})
    db.enqueue(con, "recheck", "", ev_id, priority=90)
    return ev_id


EVENT_WORDS = re.compile(
    r"ювіле|весіл|свят|день народж|др\b|випускн|новий рік|різдв|пасх|поїздк|подорож|відпустк|фотосес|зйомк|"
    r"концерт|вечірк|корпоратив|похід|відпочин|хрестин|вінчан|змаган|турнір|виставк|ярмар|фестивал|прогулянк")


def _folder_named(con, fids: set, name: str) -> bool:
    """Більшість файлів лежала в папці з такою самою назвою."""
    key = base(name)
    q = ",".join("?" * len(fids))
    hit = sum(1 for (rel,) in con.execute(f"SELECT rel FROM origins WHERE file_id IN ({q})", list(fids))
              if any(base(p) == key for p in rel.split("/")[:-1]))
    return hit >= 0.6 * len(fids)


def looks_like_event(con, fids: set) -> bool:
    """Файли з надійними датами вкладаються в EVENT_DAYS днів → це, найімовірніше, подія."""
    if len(fids) < 2:
        return False
    q = ",".join("?" * len(fids))
    ts = [datetime.fromisoformat(r[0]) for r in con.execute(
        f"""SELECT taken_at FROM files WHERE id IN ({q}) AND taken_at IS NOT NULL
            AND date_source IN ('exif','video','filename','email')""", list(fids))]
    if len(ts) < max(2, 0.6 * len(fids)):
        return False
    return (max(ts) - min(ts)).days <= EVENT_DAYS


def auto_tidy(con) -> int:
    """Само собою після кожної дії й розбору:
    1) однакові назви (без розділових знаків, регістру й дати) — одна мітка;
    2) твоя мітка, що за датами — одна зйомка, і збігається з подією → подія з твоєю назвою;
    3) папка з тією ж назвою («Ювілей+50+років») → її файли автоматично отримують мітку."""
    changed = 0
    rows = con.execute(f"""SELECT l.* FROM legacy_labels l WHERE l.type IN ({",".join("?" * len(USER_TYPES))})
                           OR (l.type='event' AND l.parent_id=0 AND l.id IN
                               (SELECT label_id FROM legacy_file_labels WHERE sign=1))""", USER_TYPES).fetchall()
    groups = {}
    for r in rows:
        if r["type"] == "event" and not _is_mine(r):
            continue          # an event named by the system after its folder («Таня · 1 травня 2021») is not a
            #                   label of the same name: the user's «Таня» vanished into it (user, 2026-12-08)
        if base(r["name"]) and "project_root" not in (r["extra"] or ""):
            groups.setdefault(base(r["name"]), []).append(r)
    for same in groups.values():
        mine = [r for r in same if _is_mine(r)]
        if len(mine) < 2 and not (mine and any(r["type"] == "event" for r in same)):
            continue
        # лишити подію, якщо є; інакше — мітку на більшій кількості файлів
        same.sort(key=lambda r: (r["type"] != "event", -len(_files(con, r["id"])), r["id"]))
        keep = same[0]
        for r in same[1:]:
            if r["type"] == "event" and not _is_mine(r) and not (_files(con, r["id"]) & _files(con, keep["id"])):
                continue                                   # чужа подія з випадково схожою назвою
            if keep["type"] == "event" and not _is_mine(keep) and not (_files(con, r["id"]) & _files(con, keep["id"])):
                continue
            keep_id, _ = merge(con, r["id"], keep["id"], name=(r if _is_mine(r) else keep)["name"].split(" · ")[0])
            keep = con.execute("SELECT * FROM legacy_labels WHERE id=?", (keep_id,)).fetchone()
            changed += 1
    # твоя мітка «на одну зйомку» з назвою як у події («Ювілей 50 років») → подія з твоєю назвою.
    # Мітка-людина («Тетяна») на всіх фото весілля подією не стає: потрібне ще й «подієве» слово в назві
    # або збіг з назвою папки цих файлів.
    for r in con.execute(f"SELECT * FROM legacy_labels WHERE type IN ({','.join('?' * len(USER_TYPES))})", USER_TYPES).fetchall():
        fs = _files(con, r["id"])
        rx = json.loads(r["extra"] or "{}")
        if not fs or rx.get("made_by") == "user" or rx.get("project_root") or not looks_like_event(con, fs):
            continue                                   # a project label never turns into an event
        if not EVENT_WORDS.search(r["name"].lower()) and con.execute(
                "SELECT 1 FROM legacy_file_labels WHERE label_id=? AND source='user' AND sign=1 LIMIT 1", (r["id"],)).fetchone():
            continue          # put on files by the user and named like the folder only («Таня»): a person or a
            #                   thing more likely than the shoot — his label stays (user, 2026-12-08)
        if not (EVENT_WORDS.search(r["name"].lower()) or _folder_named(con, fs, r["name"])):
            continue
        best, inter = None, 0
        for e in con.execute("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=0"):
            k = len(_files(con, e[0]) & fs)
            if k > inter:
                best, inter = e[0], k
        if best and inter >= 0.8 * len(fs) and inter >= 0.6 * len(_files(con, best)):
            merge(con, r["id"], best, name=r["name"])
            changed += 1
    # папки з тією самою назвою
    keepers = {base(r["name"]): r["id"] for r in con.execute(
        f"""SELECT * FROM legacy_labels WHERE type IN ({",".join("?" * len(USER_TYPES))})
            OR (type='event' AND parent_id=0 AND json_extract(extra,'$.renamed')
                AND id IN (SELECT label_id FROM legacy_file_labels WHERE sign=1))""", USER_TYPES)}
    for f in con.execute("SELECT l.* FROM legacy_labels l JOIN legacy_labels p ON p.id=l.parent_id WHERE l.type='facet' AND p.name='Папка'"):
        tgt = keepers.get(base(f["name"]))
        if not tgt:
            continue
        for fid in _files(con, f["id"]):
            if not con.execute("SELECT 1 FROM legacy_file_labels WHERE file_id=? AND label_id=?", (fid, tgt)).fetchone():
                db.assign(con, fid, tgt, "model", model="same-name", confidence=0.95)
    con.commit()
    return changed


auto_merge_same_names = auto_tidy           # стара назва функції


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
    rows = con.execute("""SELECT f.taken_at, f.date_source FROM legacy_file_labels fl JOIN files f ON f.id=fl.file_id
                          WHERE fl.label_id=? AND fl.sign=1 AND f.taken_at IS NOT NULL""", (lid,)).fetchall()
    good = [r[0] for r in rows if r[1] in ("exif", "video", "filename", "email", "document")] or [r[0] for r in rows]
    if not good:
        return None
    return {"from": min(good)[:10], "to": max(good)[:10], "auto": True}


def set_kind(con, lid: int, kind: str) -> int | None:
    """Змінити вид мітки. → подія: мітка стає подією з рамками з дат своїх файлів.
    Подія → інший вид: стає звичайною міткою цього виду. Повертає id (може змінитись)."""
    kind = (kind or "мітка").strip().lower()[:30] or "мітка"
    lab = con.execute("SELECT * FROM legacy_labels WHERE id=?", (lid,)).fetchone()
    if not lab:
        return None
    is_event = lab["type"] == "event" and lab["parent_id"] == 0
    if kind == "подія" and not is_event:
        if lab["type"] not in USER_TYPES:
            return lid
        lid = to_event(con, lid)
    elif kind != "подія" and is_event:
        lid = to_tag(con, lid)
    ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0])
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
    con.execute("UPDATE legacy_labels SET extra=? WHERE id=?", (db.dumps(ex), lid))
    db.log(con, "kind", "label", lid, {"kind": kind})
    return lid


def similar_pairs(con, limit: int = 30) -> list[tuple]:
    """Пари міток (твоїх і подій) майже на тих самих файлах: [(src_row, tgt_row, частка)]."""
    dist = _distinct(con)
    rows = con.execute("""SELECT l.* FROM legacy_labels l WHERE l.type IN ('tag','entity','collection','event')
                          AND l.parent_id=0""").fetchall()
    byid = {r["id"]: r for r in rows}
    files = {}
    for lid, fid in con.execute("""SELECT fl.label_id, fl.file_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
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


def mark_distinct(con, a: int, b: int) -> None:
    row = con.execute("SELECT value FROM meta WHERE key='labels_distinct'").fetchone()
    pairs = json.loads(row[0]) if row else []
    pairs.append(sorted((a, b)))
    con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('labels_distinct', ?)", (db.dumps(pairs[-2000:]),))
    label_schema.sync_meta(con, "labels_distinct")
    db.log(con, "distinct", "label", a, {"з": b}, user_id=1)


def _user_sets(con) -> dict:
    rows = {r["id"]: r for r in con.execute(
        f"SELECT * FROM legacy_labels WHERE type IN ({','.join('?' * len(USER_TYPES))})", USER_TYPES)}
    sets = {}
    for lid, fid in con.execute(f"""SELECT fl.label_id, fl.file_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                   JOIN files f ON f.id=fl.file_id WHERE fl.sign=1 AND f.trashed_at IS NULL
                                   AND (fl.source='user' OR fl.model='spread')
                                   AND l.type IN ({','.join('?' * len(USER_TYPES))})""", USER_TYPES):
        sets.setdefault(lid, set()).add(fid)
    # мітка проєкту (з імпорту) — не твоя мітка, її не зливаємо й не робимо частиною
    return {lid: (rows[lid], s) for lid, s in sets.items() if lid in rows and len(s) >= MIN_FILES
            and "project_root" not in (rows[lid]["extra"] or "")}


def part_of(row) -> int | None:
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


def set_part(con, child: int, parent: int) -> None:
    ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (child,)).fetchone()[0] or "{}")
    ex["part_of"] = parent
    con.execute("UPDATE legacy_labels SET extra=? WHERE id=?", (db.dumps(ex), child))
    db.log(con, "part-of", "label", child, {"ціле": parent}, user_id=1)
    db.enqueue(con, "recheck", "", child, priority=90)


def names_alike(a: str, b: str) -> bool:
    """Назви про одне: спільне слово (за першими 4 літерами) або майже той самий запис."""
    import difflib
    na, nb = base(a), base(b)
    if not na or not nb:
        return False
    stems = lambda n: {w[:4] for w in n.split() if len(w) >= 3}  # noqa: E731
    return bool(stems(na) & stems(nb)) or difflib.SequenceMatcher(None, na, nb).ratio() >= 0.75


def review(con) -> int:
    """Мітки на точно тих самих файлах — злити самі (з «Повернути» в журналі)."""
    sets, dist = _user_sets(con), _distinct(con)
    done, gone = 0, set()
    for a in sorted(sets):
        for b in sorted(sets):
            if a >= b or a in gone or b in gone or frozenset((a, b)) in dist:
                continue
            (ra, sa), (rb, sb) = sets[a], sets[b]
            if sa != sb or part_of(ra) == b or part_of(rb) == a or not names_alike(ra["name"], rb["name"]):
                continue          # різні назви на тих самих файлах («Андрій» і «Сумка Вуді») — лише питання
            before = {"src": {"name": ra["name"], "type": ra["type"], "extra": ra["extra"]},
                      "tgt_name": rb["name"], "files": sorted(sa)}
            keep, _ = merge(con, a, b)
            db.log(con, "merge-auto", "label", keep, {**before, "name": con.execute(
                "SELECT name FROM legacy_labels WHERE id=?", (keep,)).fetchone()[0],
                "чому": "мітки стояли на точно тих самих файлах"})
            gone.add(a if keep == b else b)
            done += 1
    con.commit()
    return done


def unmerge(con, keep: int, data: dict) -> None:
    """«Повернути» автоматичне злиття: знову дві мітки на тих самих файлах; більше не зливати."""
    src = data["src"]
    new = db.label_id(con, src["type"], _free(con, src["type"], src["name"], 0), extra=json.loads(src["extra"] or "{}"))
    for fid in data["files"]:
        db.assign(con, fid, new, "user", confidence=0.9)
        con.execute("UPDATE legacy_file_labels SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'", (fid, new))
    if con.execute("SELECT 1 FROM legacy_labels WHERE id=?", (keep,)).fetchone():
        con.execute("UPDATE legacy_labels SET name=? WHERE id=?", (_free(con, "tag", data["tgt_name"], keep), keep))
        mark_distinct(con, keep, new)
