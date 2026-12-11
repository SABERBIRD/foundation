"""Структура папок після імпорту: яка папка була на комп'ютері одним цілим (особистий проєкт).

Кожен файл і так має мітки за всіма папками свого шляху. Але «Ремонт квартири / Документи / скан.pdf»
і «Ремонт квартири / Фото / кухня.jpg» — це один проєкт, а «Фото / 2015 / …» — просто сховище.
Тут система дивиться на дерево папок (назви, що всередині, за які роки) і вирішує:

- з текстовою моделлю (Ollama, `qwen3:8b`, якщо запущена) — вона дивиться на дерево цілком;
- без неї — правило: змістовна назва, всередині кілька папок і різні типи файлів, не «звалище за роки».

Папка-проєкт → мітка виду «проєкт» на всіх її файлах (`source='signal', model='project'`).
Не певна — **лишає одним проєктом** і питає на «Невпевнено» («так, один проєкт» / «ні, просто папка»).
«Ні» прибирає мітку й запам'ятовується (`meta.not_projects`). Найзовнішня папка-проєкт перемагає.
Проєкти з кодом (.git, .sln…) визначає імпорт (`importer.is_project_dir`) — їх тут не чіпаємо.
Перевіряється раз на кожен імпорт (`batches.stats.structure`).
"""

import json
import os
import re
import urllib.request

from . import cpu, db, names

HOST = os.environ.get("SKRYNIA_OLLAMA_HOST", "http://127.0.0.1:11434").rstrip("/")
TEXT_MODEL = os.environ.get("SKRYNIA_TEXT_MODEL", "qwen3:8b")
MIN_FILES = 8           # менше — не проєкт, просто папка
DUMP_YEARS = 3          # файли за стільки років і багато підпапок — звалище, а не проєкт
MAX_FOLDERS = 80        # скільки папок показуємо моделі

KIND_UA = {"image": "фото", "video": "відео", "document": "документи", "audio": "аудіо"}


def _tree(con, batch_id):
    """Папка → що в ній (з підпапками): кількість файлів, типи, роки, назви підпапок."""
    nodes = {}
    st = json.loads(con.execute("SELECT stats FROM batches WHERE id=?", (batch_id,)).fetchone()[0] or "{}")
    code = list(st.get("projects", {}))              # проєкти з кодом — уже окремо
    rows = con.execute("""SELECT o.rel, f.kind, f.taken_at, f.extra FROM origins o JOIN files f ON f.id=o.file_id
                          WHERE o.batch_id=?""", (batch_id,)).fetchall()
    for r in rows:
        if json.loads(r["extra"] or "{}").get("project") or any(r["rel"].startswith(c + "/") for c in code):
            continue
        parts = r["rel"].split("/")[:-1]
        for i in range(1, len(parts) + 1):
            path = "/".join(parts[:i])
            n = nodes.setdefault(path, {"path": path, "depth": i - 1, "files": 0, "kinds": {}, "years": set(),
                                        "subs": set()})
            n["files"] += 1
            k = KIND_UA.get(r["kind"], "інше")
            n["kinds"][k] = n["kinds"].get(k, 0) + 1
            if r["taken_at"]:
                n["years"].add(int(r["taken_at"][:4]))
            if i < len(parts):
                n["subs"].add(parts[i])
    return nodes


def _is_dump(n) -> bool:
    """Сховище, а не проєкт: роки розкидані й багато підпапок, або підпапки — роки/дати/загальні."""
    subs = list(n["subs"])
    yearish = [s for s in subs if re.fullmatch(r"(19|20)\d\d([ ._-].*)?", s) or names.is_generic_folder(s)]
    span = (max(n["years"]) - min(n["years"])) if n["years"] else 0
    return (span >= DUMP_YEARS and len(subs) >= 5) or (subs and len(yearish) >= 0.6 * len(subs))


