"""
story-probe: розповідь користувача → історія + оновлена розмітка файлів.

Перевіряє, чи локальні моделі розуміють розповідь і ВІДРІЗНЯЮТЬ файли, що до неї
стосуються, від файлів-відволікачів.

Структура тестової папки:
    Тест-історія/
        розповідь.txt  або голосове (.ogg .opus .m4a .mp3 .wav .aac .webm)
        так/   файли, що стосуються розповіді
        ні/    файли-відволікачі

Модель НЕ бачить назв файлів і папок — лише описи зображень і дати.
Підпапки «так/ні» потрібні тільки щоб порахувати точність.

Кроки:
    1. Голосове → текст (faster-whisper, на процесорі; потрібен pip install faster-whisper)
    2. Опис кожного зображення vision-моделлю (кешується — повторні прогони швидкі)
    3. Текстова модель читає розповідь + описи і вирішує, що до чого
    4. історія.md + HTML-звіт (відкривається сам)

Запуск:
    python story_probe.py "W:\\Тест-історія"
"""

import argparse
import hashlib
import html
import json
import os
import sys
import time

# спільні функції з doc-probe (той самий каталог)
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from probe import (OllamaError, SPHERES, _post_chat, esc, file_date,  # noqa: E402
                   load_image_b64)

IMAGE_EXT = {".jpg", ".jpeg", ".png", ".webp", ".bmp"}
AUDIO_EXT = {".ogg", ".opus", ".m4a", ".mp3", ".wav", ".aac", ".webm", ".flac"}
TEXT_STORY_NAMES = {"розповідь.txt", "story.txt", "розповідь.md"}

CACHE_NAME = "story-probe-cache.json"

DESCRIBE_SCHEMA = {
    "type": "object",
    "properties": {
        "kind": {"type": "string",
                 "enum": ["документ", "чек", "фото", "скріншот", "листівка", "малюнок", "інше"]},
        "description": {"type": "string"},
        "visible_text": {"type": "string"},
    },
    "required": ["kind", "description", "visible_text"],
}

DESCRIBE_PROMPT = """Опиши зображення для пошукового архіву. Поверни ЛИШЕ JSON.
- kind: документ, чек, фото, скріншот, листівка, малюнок або інше
- description: 2–3 речення українською: що саме зображено, стиль, кольори, предмети, що відбувається
- visible_text: головний текст, який видно на зображенні (до 300 символів; не переписуй довгі тексти повністю; порожньо, якщо тексту нема)
Нічого не вигадуй."""

FILE_DECISION = {
    "type": "object",
    "properties": {
        "id": {"type": "string"},
        "related": {"type": "boolean"},
        "reason": {"type": "string"},
        "new_title": {"type": "string"},
        "sphere": {"type": "string", "enum": SPHERES},
    },
    "required": ["id", "related", "reason", "new_title", "sphere"],
}

CLASSIFY_SCHEMA = {
    "type": "object",
    "properties": {"files": {"type": "array", "items": FILE_DECISION}},
    "required": ["files"],
}

CARD_SCHEMA = {
    "type": "object",
    "properties": {
        "topic": {"type": "string"},
        "include": {"type": "array", "items": {"type": "string"}},
        "exclude": {"type": "array", "items": {"type": "string"}},
        "names": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {"name": {"type": "string"},
                               "variants": {"type": "array", "items": {"type": "string"}}},
                "required": ["name", "variants"],
            },
        },
        "odd_attached": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["topic", "include", "exclude", "names", "odd_attached"],
}

CARD_PROMPT = """Користувач надиктував або швидко написав розповідь до добірки файлів свого архіву.
Текст може бути коротким, з помилками й без розділових знаків — зрозумій, що він МАВ НА УВАЗІ.

РОЗПОВІДЬ:
\"\"\"{story}\"\"\"

РАЗОМ З РОЗПОВІДДЮ КОРИСТУВАЧ ДОДАВ ЦІ ФАЙЛИ (описи від моделі зору). Вони — головна підказка,
про що мова: розповідь пояснює саме їх. Серед них може випадково трапитися зайвий файл.
{attached}

Склади картку розповіді, спираючись і на текст, і на додані файли. Поверни ЛИШЕ JSON:
- topic: одним реченням, про що ця добірка (виправ помилки, розшифруй сленг)
- include: 4–10 конкретних видів файлів, які сюди НАЛЕЖАТЬ. Думай широко: якщо людина каже «це все вироби
  шкіряного виробництва», то сюди належить КОЖНЕ фото сумки, гаманця, ременя чи іншого шкіряного виробу,
  навіть якщо на фото не видно назви. Перелічи предмети, види фото (фотосесія, предметне фото, постер,
  макет, ескіз, скрін програми) і будь-що, прямо назване в розповіді.
- exclude: 2–5 видів файлів, які сюди НЕ належать, хоч і схожі (наприклад, вироби або логотипи ІНШИХ брендів
  з чужою назвою на бірці, випадкові фото без виробів)
- names: важливі назви з розповіді (бренди, люди, проєкти). Для кожної — variants: усі ймовірні написання:
  латиницею і кирилицею, з префіксом і без (by, @), з типовими помилками розпізнавання (напр. LEUS → byLEUS,
  Леус, ЛЕУС, L3US).
- odd_attached: id доданих файлів, які явно НЕ пасують до решти доданих і до розповіді (схоже, додані
  випадково). Якщо таких нема — порожній список."""

