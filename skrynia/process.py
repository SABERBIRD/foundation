"""Розбір файлів з черги: усе, що можна дістати з файлу, — одразу мітки-сигнали.

Без висновків і без моделей: дати, шаблон назви, папки, тип, камера, GPS, гама, текст і
метадані документів, ідентифікатори з тексту. Файли без читача теж отримують сигнали з назви,
шляху й метаданих ФС + службову мітку «Вміст не розібрано».
"""

import json
import time
from datetime import datetime
from pathlib import Path

from . import clip, db, docs, entities, images, media, names, secrets
from .importer import file_path, store

KIND_UA = {"image": "фото", "document": "документ", "video": "відео", "audio": "аудіо",
           "archive": "архів", "other": "інше"}

# Наскільки джерелу дати можна вірити (для вибору найкращої дати й для групування)
DATE_RELIABILITY = {"user": 1.0, "exif": 1.0, "video": 0.9, "filename": 0.8, "document": 0.7, "email": 0.9,
                    "mtime": 0.4, "import": 0.1}
DATE_PRIORITY = ["user", "exif", "video", "email", "filename", "document", "mtime", "import"]


def _unreliable_folders(con, batch_ids) -> set[str]:
    out = set()
    for b in batch_ids:
        r = con.execute("SELECT stats FROM batches WHERE id=?", (b,)).fetchone()
        if r:
            out.update(json.loads(r[0]).get("mtime_unreliable", []))
    return out


def _projects(con, batch_ids) -> dict:
    out = {}
    for b in batch_ids:
        r = con.execute("SELECT stats FROM batches WHERE id=?", (b,)).fetchone()
        if r:
            out.update(json.loads(r[0]).get("projects", {}))
    return out


def _folder_of(rel: str) -> str:
    return rel.rsplit("/", 1)[0] if "/" in rel else ""