def heuristic(nodes) -> dict:
    """Без моделі: змістовна назва, ≥ 8 файлів, ≥ 2 підпапки, різні типи файлів, не звалище."""
    out = {}
    for path, n in sorted(nodes.items(), key=lambda x: x[1]["depth"]):
        name = path.rsplit("/", 1)[-1]
        if any(path.startswith(p + "/") for p in out):
            continue                                  # усередині вже знайденого проєкту
        if n["depth"] == 0 or n["files"] < MIN_FILES or names.is_generic_folder(name) or _is_dump(n):
            continue                                  # корінь імпорту без моделі не вгадуємо — надто ризиковано
        kids = [nodes.get(f"{path}/{c}") for c in n["subs"]]
        if any(k and (_is_dump(k) or names.is_generic_folder(k["path"].rsplit("/", 1)[-1]) and k["files"] >= MIN_FILES)
               for k in kids):
            continue                                  # усередині звалище («Фото / 2015…») — це контейнер, а не проєкт
        mixed = len([k for k, c in n["kinds"].items() if c >= 2]) >= 2
        if len(n["subs"]) >= 2 and mixed:
            out[path] = {"name": name, "sure": False, "why": "різні типи файлів у кількох підпапках однієї папки"}
    return out


def _describe(nodes) -> str:
    lines = []
    for path, n in sorted(nodes.items())[:MAX_FOLDERS]:
        if n["files"] < 3:
            continue
        yrs = f"{min(n['years'])}–{max(n['years'])}" if n["years"] else "?"
        kinds = ", ".join(f"{k} {c}" for k, c in sorted(n["kinds"].items(), key=lambda x: -x[1]))
        subs = ", ".join(sorted(n["subs"])[:8]) + ("…" if len(n["subs"]) > 8 else "")
        lines.append(f"{'  ' * n['depth']}{path}  [{n['files']} файлів: {kinds}; роки {yrs}]"
                     + (f"  підпапки: {subs}" if subs else ""))
    return "\n".join(lines)


SCHEMA = {"type": "object", "properties": {"projects": {"type": "array", "items": {
    "type": "object", "properties": {"path": {"type": "string"}, "name": {"type": "string"},
                                     "sure": {"type": "boolean"}, "why": {"type": "string"}},
    "required": ["path", "name", "sure", "why"]}}}, "required": ["projects"]}


def _ask(text: str) -> list:
    prompt = (
        "Ось дерево папок, яке людина щойно додала в сімейний архів. Визнач, які папки були на її комп'ютері "
        "ОДНИМ ЦІЛИМ — особистим проєктом, де все всередині стосується однієї справи (напр. «Ремонт квартири», "
        "«Весілля 2019», «Бренд byLEUS», «Документи на авто»), навіть якщо всередині підпапки з фото, документами "
        "й іншим. НЕ проєкт — сховища й звалища: «Фото», «Downloads», «Робочий стіл», папки за роками чи датами, "
        "«Різне». Для вкладених бери найзовнішню папку-проєкт. Якщо не впевнена — sure=false.\n"
        "Відповідай українською, path — точно як у дереві.\n\n" + text)
    body = {"model": TEXT_MODEL, "stream": False, "format": SCHEMA, "think": False, "keep_alive": "10m",
            "options": {"temperature": 0.1, "num_predict": 800, "num_thread": cpu.ollama_threads()},
            "messages": [{"role": "user", "content": prompt}]}
    req = urllib.request.Request(HOST + "/api/chat", data=json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=600) as r:
        data = json.load(r)
    return json.loads(data["message"]["content"]).get("projects", [])


def model_available() -> bool:
    try:
        with urllib.request.urlopen(HOST + "/api/tags", timeout=2) as r:
            tags = json.load(r)
        return any(m.get("name", "").split(":")[0] == TEXT_MODEL.split(":")[0] for m in tags.get("models", []))
    except Exception:
        return False