CLASSIFY_PROMPT = """Ти розбираєш особистий архів користувача. Він дав розповідь до добірки файлів,
з неї складено картку. Деякі файли належать до цієї добірки, деякі — ні.
Ти бачиш не самі зображення, а їхні описи від іншої моделі. Описи часто не називають бренду
й матеріалу — оцінюй за ПРЕДМЕТОМ і видом фото.

РОЗПОВІДЬ (як є): \"\"\"{story}\"\"\"

ФАЙЛИ, ЯКІ КОРИСТУВАЧ САМ ДОДАВ ДО РОЗПОВІДІ (приклади того, що належить):
{attached}

КАРТКА РОЗПОВІДІ:
Тема: {topic}
Належить: {include}
НЕ належить: {exclude}

ФАЙЛИ:
{files}

«Схожість з доданими» порахована окремою моделлю (CLIP) за самим зображенням: висока — файл
зовні схожий на додані (той самий предмет, стиль, зйомка), низька — зовсім інший.
Позначка [ЗГАДКА: …] означає, що в тексті файлу знайдено назву з розповіді — такий файл майже напевно належить.

Поверни ЛИШЕ JSON з полем files — для КОЖНОГО файлу:
- id
- related: true, якщо файл підходить під будь-який пункт «Належить» (навіть без назви бренду в описі);
  false, якщо підпадає під «НЕ належить» або не підходить ні під що. Відсутність назви бренду — НЕ причина відкинути.
  Чужа назва бренду на бірці — привід засумніватися, а не доказ зв'язку.
  Дата файлу сама по собі не доказ ні «за», ні «проти».
- reason: одне коротке речення: під який пункт картки підходить або чому ні
- new_title: людська назва файлу українською з урахуванням розповіді
- sphere: одна з: {spheres}"""


RECHECK_SCHEMA = {
    "type": "object",
    "properties": {
        "related": {"type": "boolean"},
        "brand_seen": {"type": "string"},
        "reason": {"type": "string"},
    },
    "required": ["related", "brand_seen", "reason"],
}

RECHECK_PROMPT = """Користувач збирає добірку файлів свого архіву.
Його розповідь: \"\"\"{story}\"\"\"
Тема добірки: {topic}
Належить: {include}
НЕ належить: {exclude}

Подивись на зображення уважно. Чи належить воно до цієї добірки?
Поверни ЛИШЕ JSON:
- related: true або false
- brand_seen: назва бренду/логотипу, яку видно на зображенні (бірка, напис, логотип); порожньо, якщо не видно
- reason: одне коротке речення українською — чому"""


NOTE_SCHEMA = {
    "type": "object",
    "properties": {
        "story_title": {"type": "string"},
        "story_period": {"type": ["string", "null"]},
        "note_markdown": {"type": "string"},
        "entities": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {"name": {"type": "string"}, "type": {"type": "string"}},
                "required": ["name", "type"],
            },
        },
    },
    "required": ["story_title", "story_period", "note_markdown", "entities"],
}

NOTE_PROMPT = """Ти ведеш особистий архів користувача. Користувач розповів історію.
Нижче — його розповідь і файли, які до неї віднесено (описи зображень і дати).

РОЗПОВІДЬ КОРИСТУВАЧА:
\"\"\"{story}\"\"\"

ФАЙЛИ ІСТОРІЇ:
{files}

Поверни ЛИШЕ JSON:
- story_title: коротка назва історії українською
- story_period: коли це було (рік, місяць, проміжок), якщо зрозуміло з розповіді або дат файлів; інакше null
- note_markdown: нотатка-історія українською у markdown: короткий виклад, ключові моменти списком. Посилайся на файли їхніми id у квадратних дужках, напр. [F3]. Не вигадуй фактів, яких нема в розповіді чи описах.
- entities: важливі сутності з розповіді (люди, персонажі, вироби, проєкти, татуювання, тварини, місця) з типом"""


# ---------- кеш ----------

def load_cache(folder):
    path = os.path.join(folder, CACHE_NAME)
    if os.path.exists(path):
        try:
            with open(path, encoding="utf-8") as f:
                return migrate_cache(json.load(f))
        except Exception:
            bad = path + ".broken"
            os.replace(path, bad)
            print(f"Кеш пошкоджено — збережено як {os.path.basename(bad)}, починаю з нуля.")
    return {}


def migrate_cache(cache):
    """Старі ключі опису містили розмір зображення («...|1600», «...|800»).
    Переводимо в новий формат: один запис на файл+модель, розмір — у самому записі."""
    for k in [k for k in cache if k.startswith("describe:") and "|" in k]:
        base, side = k.rsplit("|", 1)
        side = int(side) if side.isdigit() else 0
        old = cache.pop(k)
        cur = cache.get(base)
        if cur is None or cur.get("side", 0) < side:
            cache[base] = {"result": old, "side": side, "mode": "звичайний",
                           "prompt_v": 0, "degraded": None}
    return cache


def save_cache(folder, cache):
    """Атомарний запис: спершу у тимчасовий файл, потім підміна — Ctrl+C не зіпсує кеш."""
    path = os.path.join(folder, CACHE_NAME)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(cache, f, ensure_ascii=False, indent=2)
    os.replace(tmp, path)


_HASHES = {}


def cache_key(path, extra=""):
    """Ключ за ВМІСТОМ файлу (як ID у Скрині): не залежить від шляху, регістру літер,
    перейменування чи переміщення файлу."""
    if path not in _HASHES:
        h = hashlib.sha1()
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                h.update(chunk)
        _HASHES[path] = h.hexdigest()
    return f"{_HASHES[path]}|{extra}" if extra else _HASHES[path]


# ---------- розповідь ----------

def read_text_any(path):
    """Читає текстовий файл у будь-якому поширеному кодуванні (UTF-8, UTF-16 з Блокнота/PowerShell, cp1251)."""
    with open(path, "rb") as f:
        raw = f.read()
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")):
        return raw.decode("utf-16")
    for enc in ("utf-8-sig", "cp1251"):
        try:
            return raw.decode(enc)
        except UnicodeDecodeError:
            continue
    return raw.decode("utf-8", errors="replace")


def find_story(folder):
    """Шукає розповідь у корені папки: текст або голосове. Повертає (шлях, 'text'|'audio')."""
    names = sorted(os.listdir(folder))
    for n in names:
        if n.lower() in TEXT_STORY_NAMES:
            return os.path.join(folder, n), "text"
    for n in names:
        p = os.path.join(folder, n)
        if os.path.isfile(p) and os.path.splitext(n)[1].lower() in AUDIO_EXT:
            return p, "audio"
    for n in names:
        p = os.path.join(folder, n)
        if os.path.isfile(p) and n.lower().endswith(".txt"):
            return p, "text"
    return None, None