def parse_file(con, cfg, fid: str) -> str:
    f = con.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
    path = file_path(con, fid)
    origins = con.execute("SELECT * FROM origins WHERE file_id=? ORDER BY id", (fid,)).fetchall()
    extra = json.loads(f["extra"] or "{}")

    # чистий перерозбір: старі сигнали цього файлу знімаються (залізобетон не чіпається)
    con.execute("DELETE FROM legacy_file_labels WHERE file_id=? AND source='signal' AND model='signal' AND solid=0",
                (fid,))
    db.clear_uncertain(con, fid, "dates")

    def sig(facet_name, value, conf=1.0, val=None, model="signal"):
        if value is None or value == "":
            return
        db.assign(con, fid, db.facet(con, facet_name, value), "signal", model=model,
                  confidence=conf, value=val)

    # файл із папки-проєкту — мітка проєкту; події, дублікати й модель зору його не чіпають
    projs = _projects(con, {o["batch_id"] for o in origins if o["batch_id"]})
    proj = next(((root, name) for o in origins for root, name in projs.items()
                 if o["rel"].startswith(root + "/")), None)
    if proj:
        extra["project"] = proj[0]
        plid = db.label_id(con, "collection", proj[1], extra={"kind": "проєкт", "project_root": proj[0]})
        db.assign(con, fid, plid, "signal", model="project", confidence=1.0)
    else:
        extra.pop("project", None)

    sig("Тип", KIND_UA.get(f["kind"], "інше"))
    sig("Формат", f["sniffed"] if f["sniffed"] != "unknown" else (f["ext"].lstrip(".") or "без розширення"))

    # ---- назви й шляхи (кожне походження — свої сигнали)
    date_cands = []          # (datetime, джерело, має_час)
    search_names, search_paths = [], []
    unreliable = _unreliable_folders(con, {o["batch_id"] for o in origins if o["batch_id"]})
    for o in origins:
        rel = o["rel"]
        name = rel.rsplit("/", 1)[-1]
        stem = name.rsplit(".", 1)[0] if "." in name else name
        search_names.append(name + " " + " ".join(names.words(stem)))
        folder = _folder_of(rel)
        search_paths.append(folder.replace("/", " / ") + " " + " ".join(names.words(folder)))
        for part in [p for p in folder.split("/") if p]:
            sig("Папка", part, 0.2 if names.is_generic_folder(part) else 0.6)
        fd = names.parse_filename_date(stem)
        if fd:
            date_cands.append((fd[0], "filename", fd[1]))
        s = names.series(stem)
        if s:
            sig("Серія назви", s[0], 0.5, {"n": s[1], "folder": folder})
        if o["mtime"] and folder not in unreliable:
            date_cands.append((datetime.fromisoformat(o["mtime"]), "mtime", True))

    body = ""
    reader_name, reader_ver, state = None, None, "ok"
    flags = []

    # ---- зображення
    if f["kind"] == "image" and f["sniffed"] in images.READABLE and images.HAVE_PIL:
        try:
            info = images.analyze(path)
            reader_name, reader_ver = "pillow", images.VERSION
            con.execute("UPDATE files SET width=?, height=?, pixel_hash=?, dhash=? WHERE id=?",
                        (info["width"], info["height"], info["pixel_hash"], info["dhash"], fid))
            db.save_result(con, fid, "image", "pillow", {k: v for k, v in info.items() if k != "palette"},
                           version=images.VERSION)
            for k in ("camera", "subsec", "quality"):   # для dups: той самий кадр чи сусідній, який кращий
                if info.get(k):
                    extra[k] = info[k]
            if "taken" in info:
                date_cands.append((datetime.fromisoformat(info["taken"]), "exif", True))
            sig("Камера", info.get("camera"))
            sig("Програма", info.get("software"), 0.5)
            if info.get("gps"):
                la, lo = info["gps"]
                extra["gps"] = [la, lo]
                sig("Місце (GPS)", f"≈ {la:.1f}, {lo:.1f}", 0.7, {"lat": la, "lon": lo})
            for color, share, role in info.get("palette", []):
                if role == "акцент":
                    sig("Колір", color, round(min(0.6, 0.3 + share * 3), 2), {"роль": "акцент", "частка": share})
                else:
                    sig("Колір", color, share, {"роль": "основний", "частка": share})
            w, h = info["width"], info["height"]
            sig("Орієнтація", "квадрат" if abs(w - h) < 0.05 * max(w, h) else
                ("горизонтальне" if w > h else "вертикальне"), 0.3)
            if info.get("frames", 1) > 1:
                sig("Анімація", "так", 0.5)
            images.make_preview(path, preview_path(cfg, fid))
            if clip.available():
                db.enqueue(con, "clip", fid, priority=30)
        except Exception as e:
            state = "error"
            flags.append(f"помилка читання зображення: {e}")
    elif f["kind"] == "video" and f["sniffed"] in ("mp4", "mov", "3gp"):
        vm = media.mp4_meta(path)
        reader_name, reader_ver = "mp4-atoms", 1
        if vm.get("created"):
            date_cands.append((datetime.fromisoformat(vm["created"]), "video", True))
        if vm.get("duration") is not None:
            extra["duration"] = vm["duration"]
        db.save_result(con, fid, "meta", "mp4-atoms", vm)
        state = "no_reader"        # вміст (кадри, звук) поки не розбирається
    else:
        reader = docs.reader_for(f["sniffed"])
        if reader:
            rname, rver, func, _ = reader
            try:
                res = func(path)
                reader_name, reader_ver = rname, rver
                body = res.get("text", "")
                meta = docs.clean_meta(res.get("meta", {}))
                flags.extend(res.get("flags", []))
                db.save_result(con, fid, "text", rname, {"text": body, "meta": meta, "flags": flags},
                               version=rver)
                if meta.get("created"):
                    src = "email" if f["sniffed"] == "eml" else "document"
                    date_cands.append((datetime.fromisoformat(meta["created"]), src, True))
                sig("Автор", meta.get("author"), 0.6)
                sig("Програма", meta.get("app") or meta.get("producer"), 0.4)
                if meta.get("from"):
                    sig("Від кого", meta["from"], 0.8)
                lang = docs.detect_lang(body)
                sig("Мова", {"uk": "українська", "ru": "російська", "en": "англійська",
                             "cyr": "кирилиця"}.get(lang), 0.6)
                if meta.get("pages"):
                    extra["pages"] = meta["pages"]
                if meta.get("title"):
                    extra["title"] = meta["title"][:300]
                ents = {} if f["ext"] in entities.CODE_EXT else entities.extract(body)
                if ents:
                    db.save_result(con, fid, "entities", "regex", ents)
                for kind in entities.LABEL_KINDS:
                    for v in ents.get(kind, []):
                        sig(kind[0].upper() + kind[1:], v, 0.9)
                if "скан без тексту" in flags:
                    db.assign(con, fid, db.label_id(con, "service", "Скан без тексту"), "signal", model="signal")
                for an, data in res.get("attachments", []):
                    _store_attachment(con, fid, f, an, data, meta)
            except Exception as e:
                state = "error"
                flags.append(f"помилка читача {rname}: {e}")
        else:
            state = "no_reader"

    # ---- дата: найкраща з кандидатів; твоя дата — понад усе (телефон міг збитись, а ти виправив назву)
    if extra.get("date_user"):
        date_cands.append((datetime.fromisoformat(extra["date_user"]), "user", True))
    for src_ in ("exif", "filename"):            # кандидати — для кнопок «взяти цю дату» на картці
        c_ = [d for d in date_cands if d[1] == src_]
        if c_:
            extra[f"date_{src_}"] = min(c_, key=lambda x: x[0])[0].isoformat()
        else:
            extra.pop(f"date_{src_}", None)
    best = None
    for src in DATE_PRIORITY:
        c = [d for d in date_cands if d[1] == src]
        if c:
            best = min(c, key=lambda x: x[0])
            break
    if best is None:
        best = (datetime.fromisoformat(f["added_at"][:19]), "import", True)
    taken, dsrc, has_time = best
    # одна мітка дати (рік-місяць) — для швидкої навігації; точна дата й її джерело — у даних файлу
    if dsrc != "import":
        sig("Дата", f"{taken:%Y-%m}", DATE_RELIABILITY[dsrc], {"джерело": dsrc})
    extra["date_has_time"] = has_time
    extra["date_reliability"] = DATE_RELIABILITY[dsrc]

    exif_d = [d for d in date_cands if d[1] == "exif"]
    name_d = [d for d in date_cands if d[1] == "filename"]
    if exif_d and name_d and not extra.get("date_user") and abs((exif_d[0][0] - name_d[0][0]).total_seconds()) > 86400 * 2:
        db.mark_uncertain(con, fid, "dates",
                          f"дата EXIF {exif_d[0][0]:%Y-%m-%d} ≠ дата в назві {name_d[0][0]:%Y-%m-%d}")

    # ---- чутливе: ключі, токени, паролі (рішення користувача — головне)
    sens_lid = db.label_id(con, "service", db.SENSITIVE)
    db.unassign(con, fid, sens_lid, "signal", "signal")
    db.clear_uncertain(con, fid, "secrets")
    found = secrets.scan(body) if body else {"strong": [], "weak": []}
    if "sensitive_user" in extra:
        sensitive = bool(extra["sensitive_user"])
    elif found["strong"] or found["weak"]:
        sensitive = True
        why = ", ".join(found["strong"] or found["weak"])
        db.assign(con, fid, sens_lid, "signal", model="signal", value={"чому": f"знайдено: {why}"},
                  confidence=1.0 if found["strong"] else 0.5)
        if not found["strong"]:
            db.mark_uncertain(con, fid, "secrets", f"схоже на чутливе ({why}), але не напевно", 0.5, about=sens_lid)
    else:
        sensitive = False
    con.execute("UPDATE files SET sensitive=? WHERE id=?", (1 if sensitive else 0, fid))

    # ---- стан розбору
    unparsed = db.label_id(con, "service", db.UNPARSED)
    if state == "ok":
        db.unassign(con, fid, unparsed, "signal")
    else:
        db.assign(con, fid, unparsed, "signal", value={"чому": flags[-1]} if flags else None)
    extra["flags"] = flags
    con.execute("""UPDATE files SET taken_at=?, date_source=?, parse_state=?, reader=?, reader_version=?,
                   extra=? WHERE id=?""",
                (taken.isoformat(), dsrc, state, reader_name, reader_ver, db.dumps(extra), fid))
    index_search(con, fid, " | ".join(search_names), " | ".join(search_paths), body)
    return state


