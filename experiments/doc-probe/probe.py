"""
doc-probe: перевірка гіпотези «локальна vision-модель розуміє мої документи».

Проходить по папці з фото/сканами, віддає кожне зображення моделі в Ollama,
просить структурований JSON і складає HTML-звіт: прев'ю + що модель зрозуміла.

Залежності: лише стандартна бібліотека Python 3.9+.
Опційно Pillow (pip install pillow) — тоді великі фото зменшуються перед
відправкою, і обробка йде помітно швидше.

Запуск:
    python probe.py "D:\\Тест документи"
    python probe.py "D:\\Тест документи" --model qwen2.5vl:7b --limit 10
"""

import argparse
import base64
import html
import io
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
import webbrowser
from datetime import datetime

IMAGE_EXT = {".jpg", ".jpeg", ".png", ".webp", ".bmp"}

DEFAULT_SPHERES = ["Медицина", "Житло", "Авто", "Фінанси", "Робота", "Освіта",
                   "Документи особи", "Покупки", "Ігри та розваги", "Хобі",
                   "Спілкування", "Подорожі", "Особисте", "Інше"]

SPHERES_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "spheres.txt")


def load_spheres():
    """Список сфер з spheres.txt (одна на рядок). Якщо файлу нема — створює зі стандартним списком."""
    if not os.path.exists(SPHERES_FILE):
        with open(SPHERES_FILE, "w", encoding="utf-8") as f:
            f.write("# Сфери для класифікації — одна на рядок. Редагуй як хочеш.\n")
            f.write("\n".join(DEFAULT_SPHERES) + "\n")
    with open(SPHERES_FILE, encoding="utf-8-sig") as f:
        items = [ln.strip() for ln in f if ln.strip() and not ln.strip().startswith("#")]
    if "Інше" not in items:
        items.append("Інше")
    return items


SPHERES = load_spheres()