def transcribe(path, model_name, device, cache):
    key = "whisper:" + cache_key(path, model_name)
    if key in cache:
        print("  (текст розповіді взято з кешу)")
        return cache[key]
    try:
        from faster_whisper import WhisperModel  # type: ignore
    except ImportError:
        sys.exit("Для голосового потрібен faster-whisper:  pip install faster-whisper\n"
                 "Або поклади розповідь текстом у файл розповідь.txt")
    compute = "int8" if device == "cpu" else "int8_float32"
    print(f"  Завантаження Whisper ({model_name}, {device}) — перший раз качається з інтернету...")
    model = WhisperModel(model_name, device=device, compute_type=compute)
    segments, _info = model.transcribe(path, language="uk", vad_filter=True)
    text = " ".join(s.text.strip() for s in segments).strip()
    cache[key] = text
    return text


# ---------- зображення ----------

def find_images(folder):
    out = []
    for root, _dirs, files in os.walk(folder):
        for name in sorted(files):
            if os.path.splitext(name)[1].lower() in IMAGE_EXT:
                out.append(os.path.join(root, name))
    return out


def truth_of(path, folder):
    """'так'/'ні' з першої підпапки; None, якщо файл лежить деінде."""
    rel = os.path.relpath(path, folder)
    first = rel.split(os.sep)[0].lower()
    if first in ("так", "yes", "1"):
        return True
    if first in ("ні", "нi", "no", "0"):
        return False
    return None


DESCRIBE_PROMPT_V = 2  # збільшувати, коли змінюється DESCRIBE_PROMPT

NO_TEXT_NOTE = ("\nУВАГА: на зображенні багато тексту. НЕ переписуй його: visible_text — лише заголовок "
                "або перший рядок (до 100 символів). Опиши, що це за документ.")


def describe_once(host, model, path, side, timeout, no_text=False):
    body = {
        "model": model, "stream": False, "format": DESCRIBE_SCHEMA,
        "options": {"temperature": 0, "num_predict": 1024, "repeat_penalty": 1.15},
        "messages": [{"role": "user", "content": DESCRIBE_PROMPT + (NO_TEXT_NOTE if no_text else ""),
                      "images": [load_image_b64(path, side)]}],
    }
    payload = _post_chat(host, body, timeout)
    return json.loads(payload.get("message", {}).get("content", ""))