def _store_attachment(con, parent_id, parent_row, name, data, meta):
    o = con.execute("SELECT rel, batch_id FROM origins WHERE file_id=? ORDER BY id LIMIT 1",
                    (parent_id,)).fetchone()
    rel = f"{o['rel']}#{name}"
    created = meta.get("created")
    mt = datetime.fromisoformat(created).timestamp() if created else None
    aid, _new = store(con, bytes(data), name=name, origin_path=rel, rel=rel, mtime=mt, ctime=None,
                      batch_id=o["batch_id"], parent_file_id=parent_id)
    lid = db.label_id(con, "letter", (meta.get("title") or "лист")[:120] + f" · {parent_id[:6]}")
    db.assign(con, parent_id, lid, "signal")
    db.assign(con, aid, lid, "signal")


def preview_path(cfg, fid: str) -> Path:
    return cfg.previews / fid[:2] / f"{fid}.jpg"


def index_search(con, fid, name_text, path_text, body):
    labels = con.execute("""SELECT DISTINCT COALESCE(p.name || ' ', '') || l.name FROM legacy_file_labels fl
                            JOIN legacy_labels l ON l.id=fl.label_id LEFT JOIN legacy_labels p ON p.id=l.parent_id
                            WHERE fl.file_id=? AND fl.sign=1
                            AND NOT EXISTS (SELECT 1 FROM legacy_file_labels no WHERE no.file_id=fl.file_id
                                 AND no.label_id=fl.label_id AND no.source='user' AND no.sign=-1)""", (fid,)).fetchall()
    con.execute("DELETE FROM search WHERE file_id=?", (fid,))
    con.execute("INSERT INTO search(file_id, name, path, body, labels) VALUES(?,?,?,?,?)",
                (fid, name_text, path_text, body, " ".join(r[0] for r in labels)))