SCHEMA = {
    "type": "object",
    "properties": {
        "kind": {"type": "string",
                 "enum": ["документ", "чек", "фото", "скріншот", "листівка", "інше"]},
        "title": {"type": "string"},
        "date": {"type": ["string", "null"]},
        "organization": {"type": ["string", "null"]},
        "names": {"type": "array", "items": {"type": "string"}},
        "sphere": {"type": "string", "enum": SPHERES},
        "identifiers": {"type": "array", "items": {"type": "string"}},
        "summary": {"type": "string"},
        "languages": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["kind", "title", "date", "organization", "names", "sphere",
                 "identifiers", "summary", "languages"],
}

PROMPT = """Ти розбираєш особистий архів. Подивись на зображення і поверни ЛИШЕ JSON.

Поля:
- kind: що це (документ, чек, фото, скріншот, листівка, інше)
- title: коротка людська назва українською, напр. «Висновок травматолога — ліва нога», «Чек АТБ», «Скріншот гри — таблиця рахунку»
- date: дата, яку ВИДНО на самому зображенні (у тексті документа, на екрані), у форматі РРРР-ММ-ДД; якщо не видно — null
- organization: установа/компанія, якщо є; інакше null
- names: імена, прізвища або нікнейми, які написані на зображенні, точно як написано (може бути порожньо)
- sphere: одна з: """ + ", ".join(SPHERES) + """
- identifiers: номери документів, що можуть пов'язати документи між собою (номер авто, полісу, справи, договору, рахунку, телефону). Не вигадуй.
- summary: 1–2 речення українською, про що це
- languages: УСІ мови тексту, який видно на зображенні, кодами: uk, ru, en, de тощо. Визначай за самим текстом, а не за мовою цього запиту. Якщо тексту нема — порожній список.

Назви ігор, програм, сайтів пиши лише якщо їх прямо видно або ти точно впізнав; інакше описуй загально («шутер», «месенджер»).
Якщо чогось не видно — null або порожній список. Нічого не вигадуй."""


def load_image_b64(path, max_side):
    """Читає зображення; якщо є Pillow — зменшує до max_side по більшій стороні."""
    with open(path, "rb") as f:
        data = f.read()
    try:
        from PIL import Image, ImageOps  # type: ignore
        img = Image.open(io.BytesIO(data))
        img = ImageOps.exif_transpose(img)
        if max(img.size) > max_side:
            img.thumbnail((max_side, max_side))
        if img.mode not in ("RGB", "L"):
            img = img.convert("RGB")
        buf = io.BytesIO()
        img.save(buf, format="JPEG", quality=90)
        data = buf.getvalue()
    except ImportError:
        pass
    except Exception as e:  # пошкоджений файл тощо — шлемо як є
        print(f"  ! Pillow не зміг обробити {path}: {e}", file=sys.stderr)
    return base64.b64encode(data).decode("ascii")


class OllamaError(Exception):
    pass


def _post_chat(host, body, timeout):
    req = urllib.request.Request(
        host.rstrip("/") + "/api/chat",
        data=json.dumps(body).encode("utf-8"),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        # Ollama працює, але повернула помилку — показуємо її текст
        detail = e.read().decode("utf-8", "replace").strip()
        raise OllamaError(f"Ollama відповіла HTTP {e.code}: {detail or e.reason}") from None


FILENAME_DATE = re.compile(r"(?<!\d)(20\d{2}|19\d{2})[-_.]?(0[1-9]|1[0-2])[-_.]?(0[1-9]|[12]\d|3[01])(?!\d)")


def file_date(path):
    """Дата файлу без моделі: EXIF → назва файлу → дата зміни. Повертає (дата, джерело)."""
    try:
        from PIL import Image  # type: ignore
        with Image.open(path) as img:
            exif = img.getexif()
            raw = exif.get_ifd(0x8769).get(36867) or exif.get(306)
        if raw:
            d = str(raw).strip()[:10].replace(":", "-")
            if re.match(r"\d{4}-\d{2}-\d{2}$", d) and not d.startswith("0000"):
                return d, "EXIF"
    except Exception:
        pass
    m = FILENAME_DATE.search(os.path.basename(path))
    if m:
        return f"{m.group(1)}-{m.group(2)}-{m.group(3)}", "назва файлу"
    ts = os.path.getmtime(path)
    return datetime.fromtimestamp(ts).strftime("%Y-%m-%d"), "дата зміни файлу"


def ask_model(host, model, image_b64, timeout):
    body = {
        "model": model,
        "stream": False,
        "format": SCHEMA,
        "options": {"temperature": 0},
        "messages": [{"role": "user", "content": PROMPT, "images": [image_b64]}],
    }
    try:
        payload = _post_chat(host, body, timeout)
    except OllamaError as first:
        # Деякі версії/моделі не приймають складну JSON-схему — пробуємо простий JSON-режим
        body["format"] = "json"
        try:
            payload = _post_chat(host, body, timeout)
        except OllamaError as second:
            raise OllamaError(f"{first} | повтор без схеми: {second}") from None
    content = payload.get("message", {}).get("content", "")
    return json.loads(content)


def find_images(folder):
    for root, _dirs, files in os.walk(folder):
        for name in sorted(files):
            if os.path.splitext(name)[1].lower() in IMAGE_EXT:
                yield os.path.join(root, name)


def esc(v):
    if v is None or v == []:
        return '<span class="none">—</span>'
    if isinstance(v, list):
        return ", ".join(html.escape(str(x)) for x in v)
    return html.escape(str(v))


def write_report(results, out_path, model):
    out_dir = os.path.dirname(os.path.abspath(out_path))
    rows = []
    for r in results:
        rel = os.path.relpath(r["file"], out_dir).replace("\\", "/")
        res = r.get("result") or {}
        err = r.get("error")
        rows.append(f"""
<tr class="{'low' if err else ''}">
  <td><a href="{html.escape(rel)}" target="_blank"><img src="{html.escape(rel)}" loading="lazy"></a>
      <div class="fname">{html.escape(os.path.basename(r['file']))}</div></td>
  <td>{('<b class="err">Помилка: ' + html.escape(err) + '</b>') if err else ''}
    <div class="title">{esc(res.get('title'))}</div>
    <table class="kv">
      <tr><th>Тип</th><td>{esc(res.get('kind'))}</td></tr>
      <tr><th>Сфера</th><td>{esc(res.get('sphere'))}</td></tr>
      <tr><th>Дата на зображенні</th><td>{esc(res.get('date'))}</td></tr>
      <tr><th>Дата файлу</th><td>{esc(r.get('file_date'))} <span class="src">({esc(r.get('file_date_source'))})</span></td></tr>
      <tr><th>Організація</th><td>{esc(res.get('organization'))}</td></tr>
      <tr><th>Згадані імена</th><td>{esc(res.get('names'))}</td></tr>
      <tr><th>Номери документів</th><td>{esc(res.get('identifiers'))}</td></tr>
      <tr><th>Мови</th><td>{esc(res.get('languages'))}</td></tr>
    </table>
    <div class="summary">{esc(res.get('summary'))}</div>
    <div class="time">{r['seconds']:.1f} с</div>
  </td>
</tr>""")
    ok = [r for r in results if not r.get("error")]
    avg = sum(r["seconds"] for r in ok) / len(ok) if ok else 0
    doc = f"""<!DOCTYPE html>
<html lang="uk"><head><meta charset="utf-8">
<title>doc-probe — звіт</title>
<style>
 body {{ font-family: system-ui, sans-serif; margin: 20px; background:#fafafa; color:#222; }}
 table.main {{ border-collapse: collapse; width: 100%; }}
 table.main > tbody > tr > td {{ border-bottom: 1px solid #ddd; padding: 12px; vertical-align: top; }}
 img {{ max-width: 280px; max-height: 280px; border: 1px solid #ccc; }}
 .fname {{ font-size: 12px; color: #777; word-break: break-all; max-width: 280px; }}
 .title {{ font-size: 18px; font-weight: 600; margin-bottom: 6px; }}
 .kv th {{ text-align: left; color: #666; font-weight: normal; padding-right: 12px; }}
 .summary {{ margin-top: 6px; }}
 .time {{ font-size: 12px; color: #999; margin-top: 4px; }}
 .none {{ color: #bbb; }}
 .src {{ color: #999; font-size: 12px; }}
 tr.low > td {{ background: #fff6e0; }}
 .err {{ color: #b00; }}
</style></head><body>
<h1>doc-probe — звіт</h1>
<p>Модель: <b>{html.escape(model)}</b> · файлів: {len(results)} · помилок: {len(results) - len(ok)}
 · у середньому {avg:.1f} с/файл · {datetime.now():%Y-%m-%d %H:%M}</p>
<p>Жовтим — помилка обробки.</p>
<table class="main"><tbody>{''.join(rows)}</tbody></table>
</body></html>"""
    with open(out_path, "w", encoding="utf-8") as f:
        f.write(doc)


def main():
    ap = argparse.ArgumentParser(description="Перевірка розбору документів локальною vision-моделлю")
    ap.add_argument("folder", help="папка з фото/сканами документів")
    ap.add_argument("--model", default="qwen2.5vl:7b")
    ap.add_argument("--host", default="http://localhost:11434")
    ap.add_argument("--out", default=None, help="шлях до HTML-звіту (за замовчуванням — у самій папці)")
    ap.add_argument("--limit", type=int, default=0, help="обробити лише перші N файлів")
    ap.add_argument("--max-side", type=int, default=1600, help="зменшувати фото до N px (потрібен Pillow)")
    ap.add_argument("--timeout", type=int, default=600, help="секунд на один файл")
    ap.add_argument("--no-open", action="store_true", help="не відкривати звіт у браузері після завершення")
    args = ap.parse_args()

    folder = os.path.abspath(args.folder)
    if not os.path.isdir(folder):
        sys.exit(f"Папку не знайдено: {folder}")
    out = args.out or os.path.join(folder, "doc-probe-report.html")
    json_out = os.path.splitext(out)[0] + ".json"

    files = list(find_images(folder))
    if args.limit:
        files = files[: args.limit]
    if not files:
        sys.exit("У папці немає зображень (jpg, png, webp, bmp).")

    print(f"Файлів: {len(files)} · модель: {args.model}")
    results = []
    for i, path in enumerate(files, 1):
        print(f"[{i}/{len(files)}] {os.path.relpath(path, folder)} ...", end=" ", flush=True)
        t0 = time.time()
        entry = {"file": path}
        entry["file_date"], entry["file_date_source"] = file_date(path)
        try:
            entry["result"] = ask_model(args.host, args.model,
                                        load_image_b64(path, args.max_side), args.timeout)
            print(f"ok ({time.time() - t0:.1f} с)")
        except OllamaError as e:
            entry["error"] = str(e)
            print(f"помилка: {e}")
        except urllib.error.URLError as e:
            entry["error"] = f"немає зв'язку з Ollama ({e}). Чи запущено Ollama?"
            print("помилка зв'язку")
        except Exception as e:
            entry["error"] = str(e)
            print(f"помилка: {e}")
        entry["seconds"] = time.time() - t0
        results.append(entry)
        # проміжне збереження — щоб не втратити результат при перериванні
        with open(json_out, "w", encoding="utf-8") as f:
            json.dump(results, f, ensure_ascii=False, indent=2)
        write_report(results, out, args.model)

    print(f"\nГотово. Звіт: {out}\nJSON: {json_out}")
    if not args.no_open:
        try:
            if hasattr(os, "startfile"):
                os.startfile(out)  # Windows: відкриває браузером за замовчуванням
            else:
                webbrowser.open("file://" + os.path.abspath(out))
        except Exception as e:
            print(f"Не вдалося відкрити звіт автоматично: {e}")


if __name__ == "__main__":
    main()
