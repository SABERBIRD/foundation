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
- visible_text: текст, який видно на зображенні, як є (коротко; порожньо, якщо тексту нема)
Нічого не вигадуй."""

STORY_SCHEMA = {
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
        "files": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "related": {"type": "boolean"},
                    "reason": {"type": "string"},
                    "new_title": {"type": "string"},
                    "sphere": {"type": "string", "enum": SPHERES},
                },
                "required": ["id", "related", "reason", "new_title", "sphere"],
            },
        },
    },
    "required": ["story_title", "story_period", "note_markdown", "entities", "files"],
}

STORY_PROMPT = """Ти ведеш особистий архів користувача. Користувач розповів історію.
Нижче — його розповідь і список файлів з архіву (описи зображень, зроблені іншою моделлю, і дати файлів).
Частина файлів стосується розповіді, частина — ні. Твоє завдання — розібратися.

РОЗПОВІДЬ КОРИСТУВАЧА:
\"\"\"{story}\"\"\"

ФАЙЛИ:
{files}

Поверни ЛИШЕ JSON:
- story_title: коротка назва історії українською
- story_period: коли це було (рік, місяць, проміжок), якщо зрозуміло з розповіді або дат файлів; інакше null
- note_markdown: нотатка-історія українською у markdown: короткий виклад, ключові моменти списком. Посилайся на файли їхніми id у квадратних дужках, напр. [F3]. Не вигадуй фактів, яких нема в розповіді чи описах.
- entities: важливі сутності з розповіді (люди, персонажі, вироби, проєкти, татуювання, тварини, місця) з типом
- files: для КОЖНОГО файлу зі списку:
    - id
    - related: true, якщо файл стосується цієї розповіді; false — якщо ні. Не приєднуй файл лише тому, що він приблизно того ж часу — потрібен зміст.
    - reason: одне речення — чому так вирішив
    - new_title: нова людська назва файлу українською з урахуванням контексту розповіді (для непов'язаних — просто назва за описом)
    - sphere: одна з: {spheres}

Пам'ятай: слова користувача важливіші за описи моделі. Якщо опис суперечить розповіді — вір розповіді."""


# ---------- кеш ----------

def load_cache(folder):
    path = os.path.join(folder, CACHE_NAME)
    if os.path.exists(path):
        try:
            with open(path, encoding="utf-8") as f:
                return json.load(f)
        except Exception:
            bad = path + ".broken"
            os.replace(path, bad)
            print(f"Кеш пошкоджено — збережено як {os.path.basename(bad)}, починаю з нуля.")
    return {}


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
    return f"{_HASHES[path]}|{extra}"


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


def describe(host, model, path, max_side, timeout, cache):
    key = "describe:" + model + ":" + cache_key(path, str(max_side))
    if key in cache:
        return cache[key], True
    body = {
        "model": model, "stream": False, "format": DESCRIBE_SCHEMA,
        "options": {"temperature": 0},
        "messages": [{"role": "user", "content": DESCRIBE_PROMPT,
                      "images": [load_image_b64(path, max_side)]}],
    }
    payload = _post_chat(host, body, timeout)
    res = json.loads(payload.get("message", {}).get("content", ""))
    cache[key] = res
    return res, False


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


# ---------- звіт ----------

def write_outputs(folder, story_text, story_src, items, result, args, timings):
    by_id = {f.get("id"): f for f in result.get("files", []) if isinstance(f, dict)}
    for it in items:
        it["model"] = by_id.get(it["id"], {"related": False, "reason": "модель пропустила цей файл",
                                           "new_title": "", "sphere": ""})

    # точність
    tp = sum(1 for it in items if it["truth"] is True and it["model"].get("related"))
    fn = sum(1 for it in items if it["truth"] is True and not it["model"].get("related"))
    fp = sum(1 for it in items if it["truth"] is False and it["model"].get("related"))
    tn = sum(1 for it in items if it["truth"] is False and not it["model"].get("related"))
    has_truth = any(it["truth"] is not None for it in items)

    # історія.md
    note = result.get("note_markdown", "")
    for it in items:
        rel = os.path.relpath(it["path"], folder).replace("\\", "/")
        note = note.replace(f"[{it['id']}]", f"[{it['id']}]({rel.replace(' ', '%20')})")
    related = [it for it in items if it["model"].get("related")]
    md = [f"# {result.get('story_title', 'Історія')}", ""]
    if result.get("story_period"):
        md += [f"**Коли:** {result['story_period']}", ""]
    md += [note, "", "## Файли", ""]
    for it in related:
        rel = os.path.relpath(it["path"], folder).replace("\\", "/")
        md.append(f"- **{it['model'].get('new_title') or it['id']}** — `{rel}`")
        md.append(f"  ![]({rel.replace(' ', '%20')})")
    if result.get("entities"):
        md += ["", "## Сутності", ""]
        md += [f"- {e.get('name')} ({e.get('type')})" for e in result["entities"] if isinstance(e, dict)]
    md += ["", "## Розповідь (як є)", "", story_text]
    note_path = os.path.join(folder, "історія.md")
    with open(note_path, "w", encoding="utf-8") as f:
        f.write("\n".join(md))

    # HTML
    def verdict(it):
        m = bool(it["model"].get("related"))
        t = it["truth"]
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
    for it in items:
        cls, txt = verdict(it)
        rel = os.path.relpath(it["path"], folder).replace("\\", "/")
        truth = "—" if it["truth"] is None else ("так" if it["truth"] else "ні")
        rows.append(f"""
<tr class="{cls}">
 <td><a href="{html.escape(rel)}" target="_blank"><img src="{html.escape(rel)}" loading="lazy"></a>
     <div class="fname">{it['id']} · {html.escape(rel)}</div></td>
 <td><div class="verdict">{txt}</div>
     <div>Насправді: <b>{truth}</b> · модель: <b>{'так' if it['model'].get('related') else 'ні'}</b></div>
     <div class="reason">{esc(it['model'].get('reason'))}</div>
     <div class="title">{esc(it['model'].get('new_title'))}</div>
     <div class="small">Сфера: {esc(it['model'].get('sphere'))} · дата файлу: {esc(it['date'])} ({esc(it['date_src'])})</div>
     <div class="small">Опис моделі зору: {esc(it['desc'].get('description'))}</div>
 </td></tr>""")

    score = ""
    if has_truth:
        total = tp + fn + fp + tn
        score = (f"<div class='score'>Правильно: <b>{tp + tn} з {total}</b> · "
                 f"своє знайдено: {tp} з {tp + fn} · пропущено своє: {fn} · "
                 f"приліплено чуже: {fp}</div>")
    ents = ", ".join(html.escape(f"{e.get('name')} ({e.get('type')})")
                     for e in result.get("entities", []) if isinstance(e, dict)) or "—"
    note_html = html.escape(result.get("note_markdown", "")).replace("\n", "<br>")
    doc = f"""<!DOCTYPE html><html lang="uk"><head><meta charset="utf-8"><title>story-probe</title>
<style>
 body {{ font-family: system-ui, sans-serif; margin: 20px; background:#fafafa; color:#222; max-width: 1100px; }}
 .score {{ font-size: 20px; margin: 10px 0 16px; }}
 .box {{ background:#fff; border:1px solid #ddd; padding:12px 16px; margin-bottom:16px; }}
 table {{ border-collapse: collapse; width: 100%; }}
 td {{ border-bottom: 1px solid #ddd; padding: 10px; vertical-align: top; }}
 img {{ max-width: 220px; max-height: 220px; border:1px solid #ccc; }}
 .fname, .small {{ font-size: 12px; color:#777; word-break: break-all; }}
 .verdict {{ font-weight: 600; font-size: 16px; }}
 .title {{ font-size: 16px; margin: 6px 0; }}
 .reason {{ color:#444; margin-top:4px; }}
 tr.ok > td {{ background:#effaf0; }} tr.bad > td {{ background:#fdecec; }}
</style></head><body>
<h1>{esc(result.get('story_title'))}</h1>
<div class="small">Моделі: зір — {html.escape(args.vision_model)}, текст — {html.escape(args.text_model)}
 · джерело розповіді: {html.escape(story_src)} · {timings}</div>
{score}
<div class="box"><b>Розповідь:</b><br>{html.escape(story_text)}</div>
<div class="box"><b>Нотатка від моделі</b> (повна — у історія.md):<br>{note_html}</div>
<div class="box"><b>Сутності:</b> {ents}<br><b>Коли:</b> {esc(result.get('story_period'))}</div>
<table><tbody>{''.join(rows)}</tbody></table>
</body></html>"""
    report_path = os.path.join(folder, "story-probe-report.html")
    with open(report_path, "w", encoding="utf-8") as f:
        f.write(doc)
    with open(os.path.join(folder, "story-probe-result.json"), "w", encoding="utf-8") as f:
        json.dump({"story": story_text, "result": result,
                   "files": [{k: v for k, v in it.items() if k != "path"} | {"path": it["path"]}
                             for it in items]}, f, ensure_ascii=False, indent=2)
    return report_path, note_path, has_truth, (tp, fn, fp, tn)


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
    ap.add_argument("--no-open", action="store_true")
    args = ap.parse_args()

    folder = os.path.abspath(args.folder)
    if not os.path.isdir(folder):
        sys.exit(f"Папку не знайдено: {folder}")
    cache = load_cache(folder)
    n_desc = sum(1 for k in cache if k.startswith("describe:"))
    print(f"У кеші вже {n_desc} описів зображень ({CACHE_NAME}).")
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
        # при збої (впала Ollama, обірвалось з'єднання) — пауза і повтор зі зменшеним зображенням
        for attempt, side in enumerate((args.max_side, max(448, args.max_side // 2)), 1):
            try:
                desc, cached = describe(args.host, args.vision_model, p, side, args.timeout, cache)
                print("з кешу" if cached else f"ok ({time.time() - t0:.0f} с)")
                break
            except Exception as e:  # OllamaError, ConnectionResetError, таймаут, битий JSON...
                if attempt == 2 and not ollama_alive(args.host):
                    save_cache(folder, cache)
                    sys.exit("\n\nOllama не відповідає (схоже, вимкнулася). Запусти Ollama з меню «Пуск», "
                             "перевір `ollama ps` і запусти скрипт знову — готові описи візьмуться з кешу.")
                if attempt == 1:
                    print(f"збій ({type(e).__name__}), повтор...", end=" ", flush=True)
                    time.sleep(8)
                else:
                    print(f"пропущено: {e}")
        if desc is None:
            desc = {"kind": "інше", "description": "(не вдалося описати)", "visible_text": ""}
        save_cache(folder, cache)
        d, src = file_date(p)
        items.append({"id": f"F{i}", "path": p, "truth": truth_of(p, folder),
                      "desc": desc, "date": d, "date_src": src})
    t_desc = time.time()
    unload(args.host, args.vision_model)

    # 3. розбір розповіді
    files_txt = "\n".join(
        f"[{it['id']}] тип: {it['desc'].get('kind')}; дата файлу: {it['date']} ({it['date_src']}); "
        f"опис: {it['desc'].get('description')}; текст на зображенні: {it['desc'].get('visible_text') or '—'}"
        for it in items)
    prompt = STORY_PROMPT.format(story=story_text, files=files_txt, spheres=", ".join(SPHERES))
    print(f"\nРозбір розповіді (модель {args.text_model}) ...", end=" ", flush=True)
    body = {
        "model": args.text_model, "stream": False, "format": STORY_SCHEMA, "think": False,
        "options": {"temperature": 0, "num_ctx": args.ctx},
        "messages": [{"role": "user", "content": prompt}],
    }
    try:
        payload = _post_chat(args.host, body, args.timeout)
    except OllamaError as e:
        if "not found" in str(e).lower():
            sys.exit(f"\nМоделі {args.text_model} нема. Виконай:  ollama pull {args.text_model}")
        body.pop("think", None)
        payload = _post_chat(args.host, body, args.timeout)
    result = json.loads(payload.get("message", {}).get("content", ""))
    t_llm = time.time()
    print(f"ok ({t_llm - t_desc:.0f} с)")

    timings = (f"розповідь {t_story - t_start:.0f} с · описи {t_desc - t_story:.0f} с · "
               f"розбір {t_llm - t_desc:.0f} с")
    report, note, has_truth, (tp, fn, fp, tn) = write_outputs(
        folder, story_text, os.path.basename(story_path), items, result, args, timings)

    print(f"\nІсторія: {result.get('story_title')}")
    if has_truth:
        print(f"Правильно {tp + tn} з {tp + fn + fp + tn}: своє знайдено {tp}/{tp + fn}, "
              f"пропущено {fn}, приліплено чуже {fp}")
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
