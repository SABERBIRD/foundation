"""Модель зору (Ollama, qwen2.5vl): назви подій і описи фото — з КОНТЕКСТОМ архіву.

Модель бачить не лише один кадр, а й те, що архів уже знає: подію (назву, розмір, папки),
твої мітки на файлі й ті, що часто трапляються в цій зйомці (з кількістю файлів), камеру, дату,
описи сусідніх кадрів. Назви міток вона вставляє дослівно в [квадратних дужках] — потім вони
стають посиланнями: клік по [Андрій] відкриває всі фото з міткою «Андрій».

- Назва події: 3 кадри (початок, середина, кінець) + контекст → «Фотосесія чорного рюкзака».
  Твоє перейменування — головне: перейменовану подію модель не чіпає.
- Опис фото: кадр + контекст → 2–3 речення з посиланнями на мітки.
- Чутливі файли моделі не передаються.

Повільно (на GTX 1070 — 15–40 с на запит), тому лише у фоні сторінки, з найнижчим пріоритетом:
спершу назви подій, потім описи. Без Ollama модуль просто вимкнений.
    SKRYNIA_OLLAMA_HOST   (типово http://127.0.0.1:11434)
    SKRYNIA_VISION_MODEL  (типово qwen2.5vl:7b)
"""

import base64
import io
import json
import os
import re
import time
import urllib.request

from . import cpu, db, names

HOST = os.environ.get("SKRYNIA_OLLAMA_HOST", "http://127.0.0.1:11434").rstrip("/")
MODEL = os.environ.get("SKRYNIA_VISION_MODEL", "qwen2.5vl:7b")
# розмір кадру для моделі: кількість «токенів картинки» росте з площею — 768 замість 1024 ≈ удвічі менше роботи
SIDE = int(os.environ.get("SKRYNIA_VISION_SIDE", "768"))
VERSION = 1
_avail = {"t": 0.0, "ok": False}

SCHEMA = {"type": "object",
          "properties": {"title": {"type": "string"}, "description": {"type": "string"}},
          "required": ["title", "description"]}


def available() -> bool:
    """Ollama відповідає й модель є (перевірка раз на хвилину)."""
    if time.time() - _avail["t"] < 60:
        return _avail["ok"]
    ok = False
    try:
        with urllib.request.urlopen(HOST + "/api/tags", timeout=2) as r:
            tags = json.load(r)
        ok = any(m.get("name", "").split(":")[0] == MODEL.split(":")[0] for m in tags.get("models", []))
    except Exception:
        ok = False
    _avail.update(t=time.time(), ok=ok)
    return ok


def _img_b64(path, side=None) -> str:
    side = side or SIDE
    from PIL import Image, ImageOps
    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im).convert("RGB")
        im.thumbnail((side, side))
        buf = io.BytesIO()
        im.save(buf, "JPEG", quality=85)
    return base64.b64encode(buf.getvalue()).decode()


SYSTEM = ("Ти пишеш ВИКЛЮЧНО українською мовою — грамотно, без російських слів і без слів з інших мов "
          "(англійською лишай лише назви брендів і написи, як вони є на фото). Якщо не знаєш українського слова — "
          "опиши простіше, але українською.")
_RU = re.compile(r"[ыэъёЫЭЪЁ]")
_CJK = re.compile(r"[\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]")


def language_problem(text: str, keep=()) -> str:
    """Чи відповідь не українською: російські літери, ієрогліфи, забагато латиниці (мішанина)."""
    if _RU.search(text):
        return "російські літери"
    if _CJK.search(text):
        return "ієрогліфи"
    t = re.sub(r"\[[^\]]*\]", " ", text)                  # [мітки] можуть бути латиницею (WAR, byLEUS)
    for k in keep:
        t = t.replace(k, " ")
    words = re.findall(r"[A-Za-zА-Яа-яІіЇїЄєҐґ']{3,}", t)
    latin = [w for w in words if re.fullmatch(r"[A-Za-z']+", w)]
    if len(words) >= 6 and len(latin) / len(words) > 0.25:
        return "мішанина мов"
    return ""