def detect(nodes, use_model: bool) -> tuple[dict, str]:
    """{шлях: {name, sure, why}} і чим визначено («модель» / «правило»)."""
    if use_model:
        try:
            found = {}
            for p in _ask(_describe(nodes)):
                path = p.get("path", "").strip().strip("/")
                if path in nodes and not any(path.startswith(q + "/") for q in found):
                    found = {q: v for q, v in found.items() if not q.startswith(path + "/")}   # найзовнішня
                    found[path] = {"name": p.get("name") or path.rsplit("/", 1)[-1], "sure": bool(p.get("sure")),
                                   "why": p.get("why", "")[:300]}
            return found, "модель"
        except Exception:
            pass
    return heuristic(nodes), "правило"


def _not_projects(con) -> set:
    row = con.execute("SELECT value FROM meta WHERE key='not_projects'").fetchone()
    return set(json.loads(row[0])) if row else set()


def apply(con, batch_id, found: dict) -> int:
    """Мітка «проєкт» на всіх файлах кожної папки-проєкту (крім тих, що ти назвав «просто папка»)."""
    no = _not_projects(con)
    n = 0
    for path, p in found.items():
        if path in no:
            continue
        name = path.rsplit("/", 1)[-1]                # назва мітки — як у папки (її впізнаєш)
        lid = db.label_id(con, "collection", name, extra={"kind": "проєкт", "project_root": path, "personal": True,
                                                          "sure": p["sure"], "why": p["why"]})
        for (fid,) in con.execute("SELECT DISTINCT file_id FROM origins WHERE batch_id=? AND (rel LIKE ? || '/%')",
                                  (batch_id, path)).fetchall():
            db.assign(con, fid, lid, "signal", model="project", confidence=1.0 if p["sure"] else 0.6)
        n += 1
    return n


def check_batches(con, progress=print) -> int:
    """Перевірити структуру імпортів, які ще не перевірялись. Повертає, скільки проєктів знайдено."""
    use_model = None
    total = 0
    for b in con.execute("SELECT id, root, stats FROM batches WHERE kind='import' AND finished_at IS NOT NULL").fetchall():
        st = json.loads(b["stats"] or "{}")
        if "structure" in st:
            continue
        nodes = _tree(con, b["id"])
        if not nodes:
            st["structure"] = {"by": "—", "projects": {}}
        else:
            if use_model is None:
                use_model = model_available()
                if use_model:
                    progress(f"Структура папок: дивиться модель {TEXT_MODEL}…")
            found, by = detect(nodes, use_model)
            total += apply(con, b["id"], found)
            st["structure"] = {"by": by, "projects": found}
            if found:
                progress(f"Папки-проєкти ({by}): " + ", ".join(
                    f"{p['name']}{'' if p['sure'] else ' (?)'}" for p in found.values()))
        con.execute("UPDATE batches SET stats=? WHERE id=?", (db.dumps(st), b["id"]))
        con.commit()
    return total


def not_project(con, lid: int) -> None:
    """«Ні, просто папка»: прибрати мітку й запам'ятати."""
    row = con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()
    if not row:
        return
    root = json.loads(row[0] or "{}").get("project_root")
    if root:
        cur = _not_projects(con)
        cur.add(root)
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('not_projects', ?)", (db.dumps(sorted(cur)),))
    con.execute("DELETE FROM legacy_file_labels WHERE label_id=?", (lid,))
    con.execute("DELETE FROM legacy_labels WHERE id=?", (lid,))
    db.log(con, "not-project", "label", lid, {"папка": root}, user_id=1)


def confirm(con, lid: int) -> None:
    ex = json.loads(con.execute("SELECT extra FROM legacy_labels WHERE id=?", (lid,)).fetchone()[0] or "{}")
    ex["sure"] = True
    con.execute("UPDATE legacy_labels SET extra=? WHERE id=?", (db.dumps(ex), lid))
    con.execute("UPDATE legacy_file_labels SET confidence=1.0 WHERE label_id=? AND model='project'", (lid,))
    db.log(con, "project", "label", lid, {"так": True}, user_id=1)