def reindex_labels(con, fid):
    r = con.execute("SELECT name, path, body FROM search WHERE file_id=?", (fid,)).fetchone()
    if r:
        index_search(con, fid, r["name"], r["path"], r["body"])


def requeue_unparsed(con) -> int:
    """Файли «Вміст не розібрано», для яких тепер є читач (напр. встановили pypdf), — у чергу."""
    n = 0
    for r in con.execute("SELECT id, sniffed, kind FROM files WHERE parse_state IN ('no_reader', 'error')"):
        if docs.reader_for(r["sniffed"]) or (r["kind"] == "image" and r["sniffed"] in images.READABLE):
            db.enqueue(con, "parse", r["id"], priority=60)
            n += 1
    return n


KINDS = ("parse", "clip")                          # командний рядок: розбір і CLIP
ALL_KINDS = ("parse", "clip", "patches", "patches_gray", "vision_event", "vision_file")   # сторінка у фоні — ще й модель зору
PATCH_KINDS = ("patches", "patches_gray")                       # experiment: DINOv2 patch maps (docs/self-organizing.md)


def _claim(con, kind=None, n=1, kinds=KINDS):
    """Забрати задачі (атомарно: два виконавці — сторінка й командний рядок — не візьмуть ту саму).
    Задачі, що «зависли» > 10 хв (процес зупинили), повертаються в чергу."""
    con.execute("""UPDATE tasks SET state='queued' WHERE state='running'
                   AND julianday(started_at) < julianday('now') - 10.0/1440""")
    got = []
    while len(got) < n:
        task = con.execute(f"""SELECT id, kind, file_id, label_id, attempts FROM tasks WHERE state='queued'
                               AND kind IN ({",".join("?" * len(kinds))}) {"AND kind=?" if kind else ""}
                               ORDER BY priority, id LIMIT 1""", (*kinds, *([kind] if kind else []))).fetchone()
        if not task:
            break
        cur = con.execute("UPDATE tasks SET state='running', started_at=? WHERE id=? AND state='queued'",
                          (db.now(), task["id"]))
        con.commit()
        if cur.rowcount:
            got.append(task)
            kind = task["kind"]          # пачка — лише одного виду
            if kind not in ("clip", "patches", "patches_gray"):
                break
    con.commit()
    return got


def queued(con, kinds=KINDS) -> int:
    return con.execute(f"""SELECT COUNT(*) FROM tasks WHERE state IN ('queued','running')
                           AND kind IN ({",".join("?" * len(kinds))})""", kinds).fetchone()[0]


def requeue_clip(con) -> int:
    if not clip.available():
        return 0
    ids = clip.missing(con)
    for fid in ids:
        db.enqueue(con, "clip", fid, priority=30)
    con.commit()
    return len(ids)


def _do_clip(con, cfg, tasks):
    paths = []
    for t in tasks:
        p = preview_path(cfg, t["file_id"])
        paths.append(p if p.exists() else file_path(con, t["file_id"]))
    vecs = clip.encode_images(paths)
    for t, v in zip(tasks, vecs):
        if v is not None:
            clip.save(con, t["file_id"], v)
            con.execute("UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?", (db.now(), t["id"]))
        else:
            con.execute("UPDATE tasks SET state='error', error='не вдалося прочитати', attempts=attempts+1 WHERE id=?",
                        (t["id"],))
    return sum(v is not None for v in vecs)