def _chat_once(prompt: str, images: list[str], timeout=900) -> dict:
    body = {"model": MODEL, "stream": False, "format": SCHEMA, "keep_alive": "30m",
            "options": {"temperature": 0.2, "num_predict": 350, "repeat_penalty": 1.15, "num_thread": cpu.ollama_threads()},
            "messages": [{"role": "system", "content": SYSTEM},
                         {"role": "user", "content": prompt, "images": images}]}
    req = urllib.request.Request(HOST + "/api/chat", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        data = json.load(r)
    return json.loads(data["message"]["content"])


def _chat(prompt: str, images: list[str], timeout=900, keep=()) -> dict:
    """Запит до моделі; якщо відповідь не українською — ще одна спроба зі строгішою вимогою.
    Якщо й вона погана — результат позначається «мова», щоб його можна було переробити згодом."""
    res = _chat_once(prompt, images, timeout)
    bad = language_problem(res.get("title", "") + " " + res.get("description", ""), keep)
    if bad:
        res = _chat_once(prompt + f"\n\nУВАГА: попередня відповідь мала {bad}. Напиши ще раз ЛИШЕ українською.",
                         images, timeout)
        bad = language_problem(res.get("title", "") + " " + res.get("description", ""), keep)
        res["_lang"] = bad or "виправлено з другої спроби"
    return res


# ---------------------------------------------------------------- контекст

def _known_labels(con) -> dict:
    """Назва (і псевдоніми) → id для твоїх міток і подій: для посилань в описі."""
    out = {}
    for r in con.execute("""SELECT id,name FROM label_details WHERE type IN ('tag','entity','collection','event')
                            AND (level='shared' OR author IS NULL OR author=1)"""):
        out.setdefault(r["name"], r["id"])
    for alias,lid in con.execute("""SELECT a.alias,min(a.label_id) FROM label_aliases a JOIN labels l ON l.id=a.label_id
            WHERE a.user_id=1 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
            GROUP BY a.folded HAVING count(*)=1"""):
        out.setdefault(alias, lid)
    return out


def link(text: str, known: dict) -> str:
    """[Назва] → [Назва](/label/id), якщо така мітка є; інакше дужки прибираються."""
    def sub(m):
        name = m.group(1).strip()
        lid = known.get(name) or next((v for k, v in known.items() if k.lower() == name.lower()), None)
        return f"[{name}](/label/{lid})" if lid else name
    return re.sub(r"\[([^\[\]\(\)]{1,80})\](?!\()", sub, text)


def _user_labels(con, fids) -> list[tuple[str, int]]:
    """Твої мітки на цих файлах: [(назва, скільки з цих файлів)] — найчастіші першими."""
    if not fids:
        return []
    q = ",".join("?" * len(fids))
    rows = con.execute(f"""SELECT l.name, COUNT(DISTINCT fl.file_id) n, json_extract(l.extra,'$.kind') k
                           FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                           WHERE fl.file_id IN ({q}) AND fl.sign=1 AND l.type IN ('tag','entity','collection')
                           GROUP BY l.id ORDER BY n DESC LIMIT 12""", fids).fetchall()
    return [(r[0], r[1], r[2] if r[2] and r[2] != "мітка" else "") for r in rows]


def _fmt(n, k) -> str:
    """«[Андрій] (людина)» — вид мітки підказує моделі, що це."""
    return f"[{n}]" + (f" ({k})" if k else "")


def _folders(con, fids) -> list[str]:
    q = ",".join("?" * len(fids))
    cnt = {}
    for (rel,) in con.execute(f"SELECT rel FROM origins WHERE file_id IN ({q})", fids):
        for part in rel.split("/")[:-1]:
            if not names.is_generic_folder(part):
                cnt[part] = cnt.get(part, 0) + 1
    return [k for k, _ in sorted(cnt.items(), key=lambda x: -x[1])[:5]]


def _total(con, name) -> int:
    r = con.execute("""SELECT COUNT(DISTINCT fl.file_id) FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                       WHERE l.name=? AND fl.sign=1""", (name,)).fetchone()
    return r[0] if r else 0


RULES = """Правила:
- Пиши українською, просто й конкретно: хто/що на фото, що відбувається, предмети (особливо вироби, сумки), місце.
- Якщо щось з контексту видно на фото або явно стосується його — назви це ДОСЛІВНО так, як у контексті, у квадратних дужках, напр. [Андрій] чи [WAR]. Нічого іншого в квадратні дужки не бери.
- Не вигадуй імен, брендів, місць і подій, яких нема ні на фото, ні в контексті.
- Не переписуй довгий текст з фото."""


def describe_file(con, cfg, fid: str) -> dict | None:
    from .importer import file_path
    f = con.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
    if not f or f["sensitive"] or f["trashed_at"] or f["kind"] != "image":
        return None
    path = file_path(con, fid)
    ctx = []
    if f["taken_at"]:
        ctx.append(f"Дата: {f['taken_at'][:16].replace('T', ' ')}")
    folders = _folders(con, [fid])
    if folders:
        ctx.append("Папки, де лежав: " + ", ".join(f"«{x}»" for x in folders))
    mine = _user_labels(con, [fid])
    if mine:
        ctx.append("Мітки власника на цьому фото: " + ", ".join(
            f"{_fmt(n, k)} — усього {_total(con, n)} файлів в архіві" for n, _c, k in mine))
    ev = con.execute("""SELECT l.id, l.name, l.extra FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                        WHERE fl.file_id=? AND l.type='event' AND l.parent_id=0 AND fl.sign=1 LIMIT 1""", (fid,)).fetchone()
    if ev:
        members = [r[0] for r in con.execute("SELECT file_id FROM applied_statements WHERE label_id=? AND sign=1", (ev["id"],))]
        ex = json.loads(ev["extra"] or "{}")
        ctx.append(f"Це кадр із зйомки [{ev['name']}] ({len(members)} файлів)"
                   + (f": {ex['ai_summary']}" if ex.get("ai_summary") else ""))
        mine_names = {n for n, _c, _k in mine}
        common = [x for x in _user_labels(con, members) if x[0] not in mine_names]
        if common:
            ctx.append("У цій зйомці часто трапляються мітки: " + ", ".join(
                f"{_fmt(n, k)} — {c} кадрів" for n, c, k in common[:6]))
        near = con.execute(f"""SELECT data FROM results WHERE step='describe' AND file_id IN
                               ({",".join("?" * min(len(members), 300))}) AND file_id<>? LIMIT 2""",
                           (*members[:300], fid)).fetchall()
        for (d,) in near:
            ctx.append("Опис сусіднього кадру: " + json.loads(d).get("description", "")[:300])
    prompt = ("Опиши фото для сімейного архіву (2–3 речення) і дай коротку назву (3–6 слів).\n\n"
              "Що архів уже знає про це фото:\n- " + "\n- ".join(ctx or ["нічого"]) + "\n\n" + RULES)
    res = _chat(prompt, [_img_b64(path)], keep=[n for n, _c, _k in mine])
    known = _known_labels(con)
    out = {"title": res.get("title", "")[:120], "description": link(res.get("description", "")[:1500], known),
           "model": MODEL, "version": VERSION}
    if res.get("_lang"):
        out["мова"] = res["_lang"]
    db.save_result(con, fid, "describe", MODEL, out, version=VERSION)
    r = con.execute("SELECT body FROM search WHERE file_id=?", (fid,)).fetchone()
    if r is not None:
        body = re.sub(r"\n\[опис\].*", "", r[0] or "", flags=re.S)
        plain = re.sub(r"\]\(/label/\d+\)", "", out["description"]).replace("[", "")
        con.execute("UPDATE search SET body=? WHERE file_id=?", (body + "\n[опис] " + plain, fid))
    return out


def name_event(con, cfg, lid: int) -> dict | None:
    from .events import human_date
    from .importer import file_path
    lab = con.execute("SELECT * FROM label_details WHERE id=?", (lid,)).fetchone()
    if not lab or lab["type"] != "event":
        return None
    part = lab["parent_id"] != 0           # частина зйомки (під-подія): назва — що саме знімали, без дати
    ex = json.loads(lab["extra"] or "{}")
    rows = con.execute("""SELECT f.id FROM label_statements fl JOIN files f ON f.id=fl.file_id
                          WHERE fl.label_id=? AND fl.sign=1 AND f.kind='image' AND f.sensitive=0 AND f.trashed_at IS NULL
                          AND f.parse_state='ok' ORDER BY f.taken_at""", (lid,)).fetchall()
    members = [r[0] for r in con.execute("SELECT file_id FROM label_statements WHERE label_id=? AND sign=1", (lid,))]
    if not rows:                       # нема що показати моделі — не пробувати знову, доки подія не зміниться
        ex["ai_size"] = len(members)
        con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), lid))
        return None
    pick = [rows[0][0], rows[len(rows) // 2][0], rows[-1][0]]
    pick = list(dict.fromkeys(pick))
    ctx = [f"Зйомка: {len(members)} файлів" + (f", {human_date(*_span(ex))}" if ex.get("start") else "")]
    folders = _folders(con, members[:500])
    if folders:
        ctx.append("Папки, де лежали файли: " + ", ".join(f"«{x}»" for x in folders))
    mine = _user_labels(con, members[:500])
    if mine:
        ctx.append("Мітки власника в цій зйомці: " + ", ".join(f"{_fmt(n, k)} — {c} кадрів" for n, c, k in mine))
    cams = [r[0] for r in con.execute(f"""SELECT DISTINCT l.name FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                                         JOIN label_details p ON p.id=l.parent_id WHERE p.name='Камера'
                                         AND fl.file_id IN ({",".join("?" * min(len(members), 300))})""", members[:300])]
    if cams:
        ctx.append("Камери: " + ", ".join(cams[:3]))
    if part:
        parent = con.execute("SELECT name FROM label_details WHERE id=?", (lab["parent_id"],)).fetchone()
        ctx.insert(0, f"Це частина більшої зйомки [{parent[0]}]" if parent else "Це частина більшої зйомки")
        prompt = ("Перед тобою кадри однієї частини зйомки (зазвичай один виріб чи одна модель). Назви, що саме тут "
                  "знято (2–5 слів), напр. «Чорний чохол для окулярів», «Бордова сумка через плече». "
                  "І 1 речення опису.\n\nЩо архів уже знає:\n- " + "\n- ".join(ctx) + "\n\n" + RULES)
    else:
        prompt = ("Перед тобою 3 кадри з однієї зйомки (початок, середина, кінець). Дай їй коротку назву (2–6 слів), "
                  "як людина підписала б папку: напр. «Фотосесія чорного рюкзака», «Ювілей 50 років», «Прогулянка в Карпатах». "
                  "І 1–2 речення опису всієї зйомки.\n\nЩо архів уже знає:\n- " + "\n- ".join(ctx) + "\n\n" + RULES)
    res = _chat(prompt, [_img_b64(file_path(con, f)) for f in pick], keep=[n for n, _c, _k in mine])
    title = re.sub(r"[\[\]«»\"]", "", res.get("title", "")).strip()[:80]
    if not title:
        return None
    ex.update({"ai_title": title, "ai_summary": link(res.get("description", "")[:800], _known_labels(con)),
               "ai_model": MODEL, "ai_size": len(members)})
    con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), lid))
    if part:
        if not ex.get("renamed") and not con.execute(
                "SELECT 1 FROM label_details WHERE type='event' AND parent_id=? AND name=? AND id<>?",
                (lab["parent_id"], title, lid)).fetchone():
            con.execute("UPDATE label_details SET name=?, extra=? WHERE id=?",
                        (title, db.dumps({**ex, "renamed": False}), lid))
    elif not ex.get("renamed") and ex.get("start"):
        rename_event(con, lid, f"{title} · {human_date(*_span(ex))}")
    return {"title": title}