def describe(args, path, cache):
    """Опис зображення з кешем. Ключ — лише вміст файлу + модель (як ID у Скрині).
    Як саме зроблено опис (розмір, режим), записано в самому записі, а не в ключі,
    тому вдалий опис будь-якого варіанту не робиться повторно.

    Сходинки при збоях — від найкращої якості до гіршої:
      1. повний розмір, звичайний промпт;
      2. битий JSON (модель «захлинулась» текстом) → той самий розмір, промпт «не переписуй текст»;
      3. інший збій (впала Ollama, таймаут) → пауза, зменшене зображення.
    Записи 2–3 позначаються degraded; --retry-degraded пробує їх знову на повній якості.
    Повертає (результат, звідки: 'кеш' | 'новий' | 'новий-гірший')."""
    key = f"describe:{args.vision_model}:{cache_key(path)}"
    rec = cache.get(key)
    if rec is not None:
        if rec.get("degraded") is None:  # мігрований запис — оцінюємо тепер, коли знаємо max_side
            rec["degraded"] = rec.get("side", 0) < args.max_side
        if not (rec["degraded"] and args.retry_degraded):
            return rec["result"], "кеш"

    small = max(448, args.max_side // 2)
    steps = [("звичайний", args.max_side, False)]
    last_err = None
    while steps:
        mode, side, no_text = steps.pop(0)
        try:
            res = describe_once(args.host, args.vision_model, path, side, args.timeout, no_text)
            degraded = mode != "звичайний"
            if rec is not None and degraded:  # уже був гірший запис — новий не кращий
                return rec["result"], "кеш"
            cache[key] = {"result": res, "side": side, "mode": mode,
                          "prompt_v": DESCRIBE_PROMPT_V, "degraded": degraded}
            return res, ("новий-гірший" if degraded else "новий")
        except json.JSONDecodeError as e:
            last_err = e
            if not no_text:
                print("битий JSON → без тексту...", end=" ", flush=True)
                steps.insert(0, ("без тексту", side, True))
        except Exception as e:  # OllamaError, обрив з'єднання, таймаут
            last_err = e
            if side > small:
                print(f"збій ({type(e).__name__}) → менше зображення...", end=" ", flush=True)
                time.sleep(8)
                steps.insert(0, ("зменшене", small, no_text))
    if rec is not None:  # повтор не вдався — лишаємо старий запис
        return rec["result"], "кеш"
    raise last_err


def ollama_alive(host):
    import urllib.request
    try:
        urllib.request.urlopen(host.rstrip("/") + "/api/version", timeout=10).read()
        return True
    except Exception:
        return False


def unload(host, model):
    """Вивантажує модель з відеопам'яті, щоб звільнити місце для наступної."""
    import urllib.request
    try:
        req = urllib.request.Request(
            host.rstrip("/") + "/api/generate",
            data=json.dumps({"model": model, "keep_alive": 0}).encode("utf-8"),
            headers={"Content-Type": "application/json"})
        urllib.request.urlopen(req, timeout=60).read()
    except Exception:
        pass


_TRANSLIT = str.maketrans({"а": "a", "б": "b", "в": "v", "г": "h", "ґ": "g", "д": "d", "е": "e", "є": "ie",
                            "ж": "zh", "з": "z", "и": "y", "і": "i", "ї": "i", "й": "i", "к": "k", "л": "l",
                            "м": "m", "н": "n", "о": "o", "п": "p", "р": "r", "с": "s", "т": "t", "у": "u",
                            "ф": "f", "х": "kh", "ц": "ts", "ч": "ch", "ш": "sh", "щ": "shch", "ь": "",
                            "ю": "iu", "я": "ia", "ы": "y", "э": "e", "ё": "io", "ъ": ""})


def norm_text(t):
    """Нижній регістр, кирилиця → латиниця, лише літери й цифри (L3US і leus лишаються різними — це варіанти)."""
    t = (t or "").lower().translate(_TRANSLIT)
    return "".join(ch for ch in t if ch.isalnum())


def name_hits(card, it):
    """Пошук назв з картки в тексті файлу — кодом, не моделлю."""
    hay = norm_text(f"{it['desc'].get('visible_text')} {it['desc'].get('description')}")
    hits = []
    for n in card.get("names", []):
        if not isinstance(n, dict):
            continue
        for v in [n.get("name", "")] + list(n.get("variants", [])):
            nv = norm_text(v)
            if len(nv) >= 3 and nv in hay:
                hits.append(n.get("name"))
                break
    return hits


def stream_chat(host, body, timeout, label):
    """Як _post_chat, але потоково: щосекунди показує, скільки токенів уже написано."""
    import urllib.request
    import urllib.error
    body = dict(body, stream=True)
    req = urllib.request.Request(host.rstrip("/") + "/api/chat",
                                 data=json.dumps(body).encode("utf-8"),
                                 headers={"Content-Type": "application/json"})
    parts, n, t0, last = [], 0, time.time(), 0.0
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            for raw in resp:
                if not raw.strip():
                    continue
                msg = json.loads(raw.decode("utf-8"))
                if msg.get("error"):
                    raise OllamaError(msg["error"])
                parts.append(msg.get("message", {}).get("content", ""))
                n += 1
                now = time.time()
                if now - last > 1 or msg.get("done"):
                    last = now
                    phase = "читає" if n <= 1 else f"пише: {n} токенів"
                    print(f"\r  {label}: {phase}, {now - t0:.0f} с   ", end="", flush=True)
                if msg.get("done"):
                    if msg.get("done_reason") == "length":
                        print("\n  ! відповідь обрізано (забракло контексту) — зменш --batch", end="")
                    break
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", "replace").strip()
        raise OllamaError(f"Ollama відповіла HTTP {e.code}: {detail or e.reason}") from None
    print()
    return "".join(parts)


def ask_text(args, prompt, schema, cache, label):
    """Запит до текстової моделі з кешем за текстом запиту і одним повтором при битому JSON."""
    key = "llm:" + args.text_model + ":" + hashlib.sha1(
        (prompt + json.dumps(schema, sort_keys=True) + str(args.ctx)).encode("utf-8")).hexdigest()
    if key in cache:
        print(f"  {label}: з кешу")
        return cache[key]
    body = {
        "model": args.text_model, "format": schema, "think": False,
        "options": {"temperature": 0, "num_ctx": args.ctx},
        "messages": [{"role": "user", "content": prompt}],
    }
    for attempt in (1, 2):
        try:
            text = stream_chat(args.host, body, args.timeout, label)
            res = json.loads(text)
            cache[key] = res
            return res
        except OllamaError as e:
            if "not found" in str(e).lower():
                sys.exit(f"\nМоделі {args.text_model} нема. Виконай:  ollama pull {args.text_model}")
            if "think" in str(e).lower() and "think" in body:
                body.pop("think")
                continue
            if attempt == 2:
                raise
            print(f"  збій ({e}), повтор...")
        except json.JSONDecodeError:
            if attempt == 2:
                sys.exit(f"\n{label}: модель двічі повернула битий JSON. Спробуй менші порції: --batch 10")
            print("  битий JSON, повтор...")
    raise RuntimeError("недосяжно")


# ---------- додані файли (опора), CLIP, друга перевірка ----------

def pick_attached(items, args):
    """Імітація «користувач додав файли до розповіді»: частина «так» + кілька зайвих з «ні».
    Решту «так» система має знайти сама. Вибір детермінований (--seed)."""
    import random
    rng = random.Random(args.seed)
    yes = [it for it in items if it["truth"] is True]
    no = [it for it in items if it["truth"] is False]
    if not yes:  # без розмітки так/ні — нема що імітувати
        return []
    k = max(1, round(len(yes) * args.attached_share))
    chosen = rng.sample(yes, min(k, len(yes))) + rng.sample(no, min(args.attached_noise, len(no)))
    for it in chosen:
        it["attached"] = True
    return sorted(chosen, key=lambda it: int(it["id"][1:]))


CLIP_MODEL = ("xlm-roberta-base-ViT-B-32", "laion5b_s13b_b90k")  # мультимовна: розуміє український текст


def clip_vectors(items, cache, folder):
    """Ембединги CLIP для всіх зображень (на процесорі, кеш за вмістом файлу). None, якщо CLIP не встановлено."""
    name, pre = CLIP_MODEL
    keys = {it["id"]: f"clip:{name}:{cache_key(it['path'])}" for it in items}
    missing = [it for it in items if keys[it["id"]] not in cache]
    if missing:
        try:
            import torch  # type: ignore
            import open_clip  # type: ignore
            from PIL import Image, ImageOps
        except ImportError:
            print("  CLIP не встановлено — крок схожості пропущено. Встановити: див. README (розділ CLIP).")
            return None
        print(f"  Завантаження CLIP ({name}) — перший раз качається ~1,5 ГБ...")
        torch.set_num_threads(max(1, os.cpu_count() or 1))
        model, _, preprocess = open_clip.create_model_and_transforms(name, pretrained=pre, device="cpu")
        model.eval()
        t0 = time.time()
        for n, it in enumerate(missing, 1):
            print(f"\r  CLIP: {n}/{len(missing)}", end="", flush=True)
            try:
                with Image.open(it["path"]) as im:
                    img = preprocess(ImageOps.exif_transpose(im).convert("RGB")).unsqueeze(0)
                with torch.no_grad():
                    v = model.encode_image(img)[0]
                v = v / v.norm()
                cache[keys[it["id"]]] = [round(float(x), 5) for x in v]
            except Exception as e:
                print(f"\n  ! CLIP не зміг обробити {it['id']}: {e}")
        print(f" ({time.time() - t0:.0f} с)")
        save_cache(folder, cache)
    return {it["id"]: cache[keys[it["id"]]] for it in items if keys[it["id"]] in cache}


def _dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def clip_scores(items, attached, vecs, odd_ids):
    """Схожість кожного файлу з доданими. Зайві додані (позначені карткою або явно не схожі на решту доданих)
    не враховуються. Оцінка = середнє двох найбільших схожостей (один випадковий збіг не вирішує)."""
    good = [a for a in attached if a["id"] in vecs and a["id"] not in odd_ids]
    # додані, що не схожі на інші додані, — підозрілі
    clip_odd = set()
    if len(good) >= 3:
        inner = {}
        for a in good:
            sims = sorted((_dot(vecs[a["id"]], vecs[b["id"]]) for b in good if b is not a), reverse=True)
            inner[a["id"]] = sum(sims[:2]) / len(sims[:2])
        med = sorted(inner.values())[len(inner) // 2]
        clip_odd = {i for i, v in inner.items() if v < med - 0.12}
        good = [a for a in good if a["id"] not in clip_odd]
    for it in items:
        if it["id"] not in vecs or not good:
            continue
        sims = sorted((_dot(vecs[it["id"]], vecs[a["id"]]) for a in good if a is not it), reverse=True)
        it["clip"] = round(sum(sims[:2]) / len(sims[:2]), 3)
    # рівні — за місцем серед недоданих (поки нема калібрування абсолютних порогів)
    rest = sorted((it for it in items if not it.get("attached") and "clip" in it), key=lambda it: -it["clip"])
    for r, it in enumerate(rest):
        q = r / max(1, len(rest))
        it["clip_level"] = "висока" if q < 0.3 else ("низька" if q >= 0.6 else "середня")
    for a in attached:
        if "clip" in a:
            a["clip_level"] = "висока"
    return clip_odd


def recheck(args, it, story_text, card, cache):
    """Друга перевірка: модель зору дивиться на саме зображення разом з розповіддю."""
    prompt = RECHECK_PROMPT.format(story=story_text, topic=card.get("topic", ""),
                                   include="; ".join(card.get("include", [])),
                                   exclude="; ".join(card.get("exclude", [])))
    key = (f"recheck:{args.vision_model}:{cache_key(it['path'])}:"
           f"{hashlib.sha1(prompt.encode('utf-8')).hexdigest()[:12]}")
    if key in cache:
        return cache[key], True
    for side in (args.max_side, max(448, args.max_side // 2)):
        try:
            body = {"model": args.vision_model, "stream": False, "format": RECHECK_SCHEMA,
                    "options": {"temperature": 0, "num_predict": 400, "repeat_penalty": 1.15},
                    "messages": [{"role": "user", "content": prompt,
                                  "images": [load_image_b64(it["path"], side)]}]}
            res = json.loads(_post_chat(args.host, body, args.timeout).get("message", {}).get("content", ""))
            cache[key] = res
            return res, False
        except Exception as e:
            err = e
            time.sleep(3)
    raise err


# ---------- звіт ----------

def _score(items, pick):
    """Рахунок лише по НЕдоданих файлах — їх система мала знайти сама."""
    xs = [it for it in items if not it.get("attached") and it["truth"] is not None]
    tp = sum(1 for it in xs if it["truth"] and pick(it))
    fn = sum(1 for it in xs if it["truth"] and not pick(it))
    fp = sum(1 for it in xs if not it["truth"] and pick(it))
    tn = len(xs) - tp - fn - fp
    return tp, fn, fp, tn


def write_outputs(folder, story_text, story_src, items, result, args, timings):
    has_truth = any(it["truth"] is not None for it in items)
    rel_of = {it["id"]: os.path.relpath(it["path"], folder).replace("\\", "/") for it in items}

    # історія.md
    note = result.get("note_markdown", "")
    for it in items:
        note = note.replace(f"[{it['id']}]", f"[{it['id']}]({rel_of[it['id']].replace(' ', '%20')})")
    md = [f"# {result.get('story_title', 'Історія')}", ""]
    if result.get("story_period"):
        md += [f"**Коли:** {result['story_period']}", ""]
    md += [note, "", "## Файли", ""]
    for it in items:
        if it["final"].get("related"):
            rel = rel_of[it["id"]]
            md.append(f"- **{it['final'].get('new_title') or it['id']}**"
                      f"{' (додано з розповіддю)' if it.get('attached') else ''} — `{rel}`")
            md.append(f"  ![]({rel.replace(' ', '%20')})")
    if result.get("entities"):
        md += ["", "## Сутності", ""]
        md += [f"- {e.get('name')} ({e.get('type')})" for e in result["entities"] if isinstance(e, dict)]
    md += ["", "## Розповідь (як є)", "", story_text]
    note_path = os.path.join(folder, "історія.md")
    with open(note_path, "w", encoding="utf-8") as f:
        f.write("\n".join(md))

    # рахунок по етапах
    scores = []
    odd = set(result.get("odd", {}).get("card", [])) | set(result.get("odd", {}).get("clip", []))
    if has_truth:
        stages = [("лише CLIP (висока схожість = так)", lambda it: it.get("clip_level") == "висока")
                  if any("clip_level" in it for it in items) else None,
                  ("текстова модель", lambda it: bool(it["llm"].get("related"))),
                  ("ПІДСУМОК (з другою перевіркою)", lambda it: bool(it["final"].get("related")))]
        for st in stages:
            if st is None:
                continue
            tp, fn, fp, tn = _score(items, st[1])
            scores.append(f"{st[0]}: правильно {tp + tn} з {tp + fn + fp + tn} · своє знайдено {tp} з {tp + fn}"
                          f" · приліплено чуже {fp}")
        att = [it for it in items if it.get("attached")]
        noise = [it for it in att if not it["truth"]]
        caught = [it for it in noise if not it["final"].get("related")]
        wrong = [it for it in att if it["truth"] and not it["final"].get("related")]
        scores.append(f"додані з розповіддю: {len(att)} (зайвих {len(noise)}) · зайвих помічено {len(caught)} з {len(noise)}"
                      f" · своїх доданих хибно відкинуто {len(wrong)}")

    def verdict(it):
        m, t = bool(it["final"].get("related")), it["truth"]
        if t is None:
            return ("", "так" if m else "ні")
        if m and t:
            return ("ok", "✔ віднесла правильно")
        if not m and not t:
            return ("ok", "✔ правильно відкинула")
        if m and not t:
            return ("bad", "✘ приліпила чуже")
        return ("bad", "✘ пропустила своє")

    rows = []
    order = sorted(items, key=lambda it: (not it.get("attached"), int(it["id"][1:])))
    for it in order:
        cls, txt = verdict(it)
        rel = rel_of[it["id"]]
        truth = "—" if it["truth"] is None else ("так" if it["truth"] else "ні")
        tags = []
        if it.get("attached"):
            tags.append("<span class='tag att'>ДОДАНО З РОЗПОВІДДЮ</span>")
            if it["id"] in odd:
                tags.append("<span class='tag'>помічено як зайвий</span>")
        if it.get("clip_level"):
            tags.append(f"<span class='tag'>CLIP: {it['clip_level']} ({it['clip']:.2f})</span>")
        if it.get("hits"):
            tags.append(f"<span class='tag'>назва: {html.escape(', '.join(it['hits']))}</span>")
        rc = ""
        if "recheck" in it:
            r = it["recheck"]
            rc = (f"<div class='small'><b>Друга перевірка</b> ({esc(r.get('why'))}): "
                  f"{'так' if r.get('related') else 'ні'} — {esc(r.get('reason'))}"
                  f"{' · бренд: ' + esc(r.get('brand_seen')) if r.get('brand_seen') else ''}</div>")
        rows.append(f"""
<tr class="{cls}">
 <td><a href="{html.escape(rel)}" target="_blank"><img src="{html.escape(rel)}" loading="lazy"></a>
     <div class="fname">{it['id']} · {html.escape(rel)}</div></td>
 <td><div class="verdict">{txt}</div> {' '.join(tags)}
     <div>Насправді: <b>{truth}</b> · текстова модель: <b>{'так' if it['llm'].get('related') else 'ні'}</b>
      · підсумок: <b>{'так' if it['final'].get('related') else 'ні'}</b></div>
     <div class="reason">{esc(it['llm'].get('reason'))}</div>{rc}
     <div class="title">{esc(it['llm'].get('new_title'))}</div>
     <div class="small">Сфера: {esc(it['llm'].get('sphere'))} · дата файлу: {esc(it['date'])} ({esc(it['date_src'])})</div>
     <div class="small">Опис моделі зору: {esc(it['desc'].get('description'))}</div>
 </td></tr>""")

    card = result.get("card", {})
    score = "".join(f"<div class='{'score' if 'ПІДСУМОК' in x else 'small'}'>{html.escape(x)}</div>" for x in scores)
    ents = ", ".join(html.escape(f"{e.get('name')} ({e.get('type')})")
                     for e in result.get("entities", []) if isinstance(e, dict)) or "—"
    note_html = html.escape(result.get("note_markdown", "")).replace("\n", "<br>")
    names = "; ".join(n.get("name", "") + " (" + ", ".join(n.get("variants", [])) + ")"
                      for n in card.get("names", []) if isinstance(n, dict))
    doc = f"""<!DOCTYPE html><html lang="uk"><head><meta charset="utf-8"><title>story-probe</title>
<style>
 body {{ font-family: system-ui, sans-serif; margin: 20px; background:#fafafa; color:#222; max-width: 1100px; }}
 .score {{ font-size: 20px; margin: 6px 0 16px; }}
 .box {{ background:#fff; border:1px solid #ddd; padding:12px 16px; margin-bottom:16px; }}
 table {{ border-collapse: collapse; width: 100%; }}
 td {{ border-bottom: 1px solid #ddd; padding: 10px; vertical-align: top; }}
 img {{ max-width: 220px; max-height: 220px; border:1px solid #ccc; }}
 .fname, .small {{ font-size: 12px; color:#777; word-break: break-all; }}
 .verdict {{ font-weight: 600; font-size: 16px; display:inline; }}
 .tag {{ font-size: 11px; background:#eee; border-radius:3px; padding:1px 5px; margin-left:4px; }}
 .tag.att {{ background:#dde8ff; }}
 .title {{ font-size: 16px; margin: 6px 0; }}
 .reason {{ color:#444; margin-top:4px; }}
 tr.ok > td {{ background:#effaf0; }} tr.bad > td {{ background:#fdecec; }}
</style></head><body>
<h1>{esc(result.get('story_title'))}</h1>
<div class="small">Моделі: зір — {html.escape(args.vision_model)}, текст — {html.escape(args.text_model)}
 · джерело розповіді: {html.escape(story_src)} · {timings}</div>
{score}
<div class="box"><b>Розповідь:</b><br>{html.escape(story_text)}</div>
<div class="box"><b>Картка розповіді</b> (як модель зрозуміла розповідь і додані файли):<br>
 <b>Тема:</b> {esc(card.get('topic'))}<br><b>Належить:</b> {html.escape('; '.join(card.get('include', [])))}<br>
 <b>Не належить:</b> {html.escape('; '.join(card.get('exclude', [])))}<br><b>Назви:</b> {html.escape(names)}</div>
<div class="box"><b>Нотатка від моделі</b> (повна — у історія.md):<br>{note_html}</div>
<div class="box"><b>Сутності:</b> {ents}<br><b>Коли:</b> {esc(result.get('story_period'))}</div>
<p class="small">Спершу — файли, додані з розповіддю; рахунок вгорі — лише по решті (тих, що система мала знайти сама).</p>
<table><tbody>{''.join(rows)}</tbody></table>
</body></html>"""
    report_path = os.path.join(folder, "story-probe-report.html")
    with open(report_path, "w", encoding="utf-8") as f:
        f.write(doc)
    with open(os.path.join(folder, "story-probe-result.json"), "w", encoding="utf-8") as f:
        json.dump({"story": story_text, "result": result, "scores": scores,
                   "files": [{k: v for k, v in it.items() if k != "path"} | {"path": it["path"]}
                             for it in items]}, f, ensure_ascii=False, indent=2)
    return report_path, note_path, scores


# ---------- головне ----------

def main():
    ap = argparse.ArgumentParser(description="Розповідь → історія + розмітка файлів")
    ap.add_argument("folder")
    ap.add_argument("--vision-model", default="qwen2.5vl:7b")
    ap.add_argument("--text-model", default="qwen3:8b")
    ap.add_argument("--host", default="http://localhost:11434")
    ap.add_argument("--whisper-model", default="large-v3-turbo",
                    help="large-v3-turbo (точніше) або small (швидше)")
    ap.add_argument("--whisper-device", default="cpu", help="cpu або cuda")
    ap.add_argument("--max-side", type=int, default=1600)
    ap.add_argument("--timeout", type=int, default=900)
    ap.add_argument("--ctx", type=int, default=12288, help="розмір контексту текстової моделі")
    ap.add_argument("--retry-degraded", action="store_true",
                    help="ще раз спробувати на повній якості файли, описані гірше (зменшені/без тексту)")
    ap.add_argument("--batch", type=int, default=20, help="скільки файлів розбирати за один запит")
    ap.add_argument("--attached-share", type=float, default=0.33,
                    help="яку частку «так» вважати доданими до розповіді (опора)")
    ap.add_argument("--attached-noise", type=int, default=1, help="скільки зайвих з «ні» «випадково» додано")
    ap.add_argument("--seed", type=int, default=1, help="який саме набір доданих (інше число — інший набір)")
    ap.add_argument("--no-clip", dest="clip", action="store_false", help="без схожості CLIP")
    ap.add_argument("--no-recheck", dest="recheck", action="store_false", help="без другої перевірки")
    ap.add_argument("--no-open", action="store_true")
    args = ap.parse_args()

    folder = os.path.abspath(args.folder)
    if not os.path.isdir(folder):
        sys.exit(f"Папку не знайдено: {folder}")
    cache = load_cache(folder)
    n_desc = sum(1 for k in cache if k.startswith("describe:"))
    n_bad = sum(1 for k, v in cache.items() if k.startswith("describe:") and isinstance(v, dict)
                and (v.get("degraded") or (v.get("degraded") is None and v.get("side", 0) < args.max_side)))
    print(f"У кеші вже {n_desc} описів зображень ({CACHE_NAME})"
          + (f", з них {n_bad} гіршої якості (повторити: --retry-degraded)." if n_bad else "."))
    t_start = time.time()

    # 1. розповідь
    story_path, story_kind = find_story(folder)
    if not story_path:
        sys.exit("У корені папки нема розповіді: поклади голосове (.ogg/.m4a/.mp3/.wav) або розповідь.txt")
    print(f"Розповідь: {os.path.basename(story_path)}")
    if story_kind == "audio":
        story_text = transcribe(story_path, args.whisper_model, args.whisper_device, cache)
        save_cache(folder, cache)
        print(f"  Розпізнано: {story_text[:200]}{'...' if len(story_text) > 200 else ''}")
    else:
        story_text = read_text_any(story_path).strip()
    if not story_text:
        sys.exit("Розповідь порожня.")
    t_story = time.time()

    # 2. описи зображень
    # впорядковуємо за датою файлу, щоб «так» і «ні» перемішалися природно
    paths = sorted(find_images(folder), key=lambda p: (file_date(p)[0], os.path.basename(p)))
    if not paths:
        sys.exit("Нема зображень (jpg, png, webp, bmp) у папці та підпапках.")
    print(f"\nОпис зображень ({len(paths)} шт., модель {args.vision_model}):")
    items = []
    for i, p in enumerate(paths, 1):
        print(f"  [{i}/{len(paths)}] {os.path.relpath(p, folder)} ...", end=" ", flush=True)
        t0 = time.time()
        desc = None
        try:
            desc, how = describe(args, p, cache)
            print({"кеш": "з кешу", "новий": f"ok ({time.time() - t0:.0f} с)",
                   "новий-гірший": f"ok, гірша якість ({time.time() - t0:.0f} с)"}[how])
        except Exception as e:
            if not ollama_alive(args.host):
                save_cache(folder, cache)
                sys.exit("\n\nOllama не відповідає (схоже, вимкнулася). Запусти Ollama з меню «Пуск», "
                         "перевір `ollama ps` і запусти скрипт знову — готові описи візьмуться з кешу.")
            print(f"пропущено: {e}")
        if desc is None:
            desc = {"kind": "інше", "description": "(не вдалося описати)", "visible_text": ""}
        save_cache(folder, cache)
        d, src = file_date(p)
        items.append({"id": f"F{i}", "path": p, "truth": truth_of(p, folder),
                      "desc": desc, "date": d, "date_src": src})
    t_desc = time.time()
    unload(args.host, args.vision_model)

    # 3. додані до розповіді файли (опора)
    attached = pick_attached(items, args)
    if attached:
        print(f"\nДодані до розповіді (імітація): {', '.join(a['id'] for a in attached)} "
              f"— {sum(1 for a in attached if a['truth'])} з «так», {sum(1 for a in attached if not a['truth'])} зайвих з «ні»")

    def line(it, short=False):
        mark = f" [ЗГАДКА: {', '.join(it['hits'])}]" if it.get("hits") else ""
        sim = f" схожість з доданими: {it['clip_level']} ({it['clip']:.2f});" if it.get("clip_level") and not short else ""
        return (f"[{it['id']}]{mark}{sim} тип: {it['desc'].get('kind')}; дата файлу: {it['date']}; "
                f"опис: {it['desc'].get('description')}; текст на зображенні: {it['desc'].get('visible_text') or '—'}")

    attached_txt = "\n".join(line(a, short=True) for a in attached) or "(нічого не додано)"

    # 4. картка розповіді
    print(f"\nКартка розповіді (модель {args.text_model}):")
    card = ask_text(args, CARD_PROMPT.format(story=story_text, attached=attached_txt), CARD_SCHEMA, cache, "картка")
    save_cache(folder, cache)
    names_txt = "; ".join(n.get("name", "") + " (" + ", ".join(n.get("variants", [])) + ")"
                          for n in card.get("names", []) if isinstance(n, dict))
    print(f"  Тема: {card.get('topic')}\n  Належить: {'; '.join(card.get('include', []))}"
          f"\n  Не належить: {'; '.join(card.get('exclude', []))}\n  Назви: {names_txt}")
    att_ids = {a["id"] for a in attached}
    card_odd = {i for i in card.get("odd_attached", []) if i in att_ids}
    for it in items:
        it["hits"] = name_hits(card, it)
    print(f"  Згадки назв (кодом): {sum(1 for it in items if it['hits'])} файлів"
          + (f"\n  Модель вважає випадково доданими: {', '.join(sorted(card_odd))}" if card_odd else ""))

    # 5. схожість CLIP
    clip_odd = set()
    if args.clip and attached:
        print("\nСхожість зображень (CLIP, процесор):")
        vecs = clip_vectors(items, cache, folder)
        if vecs:
            clip_odd = clip_scores(items, attached, vecs, card_odd)
            if clip_odd:
                print(f"  Не схожі на решту доданих: {', '.join(sorted(clip_odd))}")
    odd_ids = card_odd | clip_odd

    # 6. розбір текстовою моделлю — лише недодані файли
    rest = [it for it in items if not it.get("attached")]
    batches = [rest[i:i + args.batch] for i in range(0, len(rest), args.batch)]
    print(f"\nРозбір (модель {args.text_model}), порцій: {len(batches)} по ≤{args.batch} файлів")
    decisions = {}
    for n, chunk in enumerate(batches, 1):
        prompt = CLASSIFY_PROMPT.format(story=story_text, attached=attached_txt, topic=card.get("topic", ""),
                                        include="; ".join(card.get("include", [])),
                                        exclude="; ".join(card.get("exclude", [])),
                                        files="\n".join(line(it) for it in chunk), spheres=", ".join(SPHERES))
        res = ask_text(args, prompt, CLASSIFY_SCHEMA, cache, f"порція {n}/{len(batches)}")
        save_cache(folder, cache)
        for f in res.get("files", []):
            if isinstance(f, dict) and f.get("id"):
                decisions[f["id"]] = f
        missed = [it["id"] for it in chunk if it["id"] not in decisions]
        if missed:
            print(f"    модель пропустила: {', '.join(missed)}")
    for it in items:
        if it.get("attached"):
            it["llm"] = {"id": it["id"], "related": True, "reason": "додано користувачем до розповіді",
                         "new_title": "", "sphere": ""}
        else:
            it["llm"] = decisions.get(it["id"], {"id": it["id"], "related": False,
                                                 "reason": "модель пропустила цей файл", "new_title": "", "sphere": ""})
    t_llm = time.time()
    unload(args.host, args.text_model)

    # 7. друга перевірка моделлю зору — лише сумнівні
    doubtful = []
    for it in items:
        lvl, yes = it.get("clip_level"), bool(it["llm"].get("related"))
        if it.get("attached"):
            if it["id"] in odd_ids:
                doubtful.append((it, "доданий, але не пасує до решти"))
        elif yes and lvl == "низька":
            doubtful.append((it, "текст каже «так», зображення не схоже"))
        elif not yes and lvl == "висока":
            doubtful.append((it, "текст каже «ні», зображення схоже"))
        elif yes and not it["hits"] and lvl is None:
            doubtful.append((it, "«так» без назви й без CLIP"))
    if args.recheck and doubtful:
        print(f"\nДруга перевірка (модель {args.vision_model}), сумнівних: {len(doubtful)}")
        for n, (it, why) in enumerate(doubtful, 1):
            print(f"  [{n}/{len(doubtful)}] {it['id']} ({why}) ...", end=" ", flush=True)
            try:
                r, cached = recheck(args, it, story_text, card, cache)
                save_cache(folder, cache)
                it["recheck"] = dict(r, why=why)
                print(("з кешу: " if cached else "") + ("так" if r.get("related") else "ні")
                      + (f", бренд: {r.get('brand_seen')}" if r.get("brand_seen") else ""))
            except Exception as e:
                print(f"збій: {e}")
        unload(args.host, args.vision_model)
    t_rc = time.time()

    # підсумкове рішення
    for it in items:
        final = dict(it["llm"])
        if "recheck" in it:
            final["related"] = bool(it["recheck"].get("related"))
            final["reason"] = f"друга перевірка: {it['recheck'].get('reason')}"
        it["final"] = final

    # 8. нотатка
    story_files = [it for it in items if it["final"].get("related")]
    prompt = NOTE_PROMPT.format(story=story_text,
                                files="\n".join(line(it, short=True) for it in story_files) or "(жодного файлу)")
    note = ask_text(args, prompt, NOTE_SCHEMA, cache, "нотатка")
    save_cache(folder, cache)
    result = dict(note, files=[it["final"] for it in items], card=card,
                  odd={"card": sorted(card_odd), "clip": sorted(clip_odd)})
    t_end = time.time()

    timings = (f"розповідь {t_story - t_start:.0f} с · описи {t_desc - t_story:.0f} с · "
               f"розбір {t_llm - t_desc:.0f} с · друга перевірка {t_rc - t_llm:.0f} с · нотатка {t_end - t_rc:.0f} с")
    report, note, scores = write_outputs(folder, story_text, os.path.basename(story_path), items, result, args, timings)

    print(f"\nІсторія: {result.get('story_title')}")
    for line_ in scores:
        print("  " + line_)
    print(f"Звіт: {report}\nНотатка: {note}")
    if not args.no_open:
        try:
            if hasattr(os, "startfile"):
                os.startfile(report)
            else:
                import webbrowser
                webbrowser.open("file://" + report)
        except Exception as e:
            print(f"Не вдалося відкрити звіт: {e}")


if __name__ == "__main__":
    main()