# модель зору: швидкість для шапки й журналу (середнє за останні запити; запис у журнал пачками)
VISION = {"avg": {}, "batch": {"vision_event": 0, "vision_file": 0, "errors": 0, "sec": 0.0}, "t_log": 0.0}


def vision_tick(con, kind: str, seconds: float, ok: bool) -> None:
    a = VISION["avg"].get(kind)
    VISION["avg"][kind] = seconds if a is None else 0.8 * a + 0.2 * seconds
    b = VISION["batch"]
    b[kind if ok else "errors"] += 1
    b["sec"] += seconds
    n = b["vision_event"] + b["vision_file"] + b["errors"]
    if n >= 20 or (n and time.time() - VISION["t_log"] > 600):
        db.log(con, "vision", "queue", "", {"назв подій": b["vision_event"], "описів фото": b["vision_file"],
                                             "помилок": b["errors"], "секунд": round(b["sec"]),
                                             "с на запит": round(b["sec"] / n, 1)})
        con.commit()
        VISION["batch"] = {"vision_event": 0, "vision_file": 0, "errors": 0, "sec": 0.0}
        VISION["t_log"] = time.time()


def vision_eta(by: dict) -> str:
    """«назви подій 12, описи 1043 · ≈14 с/фото, лишилось ≈4 год» для шапки."""
    parts, total = [], 0.0
    for kind, label in (("vision_event", "назви подій"), ("vision_file", "описи")):
        n = by.get(kind, 0)
        if n:
            parts.append(f"{label} {n}")
            total += n * (VISION["avg"].get(kind) or 0)
    if not parts:
        return ""
    avg = VISION["avg"].get("vision_file")
    tail = ""
    if total:
        h = total / 3600
        tail = (f" · ≈{avg:.0f} с/фото" if avg else "") + (f", лишилось ≈{h:.1f} год" if h >= 1 else f", лишилось ≈{total / 60:.0f} хв")
    return "модель зору: " + ", ".join(parts) + tail


def _do_vision(con, cfg, task) -> bool:
    from . import vision
    if task["kind"] == "vision_event":
        return vision.name_event(con, cfg, task["label_id"]) is not None
    return vision.describe_file(con, cfg, task["file_id"]) is not None