def _span(ex):
    from datetime import datetime
    return datetime.fromisoformat(ex["start"]), datetime.fromisoformat(ex["end"])


def rename_event(con, lid, name):
    base, k = name, 2
    while con.execute("SELECT 1 FROM label_details WHERE type='event' AND parent_id=0 AND name=? AND id<>?",
                      (name, lid)).fetchone():
        name, k = f"{base} ({k})", k + 1
    con.execute("UPDATE label_details SET name=? WHERE id=?", (name, lid))


def enqueue(con) -> int:
    """Поставити в чергу назви подій (нові або помітно змінені) і описи фото без опису."""
    if not available():
        return 0
    n = 0
    for r in con.execute("SELECT id, name, parent_id, extra FROM label_details WHERE type='event'").fetchall():
        ex = json.loads(r["extra"] or "{}")
        size = ex.get("size", 0)
        if ex.get("renamed"):
            continue
        # під-подія — лише якщо в неї назва-час («12:00–12:05»), тобто нічого кращого нема
        if r["parent_id"] and not re.match(r"^(\d{4}-\d\d-\d\d )?\d\d:\d\d", r["name"]):
            continue
        if ex.get("ai_size") is None or abs(size - ex["ai_size"]) > 0.3 * max(size, 1) \
                or language_problem(ex.get("ai_title", "")):        # old titles in Russian / mixed — redo
            db.enqueue(con, "vision_event", "", r["id"], priority=60)
            n += 1
    todo = [r[0] for r in con.execute("""SELECT f.id FROM files f WHERE f.kind='image' AND f.parse_state='ok'
                                         AND f.sensitive=0 AND f.trashed_at IS NULL
                                         AND json_extract(f.extra, '$.project') IS NULL AND NOT EXISTS
                                         (SELECT 1 FROM results r WHERE r.file_id=f.id AND r.step='describe')""")]
    keys = key_frames(con, set(todo))
    for fid in todo:
        # спершу ключові кадри (1–3 на частину зйомки), решта — потім, коли модель звільниться
        pr = 85 if fid in keys else 95
        db.enqueue(con, "vision_file", fid, priority=pr)
        con.execute("UPDATE tasks SET priority=? WHERE kind='vision_file' AND file_id=? AND state='queued'", (pr, fid))
        n += 1
    con.commit()
    return n


def key_frames(con, pending: set) -> set:
    """Ключові кадри: на кожну частину зйомки (під-подію, а якщо її нема — подію) 1–3 кадри,
    рівномірно за часом; файли поза подіями — кожен сам по собі. Частина, де вже є опис, — без нових ключових."""
    parts = {}
    for lid, fid, t in con.execute("""SELECT fl.label_id, f.id, f.taken_at FROM label_statements fl JOIN label_details l ON l.id=fl.label_id
                                      JOIN files f ON f.id=fl.file_id WHERE l.type='event' AND fl.sign=1
                                      AND f.kind='image' AND f.trashed_at IS NULL AND f.sensitive=0
                                      AND NOT EXISTS (SELECT 1 FROM label_details k WHERE k.parent_id=l.id AND k.type='event'
                                                      AND EXISTS (SELECT 1 FROM label_statements x WHERE x.label_id=k.id
                                                                  AND x.file_id=f.id))"""):
        parts.setdefault(lid, []).append((t or "", fid))
    in_parts = {f for frames in parts.values() for _, f in frames}
    keys = {f for f in pending if f not in in_parts}            # поза подіями — кожен сам по собі
    for frames in parts.values():
        frames.sort()
        ids = [f for _, f in frames]
        if any(f not in pending for f in ids):
            continue                                            # уже описана — досить
        k = 1 if len(ids) <= 3 else 2 if len(ids) <= 20 else 3
        for i in range(k):
            keys.add(ids[(len(ids) - 1) * i // max(1, k - 1)] if k > 1 else ids[len(ids) // 2])
    return keys


def unload() -> None:
    """Free the GPU: ask Ollama to drop the vision model from memory now («Звільнити комп'ютер»)."""
    try:
        req = urllib.request.Request(HOST + "/api/generate", data=json.dumps({"model": MODEL, "keep_alive": 0}).encode(),
                                     headers={"Content-Type": "application/json"})
        urllib.request.urlopen(req, timeout=10).read()
    except Exception:
        pass