def run_queue(con, cfg, progress=print, limit: int | None = None, stop=None, kinds=KINDS) -> dict:
    done = {"ok": 0, "no_reader": 0, "error": 0, "clip": 0, "vision": 0}
    n = 0
    clip_note = False
    while not (stop and stop.is_set()):
        tasks = _claim(con, n=16, kinds=kinds)
        if not tasks:
            break
        if tasks[0]["kind"].startswith("vision"):
            t = tasks[0]
            t0 = time.time()
            try:
                ok = _do_vision(con, cfg, t)
                con.execute("UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?", (db.now(), t["id"]))
                done["vision"] += 1 if ok else 0
                vision_tick(con, t["kind"], time.time() - t0, True)
            except Exception as e:
                vision_tick(con, t["kind"], time.time() - t0, False)
                con.rollback()
                # модель недоступна чи збій — спробувати пізніше (до 3 разів)
                con.execute("UPDATE tasks SET state=?, error=?, attempts=attempts+1 WHERE id=?",
                            ("queued" if t["attempts"] < 2 else "error", repr(e)[:500], t["id"]))
                done["error"] += 1
                con.commit()
                if stop:
                    stop.wait(30)
                n += 1
                continue
            con.commit()
            n += 1
            if limit and n >= limit:
                break
            continue
        if tasks[0]["kind"] in ("patches", "patches_gray"):
            from . import patches
            gray = tasks[0]["kind"] == "patches_gray"
            try:
                paths = []
                for t in tasks:
                    p = preview_path(cfg, t["file_id"])
                    paths.append(p if p.exists() else file_path(con, t["file_id"]))
                for t, enc in zip(tasks, patches.encode(paths, gray=gray)):
                    if enc is not None:
                        patches.save(cfg, con, t["file_id"], enc, gray=gray)
                        con.execute("UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?",
                                    (db.now(), t["id"]))
                        done["patches"] = done.get("patches", 0) + 1
                    else:
                        con.execute("UPDATE tasks SET state='error', error='не вдалося прочитати', attempts=attempts+1 "
                                    "WHERE id=?", (t["id"],))
            except Exception as e:
                con.rollback()
                for t in tasks:
                    con.execute("UPDATE tasks SET state='error', error=?, attempts=attempts+1 WHERE id=?",
                                (repr(e)[:500], t["id"]))
                done["error"] += len(tasks)
                progress(f"  ! карти кадру: {e}")
            con.commit()
            n += len(tasks)
        elif tasks[0]["kind"] == "clip":
            if not clip_note:
                progress("  CLIP: схожість за виглядом (перший раз модель вантажиться ~хвилину)…")
                clip_note = True
            try:
                done["clip"] += _do_clip(con, cfg, tasks)
            except Exception as e:
                con.rollback()
                for t in tasks:
                    con.execute("UPDATE tasks SET state='error', error=?, attempts=attempts+1 WHERE id=?",
                                (repr(e)[:500], t["id"]))
                done["error"] += len(tasks)
                progress(f"  ! CLIP: {e}")
            con.commit()
            n += len(tasks)
        else:
            # розбір — по одному файлу; решту взятих повернути
            for t in tasks[1:]:
                con.execute("UPDATE tasks SET state='queued' WHERE id=?", (t["id"],))
            task = tasks[0]
            try:
                state = parse_file(con, cfg, task["file_id"])
                done[state] = done.get(state, 0) + 1
                con.execute("UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?",
                            (db.now(), task["id"]))
            except Exception as e:
                con.rollback()
                done["error"] += 1
                con.execute("UPDATE tasks SET state='error', error=?, attempts=attempts+1 WHERE id=?",
                            (repr(e)[:500], task["id"]))
                progress(f"  ! розбір {task['file_id'][:10]}: {e}")
            con.commit()             # кожен файл — окремо: сторінка бачить прогрес, Ctrl+C нічого не губить
            n += 1
        if n % 25 < (16 if tasks[0]["kind"] in ("clip", "patches", "patches_gray") else 1):
            progress(f"  оброблено {n}, у черзі {queued(con)}")
        if limit and n >= limit:
            break
    return done


def log_run(con, counts: dict, seconds: float) -> None:
    """Запис у журнал: скільки й як довго розбиралось (видно на сторінці «Журнал»)."""
    db.log(con, "process", "queue", "", {"розібрано": counts.get("ok", 0), "без читача": counts.get("no_reader", 0),
                                         "CLIP": counts.get("clip", 0), "помилок": counts.get("error", 0),
                                         "секунд": round(seconds, 1)}, user_id=None)
    con.commit()


def finish(con, progress=print) -> dict:
    """Після розбору: дублікати, події, пошуковий індекс міток."""
    from . import dups, events, structure
    structure.check_batches(con, progress)         # яка папка була одним цілим (раз на імпорт)
    d = dups.refresh(con)
    progress(f"Дублікати: груп {d['groups']}, у кошик (лишено найкращий) {d['trashed']}, "
             f"чекають твого вибору {d['ask']}")
    try:
        with con:
            e = events.regroup_fused(con)
    except Exception as ex:
        message = f"Події з графів не вдалося перерахувати: {ex}"
        with con:
            db.log(con, "events-error", "worker", "", {"error": str(ex)})
        progress(message)
        e = {"error": message}
    else:
        progress(f"Події: {e['events']}, під-подій {e['sub']} (нових разом {e['new']}), файлів у подіях {e['files']}, "
                 f"«Невпевнено» {e['uncertain']}")
    # твої мітки без жодного файлу (зняв з усіх) — прибрати
    con.execute("""DELETE FROM legacy_labels WHERE type IN ('tag','entity','collection')
                   AND NOT EXISTS (SELECT 1 FROM legacy_file_labels fl WHERE fl.label_id=legacy_labels.id)""")
    con.commit()
    from . import checks, vision
    c = checks.user_marks(con, complete_tasks=True)
    v = vision.enqueue(con)
    if v:
        progress(f"Модель зору: у черзі {v} (назви подій і описи; розбирає сторінка у фоні)")
    if c.get("labels"):
        progress(f"Пропозицій міток для перегляду: {c['suggested']}")
    for (fid,) in con.execute("SELECT id FROM files").fetchall():
        reindex_labels(con, fid)
    con.commit()
    return {"dups": d, "events": e, "checks": c}
