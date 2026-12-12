"""Проста вебсторінка ядра (лише стандартна бібліотека): події, мітки, «Невпевнено»,
«Вміст не розібрано», дублікати, пошук, картка файлу, ручна мітка «залізобетон».

Слухає лише 127.0.0.1 — це сторінка для себе на цьому ПК. Родина й вхід Google — етап 4.
"""

import html
import json
import mimetypes
import re
import secrets
import threading
import time
import webbrowser
from http.cookies import CookieError, SimpleCookie
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, quote, urlparse

from . import checks, clip, db, decisions, dups, label_links_text, label_schema, process
from .importer import file_path

SOURCE_UA = db.SOURCES
TYPE_UA = db.LABEL_TYPES
USER_TYPES = ("tag", "entity", "collection", "smart")
def is_mine(type_, extra) -> bool:
    """Назовні — лише два види міток: твоя (поставив/перейменував ти) і автоматична."""
    if type_ in USER_TYPES:
        return True
    try:
        return bool(json.loads(extra or "{}").get("renamed"))
    except ValueError:
        return False


def stem(word: str) -> str:
    """Грубе відсікання закінчень для пошуку: «тумбочка» знайде й «тумбочки», «сумку» — «сумка»."""
    w = word.lower()
    if len(w) >= 6:
        return w[:-2]
    if len(w) >= 4:
        return w[:-1]
    return w


def md_links(text: str, con=None) -> str:
    """Markdown-посилання з опису ([Андрій](/label/12)) → HTML; решта тексту екранується."""
    if con is not None:
        def wiki(match):
            try:
                target, alias = label_links_text.parse(match.group())
                lid = find_label(con, target)
            except label_links_text.InvalidLink:
                return match.group()
            return f"[{alias or target}](/label/{lid})" if lid else match.group()
        text = re.sub(r"\[\[[^\[\]\n]+\]\]", wiki, text)
    out, pos = [], 0
    for m in re.finditer(r"\[([^\]]{1,120})\]\((/(?:label|file)/[0-9a-f-]+)\)", text):
        out.append(esc(text[pos:m.start()]))
        out.append(f'<a href="{m.group(2)}">{esc(m.group(1))}</a>')
        pos = m.end()
    out.append(esc(text[pos:]))
    return "".join(out)



def valid_name(name: str) -> bool:
    """Назва мітки — коротка фраза, а не шлях до файлу, що випадково потрапив у поле."""
    if len(name) > 80:
        return False
    if name.count("/") >= 2 or "\\" in name:      # «Енн/Вуді» — можна; «папка/папка/файл» — ні
        return False
    if re.search(r"\.(jpe?g|png|gif|webp|heic|pdf|docx?|xlsx?|mp4|mov|txt)$", name, re.I):
        return False
    return True


def find_label(con, name: str, typ: str = "tag"):
    """Мітка за назвою або псевдонімом (після об'єднання «HML» → «Андрій»)."""
    name, _ = label_links_text.parse(name)
    row = con.execute("""SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1) AND type IN ('event','tag','collection','entity')
                         ORDER BY CASE type WHEN ? THEN 0 ELSE 1 END, parent_id LIMIT 1""", (name, typ)).fetchone()
    if row:
        return row[0]
    return label_links_text.lookup(con, name)


def chip(mine: bool) -> str:
    return ('<span class="chip mine" title="твоя мітка">твоя</span>' if mine
            else '<span class="chip auto" title="автоматична мітка — поставила система">авто</span>')
esc = html.escape
DATE_SRC_UA = {"user": "твоя дата", "exif": "EXIF", "video": "метадані відео", "email": "дата листа", "filename": "назва файлу",
               "document": "метадані документа", "mtime": "дата зміни файлу", "import": "дата імпорту"}

CSS = """
:root{--bg:#f6f4ef;--card:#fff;--ink:#22201c;--mute:#7a756b;--line:#e4dfd5;--acc:#8a5a2b;--ok:#2f7d4f;--no:#b23b3b;--warn:#c88a12}
*{box-sizing:border-box}body{margin:0;font:15px/1.45 system-ui,-apple-system,"Segoe UI",sans-serif;background:var(--bg);color:var(--ink)}
a{color:var(--acc);text-decoration:none}a:hover{text-decoration:underline}
header{display:flex;gap:18px;align-items:center;flex-wrap:wrap;padding:12px 20px;background:#2b2620;color:#f3ede2;position:sticky;top:0;z-index:50}
:target,.sub{scroll-margin-top:120px}.sub:target{background:#f3e7da;border-left-color:var(--acc);border-radius:0 8px 8px 0;padding:8px 12px}
header a{color:#f3ede2}header .brand{font-weight:700;font-size:18px;letter-spacing:.5px}
header form{margin-left:auto}header input{padding:6px 10px;border-radius:6px;border:0;width:260px}
main{padding:18px 20px;max-width:1400px;margin:0 auto}h1{font-size:22px;margin:4px 0 14px}h2{font-size:17px;margin:22px 0 10px}
.muted{color:var(--mute)}.cards{display:grid;grid-template-columns:repeat(auto-fill,minmax(160px,1fr));gap:12px}
.stat{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:12px}.stat b{font-size:22px;display:block}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(150px,1fr));gap:10px}
.tile{background:var(--card);border:1px solid var(--line);border-radius:8px;overflow:hidden;position:relative}
.tile img{width:100%;height:130px;object-fit:cover;display:block;background:#ddd}
.tile .ph{height:130px;display:flex;align-items:center;justify-content:center;flex-direction:column;background:#ece7dc;color:var(--mute);font-weight:600}
.tile .cap{padding:5px 7px;font-size:12px;overflow:hidden;overflow-wrap:anywhere}
.gone .tile{opacity:.55}.gone .tile:hover{opacity:1}
.tile input[type=checkbox]{position:absolute;top:6px;left:6px;width:18px;height:18px;pointer-events:none;z-index:2}
.tile .pick{position:absolute;top:0;left:0;width:50%;height:65px;z-index:3;cursor:pointer;touch-action:none}
.tile .pick:hover{background:linear-gradient(135deg,rgba(255,255,255,.35),transparent 70%)}
.tile:has(input:checked){outline:3px solid var(--acc)}
.tile.unsure{outline:2px solid var(--warn)}
.tile .q{position:absolute;top:6px;right:6px;width:20px;height:20px;border-radius:50%;background:var(--warn);color:#fff;font-weight:700;font-size:13px;display:flex;align-items:center;justify-content:center}
.tile .why{white-space:normal;font-size:12px;color:#7a5306;margin-top:4px}.tile .why form{margin-top:4px}
.legend{font-size:13px;color:var(--mute);margin:6px 0 10px}.legend .dot{display:inline-block;width:14px;height:14px;border-radius:50%;background:var(--warn);color:#fff;font-size:10px;text-align:center;line-height:14px;font-weight:700;vertical-align:middle}
.sub{border-left:3px solid var(--line);padding-left:12px;margin:18px 0}.sub h3{margin:0 0 8px;font-size:15px}
.bar select{padding:5px;border-radius:6px;border:0}
.q-inline{display:inline-block;width:16px;height:16px;border-radius:50%;background:var(--warn);color:#fff;font-size:11px;font-weight:700;text-align:center;line-height:16px;margin-right:5px}
details.near{margin:8px 0 14px}
.lcat{margin:0 0 10px}.lcat-h{font-size:12px;color:var(--mute);text-transform:uppercase;letter-spacing:.5px;margin-bottom:3px}
details.lcat summary{cursor:pointer;font-size:12px;color:var(--mute);text-transform:uppercase;letter-spacing:.5px}
.lchip{display:inline-flex;align-items:center;gap:4px;border:1px solid #cfc8bb;border-radius:14px;padding:2px 4px 2px 10px;margin:0 6px 6px 0;font-size:13px;background:var(--card)}
.lchip.unsure{border-style:dashed;border-color:var(--warn)}.lchip a{color:var(--ink)}
details.addl{margin-top:8px}details.addl summary{display:inline-block;cursor:pointer;border:1px dashed #b9b2a5;border-radius:14px;padding:2px 12px;font-size:13px;color:var(--mute);list-style:none}
details.addl summary::-webkit-details-marker{display:none}details.addl form{margin-top:6px}
.toast{position:fixed;left:50%;bottom:24px;transform:translateX(-50%);background:#2b2620;color:#f3ede2;padding:10px 16px;border-radius:10px;z-index:60;box-shadow:0 6px 20px rgba(0,0,0,.25);animation:fade 0s 12s forwards}
@keyframes fade{to{visibility:hidden}}
.lchip button.x{border:0;background:none;padding:0 4px;font-size:14px;cursor:pointer;color:var(--mute)}
.lchip button.x.yes{color:var(--ok)}.lchip button.x.no{color:var(--no)}details.near summary{cursor:pointer;margin-bottom:8px}
.busy{background:#c88a12;color:#fff;border-radius:12px;padding:2px 10px;font-size:13px}
.chip{display:inline-block;font-size:11px;padding:0 7px;border-radius:10px;margin-left:6px;vertical-align:middle}
.chip.mine{background:var(--acc);color:#fff}.chip.auto{border:1px solid #b9b2a5;color:var(--mute)}
.event{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:10px 12px;margin-bottom:12px}
.strip{display:flex;gap:4px;margin-top:8px;overflow:hidden}.strip img{height:70px;width:94px;object-fit:cover;border-radius:4px}
.strip .ph{height:70px;width:94px;border-radius:4px;background:#ece7dc;display:flex;align-items:center;justify-content:center;font-size:11px;color:var(--mute)}
.badge{display:inline-block;padding:1px 7px;border-radius:10px;font-size:12px;background:#ece7dc;color:#5c564c;margin-left:6px}
.badge.warn{background:#f6e3b8;color:#7a5306}.badge.solid{background:#d7ecd9;color:var(--ok)}.badge.no{background:#f3d3d3;color:var(--no)}
table{border-collapse:collapse;width:100%;background:var(--card);border:1px solid var(--line);border-radius:8px}
td,th{padding:6px 9px;border-bottom:1px solid var(--line);text-align:left;vertical-align:top;font-size:14px}th{color:var(--mute);font-weight:600}
.two{display:grid;grid-template-columns:minmax(280px,520px) 1fr;gap:20px}@media(max-width:800px){.two{grid-template-columns:1fr}}
.big img{max-width:100%;border-radius:8px;border:1px solid var(--line)}
pre.text{white-space:pre-wrap;background:var(--card);border:1px solid var(--line);border-radius:8px;padding:10px;max-height:420px;overflow:auto;font-size:13px}
button,.btn{border:1px solid var(--line);background:var(--card);border-radius:6px;padding:4px 9px;cursor:pointer;font:inherit;font-size:13px}
button.yes{color:var(--ok)}button.no{color:var(--no)}form.inline{display:inline}
.bar{position:sticky;bottom:0;z-index:40;box-shadow:0 -4px 12px rgba(0,0,0,.12);background:#2b2620;color:#f3ede2;padding:10px 14px;border-radius:10px 10px 0 0;margin-top:16px;display:flex;gap:8px;align-items:center;flex-wrap:wrap}
.bar input[type=text]{padding:5px 8px;border-radius:6px;border:0;width:240px}
ul.tree{list-style:none;padding-left:0}ul.tree ul{list-style:none;padding-left:18px;margin:4px 0 10px}
.facet{display:inline-block;margin:0 10px 6px 0}
.tile.mini{flex:none;width:94px;border:0;border-radius:4px}.tile.mini img{width:94px;height:70px;border-radius:4px}
.tile.mini .pick{height:35px}.strip .tile.mini{margin:0}
body:not(.picking) .tile .pick,body:not(.picking) .tile input[type=checkbox],body:not(.picking) .when-pick,body:not(.picking) .pickall{display:none}
.bar .pickbtn{background:#f3ede2}.pickall{font-size:12px;margin-left:8px;cursor:pointer;color:var(--acc);border:0;background:none;padding:0}
.bar form{display:flex;gap:8px;align-items:center;flex-wrap:wrap}body.picking .bar .pickbtn{background:var(--acc);color:#fff}
.pausebtn{border:0;border-radius:12px;padding:2px 10px;font-size:13px;cursor:pointer}
#loadbar{position:fixed;top:0;left:0;height:3px;width:0;background:var(--warn);z-index:100;transition:width 8s ease-out}
body.loading #loadbar{width:90%}body.loading::after{content:"⏳ зачекай…";position:fixed;top:8px;right:12px;z-index:101;
background:#2b2620;color:#f3ede2;padding:3px 10px;border-radius:10px;font-size:13px}
"""


STATUS = {"text": "", "file": None, "read": 0.0, "cached": ""}


def is_paused() -> bool:
    """«Звільнити комп'ютер»: a flag file in the data folder, read by the page and the worker process."""
    d = STATUS.get("data")
    return bool(d and (d / "paused").exists())


def set_status(text: str) -> None:
    """The background worker's line in the header. The worker runs in its own process (serve starts it),
    so the line goes through a small file in the data folder."""
    STATUS["text"] = text
    if STATUS["file"]:
        try:
            tmp = STATUS["file"].with_suffix(".tmp")
            tmp.write_text(text, encoding="utf-8")
            tmp.replace(STATUS["file"])
        except OSError:
            pass


def status_text() -> str:
    f = STATUS["file"]
    if not f:
        return STATUS["text"]
    now_ = time.time()
    if now_ - STATUS["read"] > 1:
        STATUS["read"] = now_
        try:
            STATUS["cached"] = f.read_text(encoding="utf-8")
        except OSError:
            STATUS["cached"] = ""
    return STATUS["cached"]
# experiment analysis in a background thread: start time and the current step (shown on the page)
EXPERIMENT = {"running": 0, "step": 0, "steps": 0, "text": "", "frac": None}
EXP_CACHE = {}               # parsed experiment result (one per analysis)


def exp_progress_text():
    e = EXPERIMENT
    if not e["running"]:
        return ""
    sec = int(time.time() - e["running"])
    step = f'крок {e["step"]} з {e["steps"]}: {e["text"]}' if e["steps"] else "починаю"
    pct = f' — {round(100 * e["frac"])}%' if e["frac"] is not None else ""
    return f"Рахую групи, {step}{pct} ({sec} с від початку). Сторінка оновиться сама."


def _ago(seconds):
    from datetime import datetime, timedelta
    return (datetime.fromisoformat(db.now()[:19]) - timedelta(seconds=seconds)).isoformat()


FINDINGS_REFRESH = """<script>
setTimeout(async function refresh() {
    const current = document.getElementById('finding-results');
    if (!document.hidden && !current.contains(document.activeElement)) {
        try {
            const response = await fetch(location.href, {cache: 'no-store'});
            if (response.ok) {
                const doc = new DOMParser().parseFromString(await response.text(), 'text/html');
                const next = doc.getElementById('finding-results');
                if (next && next.innerHTML !== current.innerHTML) current.replaceWith(next);
            }
        } catch {}
    }
    setTimeout(refresh, 60000);
}, 60000);
</script>"""


CSS += """
.finding time{float:right;color:var(--mute);font-size:12px}
@media(max-width:600px){header{position:static;gap:8px 14px}header input{width:min(260px,80vw)}main{padding:16px}}
.findings{display:grid;grid-template-columns:repeat(auto-fill,minmax(min(245px,100%),1fr));gap:16px;margin:16px 0 24px}
.finding{display:block;background:white;border:1px solid #d9ded7;border-radius:12px;overflow:hidden;color:#243528;text-decoration:none;padding-bottom:14px}
.finding:hover,.finding:focus-visible{border-color:#507657;background:#f6faf5}
.samples{display:flex;height:88px;gap:2px;background:#eef1eb}.samples>*{flex:1;min-width:0;width:0;object-fit:cover}
.samples span{display:grid;place-items:center;color:#526351;font-size:12px;background:#e2e9df}
.finding small,.finding strong,.finding>div:last-child{display:block;margin:8px 14px 0;overflow-wrap:anywhere}
.finding small{color:#576555}.finding strong{font-size:18px}.finding-tabs{display:flex;flex-wrap:wrap;gap:6px}
.finding-tabs a{padding:6px 12px;border-radius:20px;color:#364b37}.finding-tabs .active{background:#34553a;color:white}
"""


def page(title, body):
    st_ = status_text()
    st = (f'<span class="busy" id="busy"{"" if st_ else " style=display:none"}>'
          f'{"⏳ " + esc(st_) if st_ else ""}</span>')
    paused = is_paused()
    st += ('<form method="post" action="/pause" style="margin:0"><input type="hidden" name="back" value="">'
           + ('<button class="pausebtn" style="background:#6a8f4e;color:#fff" title="фонові розрахунки на паузі; '
              'натисни, щоб архів рахував далі">▶ Рахувати далі</button>' if paused else
              '<button class="pausebtn" title="поставити всі фонові розрахунки на паузу й вивантажити модель зору з '
              'відеокарти — коли комп\'ютер потрібен тобі">⏸ Звільнити комп\'ютер</button>') + '</form>')
    return f"""<!doctype html><html lang="uk"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>{esc(title)} — Скриня</title>
<style>{CSS}</style></head><body><div id="loadbar"></div>
<header><a class="brand" href="/">Скриня</a><a href="/">Знахідки</a><a href="/labels">Усі мітки</a>
<a href="/service/{quote(db.UNCERTAIN)}">Невпевнено</a><a href="/service/{quote(db.UNPARSED)}">Вміст не розібрано</a>
<a href="/journal">Журнал</a><a href="/folder">Папки</a><a href="/trash">Кошик</a>{st}
<form action="/search"><input name="q" placeholder="Пошук: назва, папка, текст, мітка…"></form></header>
<main>{body}</main><script>
// Виділення: клік по лівій верхній чверті плитки; протягування — виділяє/знімає підряд;
// Shift+клік — діапазон. Працює мишею й пальцем.
(function(){{
  const boxes = () => Array.from(document.querySelectorAll('.tile input[type=checkbox]'));
  let drag = null, last = null;
  function cbAt(x, y){{
    const el = document.elementFromPoint(x, y);
    const t = el && el.closest('.tile');
    return t ? t.querySelector('input[type=checkbox]') : null;
  }}
  document.addEventListener('pointerdown', e => {{
    const pick = e.target.closest('.pick');
    if (!pick) return;
    e.preventDefault();
    const cb = pick.closest('.tile').querySelector('input[type=checkbox]');
    const all = boxes();
    if (e.shiftKey && last !== null) {{
      const a = all.indexOf(last), b = all.indexOf(cb);
      const mode = !cb.checked;
      for (let i = Math.min(a, b); i <= Math.max(a, b); i++) all[i].checked = mode;
      last = cb; return;
    }}
    drag = {{mode: !cb.checked}};
    cb.checked = drag.mode; last = cb;
  }});
  document.addEventListener('pointermove', e => {{
    if (!drag) return;
    const cb = cbAt(e.clientX, e.clientY);
    if (cb) {{ cb.checked = drag.mode; last = cb; }}
  }});
  document.addEventListener('pointerup', () => {{ drag = null; }});
  document.addEventListener('pointercancel', () => {{ drag = null; }});
  // a long click (recount, big page): show that something is happening (user, 2026-12-08)
  let lt = null;
  const busy = () => {{ lt = setTimeout(() => document.body.classList.add('loading'), 300); }};
  document.addEventListener('submit', busy);
  document.addEventListener('click', e => {{
    const a = e.target.closest('a[href]');
    if (a && !a.target && !e.ctrlKey && !e.metaKey && !e.shiftKey && a.getAttribute('href').charAt(0) !== '#') busy();
  }});
  window.addEventListener('pageshow', () => {{ clearTimeout(lt); document.body.classList.remove('loading'); }});
  // «Вибрати»: галочки сховані, доки не ввімкнеш (запам'ятовується в цьому браузері)
  window.skPick = function(){{
    const on = document.body.classList.toggle('picking');
    try {{ localStorage.setItem('skrynia-pick', on ? '1' : ''); }} catch (e) {{}}
    if (!on) boxes().forEach(b => b.checked = false);
  }};
  try {{ if (localStorage.getItem('skrynia-pick')) document.body.classList.add('picking'); }} catch (e) {{}}
  // «усі» біля групи — виділити / зняти всі її файли
  document.addEventListener('click', e => {{
    const b = e.target.closest('.pickall');
    if (!b) return;
    const box = Array.from(b.closest('.event, .sub, .pickgroup').querySelectorAll('.tile input[type=checkbox]'));
    const mode = !box.every(x => x.checked);
    box.forEach(x => x.checked = mode);
  }});
  // живий статус фонового розбору
  const st = document.getElementById('busy');
  if (st) setInterval(() => fetch('/status').then(r => r.json()).then(j => {{
    st.textContent = j.text ? '⏳ ' + j.text : '';
    st.style.display = j.text ? '' : 'none';
  }}).catch(() => {{}}), 3000);
}})();
</script>
</body></html>"""


class App:
    def __init__(self, cfg):
        self.cfg = cfg
        self._graph_map_lock = threading.Lock()
        self._graph_map_cache = None
        self._tl = threading.local()           # per request: files the open label page may still show

    def offer(self, files, labels, kind, confidence=None):
        shown = getattr(self._tl, "offers", None)
        if shown is not None:
            shown.append((files, labels, kind, confidence))

    def decision(self, con):
        return decisions.Capture(con, getattr(self._tl, "session", None))

    # ------------------------------------------------------------ сховані мітки (user, 2026-12-08)
    def hidden(self, con) -> set:
        """Files of labels the user hid «звідусіль, допоки не перемкну» (and of their sub-labels). Display
        only: grouping, search of labels and processing still see them; the label itself stays listed."""
        cached = getattr(self._tl, "hidden", None)
        if cached is not None:
            return cached - getattr(self._tl, "allow", set())
        rows = con.execute("""WITH RECURSIVE h(id) AS (
                                SELECT id FROM label_details WHERE json_extract(extra, '$.hidden') = 1
                                UNION SELECT l.id FROM label_details l JOIN h ON l.parent_id = h.id)
                              SELECT DISTINCT fl.file_id FROM applied_statements fl JOIN h ON h.id = fl.label_id
                              WHERE fl.sign = 1""").fetchall()
        self._tl.hidden = {r[0] for r in rows}           # once per request: tiles ask for every file
        return self._tl.hidden - getattr(self._tl, "allow", set())

    def mini(self, fid) -> str:
        """A small thumbnail that can be ticked (strips on «Графи»)."""
        return (f'<div class="tile mini"><input type="checkbox" name="f" value="{fid}" form="bulk" tabindex="-1">'
                f'<span class="pick" title="виділити (можна протягнути; Shift — діапазон)"></span>'
                f'<a href="/file/{fid}"><img loading="lazy" src="/thumb/{fid}"></a></div>')

    PICKALL = '<button type="button" class="pickall" title="виділити / зняти всі файли цієї групи">☑ усі</button>'

    def visible(self, con, ids):
        """`ids` without hidden files, order kept."""
        hid = self.hidden(con)
        return [i for i in ids if i not in hid] if hid else list(ids)

    def con(self):
        return db.connect(self.cfg.db_path)

    # ------------------------------------------------------------ допоміжне
    def names(self, con, ids):
        out = {}
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            q = ",".join("?" * len(chunk))
            for r in con.execute(f"SELECT file_id, rel FROM origins WHERE file_id IN ({q}) ORDER BY id DESC", chunk):
                out[r["file_id"]] = r["rel"].rsplit("/", 1)[-1]
        return out

    def has_thumb(self, fid):
        return process.preview_path(self.cfg, fid).exists()

    def tile(self, con, f, name, *, check=False, unsure=False, extra=""):
        fid = f["id"]
        if fid in self.hidden(con):
            return ""
        if self.has_thumb(fid):
            pic = f'<img loading="lazy" src="/thumb/{fid}" alt="">'
        else:
            ext = (f["ext"] or "").lstrip(".").upper() or "?"
            pic = f'<div class="ph">{esc(ext)}<span style="font-weight:400;font-size:11px">{esc(process.KIND_UA.get(f["kind"], ""))}</span></div>'
        cb = (f'<input type="checkbox" name="f" value="{fid}" form="bulk" tabindex="-1">'
              f'<span class="pick" title="виділити (можна протягнути; Shift — діапазон)"></span>') if check else ""
        # назва файлу користувачу не потрібна (здебільшого «DSC_0277») — на плитці дата й час; назва — у підказці
        date = (f["taken_at"] or "")[:16].replace("T", " ")
        q = '<span class="q" title="Система не впевнена — причина на картці файлу">?</span>' if unsure else ""
        return (f'<div class="tile{" unsure" if unsure else ""}">{cb}{q}<a href="/file/{fid}" title="{esc(name)}">{pic}</a>'
                f'<div class="cap">{esc(date)}{extra}</div></div>')

    def grid(self, con, rows, *, check=False, trashed=False):
        if not trashed:
            rows = [r for r in rows if "trashed_at" not in r.keys() or not r["trashed_at"]]
        hid = self.hidden(con)
        if hid:
            rows = [r for r in rows if r["id"] not in hid]
        ids = [r["id"] for r in rows]
        names = self.names(con, ids)
        unsure = self.unsure_set(con, ids)
        return '<div class="grid">' + "".join(
            self.tile(con, r, names.get(r["id"], r["id"][:10]), check=check, unsure=r["id"] in unsure)
            for r in rows) + "</div>"

    def unsure_set(self, con, ids):
        if not ids:
            return set()
        lid = con.execute("SELECT id FROM label_details WHERE type='service' AND name=?", (db.UNCERTAIN,)).fetchone()
        if not lid:
            return set()
        out = set()
        for i in range(0, len(ids), 500):
            chunk = ids[i:i + 500]
            q = ",".join("?" * len(chunk))
            out |= {r[0] for r in con.execute(
                f"SELECT file_id FROM applied_statements WHERE label_id=? AND file_id IN ({q})", [lid[0], *chunk])}
        return out

    def strip(self, con, label_id, n=10):
        rows = con.execute("""SELECT f.id, f.ext FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                              WHERE fl.label_id=? AND fl.sign=1 AND f.trashed_at IS NULL
                              GROUP BY f.id ORDER BY f.taken_at LIMIT ?""", (label_id, n * 3)).fetchall()
        keep = set(self.visible(con, [r["id"] for r in rows]))
        rows = [r for r in rows if r["id"] in keep][:n]
        parts = []
        for r in rows:
            parts.append(f'<img loading="lazy" src="/thumb/{r["id"]}">' if self.has_thumb(r["id"])
                         else f'<div class="ph">{esc((r["ext"] or "?").lstrip(".").upper())}</div>')
        return '<div class="strip">' + "".join(parts) + "</div>"

    LEGEND = ('<p class="legend"><span class="dot">?</span> — система не впевнена, що файл тут на місці '
              '(причина — на картці файлу або на сторінці «Невпевнено»). Виділи файли галочками — внизу '
              '«+ мітка» чи «− мітка».</p>')


    def label_names(self, con=None) -> str:
        """Підказки наявних міток (щоб не з'являлись «Вуді» і «вуді» поруч) — найуживаніші першими."""
        own = con is None
        con = con or self.con()
        try:
            names_ = [r[0] for r in con.execute("""SELECT l.name FROM label_details l LEFT JOIN applied_statements fl ON fl.label_id=l.id
                                                   AND fl.sign=1 WHERE l.type IN ('tag','entity','collection')
                                                   OR (l.type='event' AND l.parent_id=0 AND fl.file_id IS NOT NULL)
                                                   GROUP BY l.id ORDER BY COUNT(fl.file_id) DESC LIMIT 800""")]
            names_.extend(f"[[{r[0]}|{r[1]}]]" for r in con.execute("""
                SELECT l.name,a.alias FROM label_aliases a JOIN label_details l ON l.id=a.label_id
                WHERE a.user_id=1 AND (l.level='shared' OR l.author IS NULL OR l.author=1)
                ORDER BY l.name,a.alias LIMIT 800"""))
        finally:
            if own:
                con.close()
        return '<datalist id="labnames">' + "".join(f'<option value="{esc(n)}">' for n in dict.fromkeys(names_)) + "</datalist>"

    def bulk_bar(self, back, preset="", current_label=None):
        remove = (f'<button type="submit" formaction="/unlabel" name="current_label" value="{esc(current_label)}">'
                  'Зняти цю мітку</button>' if current_label else "")
        return f"""<div class="bar"><button type="button" class="pickbtn" onclick="skPick()" title="увімкнути галочки на плитках: потім виділи файли й зроби з ними щось одним махом">☑ Вибрати</button>
<form id="bulk" class="when-pick" method="post" action="/mark">
<input type="hidden" name="back" value="{esc(back)}">
Виділеним: мітка <input type="text" name="label" value="{esc(preset)}" list="labnames" placeholder="Назва або [[Назва|Аліас]]" ondrop="return false" maxlength="165">
<button class="yes" name="sign" value="1">+ мітка</button>
<button class="no" formaction="/unlabel" title="прибрати цю мітку з виділених — система більше не ставитиме її на них">− мітка</button>
{remove}<button formaction="/trash" title="прибрати з архіву (файл лишається в кошику, можна відновити)">🗑 У кошик</button></form></div>{self.label_names()}"""

    # ------------------------------------------------------------ сторінки
    def home(self, con, q):
        from . import discoveries

        files, groups = discoveries.collect(con, self.hidden(con), self.exp_result(con))
        selected = q.get("group", [""])[0]
        if selected:
            group = groups.get(selected)
            if group is None:
                return page("Знахідки", '<p>Склад цієї групи змінився.</p><a href="/">До останніх міток</a>')
            label = con.execute("SELECT id FROM label_details WHERE id=?", (selected,)).fetchone()
            adopt = ""
            if group.proposed_label:
                adopt = (f'<form id="bulk" method="post" action="/review-label-finding"><input type="hidden" name="group" value="{selected}">'
                         '<button name="act" value="all">Підтвердити всі</button> '
                         '<button type="button" onclick="skPick()">Вибрати файли</button> '
                         '<button class="when-pick" name="act" value="selected">Підтвердити вибрані</button> '
                         '<button name="act" value="reject">Відхилити пропозицію</button></form>')
            elif not label:
                adopt = (f'<form action="/name-finding" method="post"><input name="group" type="hidden" value="{selected}">'
                         '<label>Назва мітки <input required maxlength="165" name="label" list="labnames"></label> '
                         f'<button>Поставити на всі {len(group.members)} файлів</button></form>')
            rows = []
            for start in range(0, len(group.members), 500):
                ids = group.members[start:start + 500]
                found = {r["id"]: r for r in con.execute(
                    f"SELECT * FROM files WHERE id IN ({','.join('?' * len(ids))})", ids)}
                rows.extend(found[f] for f in ids if f in found)
            if group.visits:
                by_id = {r["id"]: r for r in rows}
                sections = []
                ordered = sorted((sorted((by_id[f] for f in visit), key=lambda r: (r["taken_at"] or "", r["id"]))
                                  for visit in group.visits), key=lambda visit: visit[0]["taken_at"] or "")
                for i, visit in enumerate(ordered, 1):
                    dates = sorted({r["taken_at"][:10] for r in visit if r["taken_at"]})
                    date = " — ".join(dict.fromkeys((dates[0], dates[-1]))) if dates else "Дата невідома"
                    sections.append(f'<h2>Відвідування {i} · {esc(date)}</h2><p>Файлів: {len(visit)}</p>'
                                    + self.grid(con, visit, check=True))
                gallery = "".join(sections)
            else:
                gallery = self.grid(con, rows, check=True)
            link = f' · <a href="{esc(group.detail)}">Докладніше</a>' if group.detail else ""
            return page(group.name, f'<p><a href="/">← До знахідок</a></p><h1>{esc(group.name)}</h1>'
                        f'<p>{esc(group.reason)} · Файлів: {len(rows)}{link}</p>'
                        + adopt + gallery
                        + ("" if group.proposed_label else self.bulk_bar("/?group=" + selected, current_label=label[0] if label else None)))

        order = q.get("sort", ["recent"])[0]
        ranked = sorted(groups.values(), key=lambda g: (g.updated, g.key), reverse=True)
        if order in ("large", "small"):
            ranked.sort(key=lambda g: len(g.members), reverse=order == "large")
        else:
            order = "recent"
        tabs = "".join(f'<a class="{"active" if order == key else ""}" href="/?sort={key}">{name}</a>'
                       for key, name in (("recent", "Останні"), ("large", "Найбільші"), ("small", "Найменші")))
        raw = q.get("p", ["1"])[0]
        index = min(max(1, int(raw)) if raw.isascii() and raw.isdigit() and len(raw)<9 else 1,
                    max(1, (len(ranked)+23)//24))
        cards = []
        for g in ranked[(index-1)*24:index*24]:
            count = len(g.members)
            sample = [g.members[i*(count-1)//max(1,min(4,count)-1)] for i in range(min(4,count))]
            pics = "".join(f'<img alt="" loading="lazy" src="/thumb/{fid}">' if self.has_thumb(fid)
                           else f'<span>{esc((files[fid]["ext"] or "файл").strip(".").upper())}</span>' for fid in sample)
            stamp = esc(g.updated[:16].replace("T", " "))
            cards.append(f'<a class="finding" href="/?group={g.key}"><div class="samples">{pics}</div>'
                         f'<small>{esc(g.reason)}</small><strong>{esc(g.name)}</strong>'
                         f'<div>Файлів: <b>{count}</b> <time>{stamp}</time></div></a>')
        pager = " · ".join(f'<a href="/?sort={order}&p={n}">{label}</a>'
                           for n,label in ((index-1,"← Попередні"),(index+1,"Наступні →"))
                           if 1 <= n <= (len(ranked)+23)//24)
        return page("Знахідки", '<h1>Знахідки</h1><p>Мітки та знайдені архівом групи файлів.</p>'
                    f'<nav class="finding-tabs">{tabs}</nav><section id="finding-results"><div class="findings">{"".join(cards)}</div>'
                    + ("" if cards else '<p>Поки немає видимих міток. Після розбору файлів вони з’являться тут.</p>')
                    + f'<p>{pager}</p></section><details><summary>Інструменти архіву</summary>'
                    '<p><a href="/graph-map">Карта зв’язків</a> · <a href="/fusion?mode=outing">Голоси графів</a> · '
                    '<a href="/experiment?review=1">Діагностика експерименту</a> · '
                    '<a href="/archive">Статистика та імпорти</a></p></details>'
                    + FINDINGS_REFRESH)

    def archive(self, con, q):
        n = lambda sql, *a: con.execute(sql, a).fetchone()[0]  # noqa: E731
        stats = [
            ("Файлів", n("SELECT COUNT(*) FROM files"), "/search?q="),
            ("Обсяг, ГБ", f'{n("SELECT COALESCE(SUM(size),0) FROM files") / 1e9:.2f}', None),
            ("Подій", n("SELECT COUNT(*) FROM label_details WHERE type='event'"), "/events"),
            (db.UNCERTAIN, n("""SELECT COUNT(DISTINCT file_id) FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                               WHERE l.type='service' AND l.name=?""", db.UNCERTAIN), f"/service/{quote(db.UNCERTAIN)}"),
            (db.UNPARSED, n("""SELECT COUNT(DISTINCT file_id) FROM applied_statements fl JOIN label_details l ON l.id=fl.label_id
                              WHERE l.type='service' AND l.name=?""", db.UNPARSED), f"/service/{quote(db.UNPARSED)}"),
            ("Дублікати (службове)", n("SELECT COUNT(*) FROM label_details WHERE type IN ('copies','similar')"), "/dups"),
            ("У черзі", n("SELECT COUNT(*) FROM tasks WHERE state='queued'"), None),
        ]
        cards = "".join(f'<div class="stat"><b>{v}</b>' + (f'<a href="{u}">{esc(k)}</a>' if u else esc(k)) + "</div>"
                        for k, v, u in stats)
        kinds = " · ".join(f'{esc(process.KIND_UA.get(k, k))}: {c}'
                           for k, c in con.execute("SELECT kind, COUNT(*) FROM files GROUP BY kind ORDER BY 2 DESC"))
        batches = "".join(
            f'<tr><td>{r["id"]}</td><td>{esc(r["root"] or "")}</td><td>{esc((r["started_at"] or "")[:16])}</td>'
            f'<td>{self.batch_summary(r["stats"])}</td></tr>'
            for r in con.execute("SELECT * FROM batches ORDER BY id DESC LIMIT 10"))
        return page("Огляд", f"""<h1>Огляд</h1><div class="cards">{cards}</div><p class="muted">{kinds}</p>
<h2>Імпорти</h2><table><tr><th>#</th><th>Папка</th><th>Коли</th><th>Результат</th></tr>{batches}</table>""")

    @staticmethod
    def batch_summary(raw):
        s = json.loads(raw or "{}")
        if not s:
            return "…"
        return f'нових {s.get("new", 0)}, уже були {s.get("copies", 0)}, помилок {s.get("errors", 0)}'

    def events_list(self, con, limit=None):
        rows = con.execute("SELECT * FROM label_details l WHERE type='event' AND parent_id=0 AND id IN "
                           "(SELECT label_id FROM applied_statements WHERE sign=1) ORDER BY json_extract(extra,'$.start') DESC"
                           + (f" LIMIT {int(limit)}" if limit else "")).fetchall()
        if not rows:
            return '<p class="muted">Подій ще нема.</p>'
        out = []
        for r in rows:
            ex = json.loads(r["extra"] or "{}")
            conf = ex.get("confidence", 0)
            kids = con.execute("SELECT COUNT(*) FROM label_details WHERE type='event' AND parent_id=? AND id IN (SELECT label_id FROM applied_statements WHERE sign=1)", (r["id"],)).fetchone()[0]
            out.append(f'<div class="event"><a href="/label/{r["id"]}"><b>{esc(r["name"])}</b></a>'
                       f'<span class="badge">{ex.get("size", "?")} файлів</span>'
                       + (f'<span class="badge">під-подій: {kids}</span>' if kids else "")
                       + ('<span class="badge warn" title="частину файлів система додала невпевнено">є сумніви</span>' if conf < 0.65 else "")
                       + f'{self.strip(con, r["id"])}</div>')
        return "".join(out)

    def events(self, con, q):
        return page("Події", f"<h1>Події</h1><p class='muted'>Зйомки з графів: подія — усе, знято за один вихід, "
                             f"під-події — що саме знято. Чому так — на сторінці <a href='/fusion'>«Графи»</a>.</p>"
                             f"{self.events_list(con)}")

    def label(self, con, q, lid):
        lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
        if not lab:
            return None
        parent = con.execute("SELECT name FROM label_details WHERE id=?", (lab["parent_id"],)).fetchone()
        title = (parent["name"] + " › " if parent else "") + lab["name"]
        rows = con.execute("""SELECT f.*, MAX(fl.solid) AS solid, MIN(fl.confidence) AS conf FROM applied_statements fl
                              JOIN files f ON f.id=fl.file_id WHERE fl.label_id=? AND fl.sign=1
                              AND f.id NOT IN (SELECT file_id FROM applied_statements WHERE label_id=? AND source='user' AND sign=-1)
                              GROUP BY f.id ORDER BY f.taken_at, f.id LIMIT 2000""", (lab["id"], lab["id"])).fetchall()
        ex = json.loads(lab["extra"] or "{}")
        self._tl.allow = {r["id"] for r in rows}     # its own page shows its files even when hidden
        info = f'<span class="badge">{len(rows)} файлів</span>'
        anc_hidden = con.execute("""WITH RECURSIVE a(id, pid) AS (SELECT id, parent_id FROM label_details WHERE id=?
                                    UNION SELECT l.id, l.parent_id FROM label_details l JOIN a ON l.id = a.pid)
                                    SELECT 1 FROM a JOIN label_details l ON l.id=a.id
                                    WHERE json_extract(l.extra, '$.hidden') = 1 LIMIT 1""", (lab["id"],)).fetchone()
        hide_btn = (f'<form class="inline" method="post" action="/hide_label"><input type="hidden" name="id" value="{lab["id"]}">'
                    + (f'<button class="yes" title="файли знову видно всюди">👁 Показувати файли всюди</button>'
                       if ex.get("hidden") else
                       f'<button title="файли цієї мітки зникнуть з усіх списків, подій і пошуку, поки не перемкнеш назад; '
                       f'сама мітка лишається в списку й пошуку">🙈 Сховати файли звідусіль</button>')
                    + '</form>')
        banner = ""
        if ex.get("hidden"):
            banner = ('<p class="badge warn" style="font-size:14px;padding:6px 10px">Файли цієї мітки сховано звідусіль '
                      '(видно лише тут). Сама мітка лишається в списку й пошуку; групування їх і далі враховує.</p>')
        elif anc_hidden:
            info += '<span class="badge warn">сховано разом з вищою міткою</span>'
        if "confidence" in ex:
            info += '<span class="badge warn">є сумніви</span>' if ex["confidence"] < 0.65 else ""
        rename = ""
        if lab["type"] in ("event", "tag", "collection", "entity"):
            rename = (f'<form class="inline" method="post" action="/rename"><input type="hidden" name="id" value="{lab["id"]}">'
                      f'<input name="name" value="{esc(lab["name"])}" style="width:280px"> <button>Перейменувати</button></form>')
            aliases = [r[0] for r in con.execute("SELECT alias FROM label_aliases WHERE label_id=? AND user_id=1 ORDER BY folded", (lid,))]
            rename += (f'<details><summary>Аліаси мітки ({len(aliases)})</summary>'
                       + "".join(f'<p><code>{esc("[[" + lab["name"] + "|" + a + "]]")}</code></p>' for a in aliases)
                       + f'<form method="post" action="/label-alias"><input type="hidden" name="id" value="{lid}">'
                       + '<label>Інша назва <input required maxlength="80" name="alias"></label> <button>Додати аліас</button></form></details>')
        own = ""
        if lab["type"] == "facet" and parent is not None and parent["name"] == "Папка":
            # папка — зчитане з файлу; з неї можна зробити мітку, що сама шукатиме схожі файли
            own = (f'<form class="inline" method="post" action="/adopt"><input type="hidden" name="id" value="{lab["id"]}">'
                   f'<button title="далі мітка сама шукатиме схожі файли й файли з тих самих зйомок; папка лишається, '
                   f'як була">Поставити мітку «{esc(lab["name"])}» на всі {len(rows)} файлів папки</button></form>'
                   f' <span class="muted" style="font-size:13px">Це назва папки, зчитана з диска. Свою мітку з такою самою '
                   f'назвою можна ставити й окремо, на вибрані файли — «+ мітка».</span>')
        if ex.get("personal"):
            own = (f'<span class="muted">Папка «{esc(ex.get("project_root", ""))}» — один проєкт'
                   f'{"" if ex.get("sure") else " (система не певна)"}.</span> '
                   f'<form class="inline" method="post" action="/project"><input type="hidden" name="id" value="{lab["id"]}">'
                   f'<input type="hidden" name="back" value="/label/{lab["id"]}">'
                   + ('' if ex.get("sure") else '<button class="yes" name="act" value="yes">✓ Так, один проєкт</button> ')
                   + '<button class="no" name="act" value="no" title="мітка проєкту зникне; мітки папок лишаться">'
                     '✗ Ні, просто папка</button></form>')
        elif is_mine(lab["type"], lab["extra"]) and lab["type"] != "event":
            per = ex.get("period") or {}
            own = (f'<form class="inline" method="post" action="/period"><input type="hidden" name="id" value="{lab["id"]}">'
                   f'Період: з <input type="date" name="from" value="{esc(per.get("from", ""))}"> '
                   f'по <input type="date" name="to" value="{esc(per.get("to", ""))}"> <button>Зберегти</button>'
                   f' <span class="muted" style="font-size:13px">— поза періодом мітка сама не поширюється '
                   f'(порожньо — без обмежень)</span></form>')
        near = ""
        if lab["type"] == "event" and ex.get("start"):
            nrows = con.execute("""SELECT * FROM files WHERE taken_at BETWEEN datetime(?, '-6 hours') AND datetime(?, '+6 hours')
                                   AND id NOT IN (SELECT file_id FROM applied_statements WHERE label_id=?) ORDER BY taken_at LIMIT 60""",
                                (ex["start"], ex["end"], lab["id"])).fetchall()
            nrows = [r for r in nrows if json.loads(r["extra"] or "{}").get("date_reliability", 0) >= 0.4]
            if nrows:
                near = ("<h2>Поруч у часі, але не в події</h2><p class='muted'>Познач і додай одним рухом.</p>"
                        + self.grid(con, nrows, check=True))
        vetoed = con.execute("""SELECT f.* FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                                WHERE fl.label_id=? AND fl.source='user' AND fl.sign=-1""", (lab["id"],)).fetchall()
        veto = ("<h2>Точно ні</h2>" + self.grid(con, vetoed)) if vetoed else ""
        kids = con.execute("SELECT * FROM label_details WHERE type='event' AND parent_id=? AND id IN (SELECT label_id FROM applied_statements WHERE sign=1) ORDER BY json_extract(extra,'$.start')",
                           (lab["id"],)).fetchall() if lab["type"] == "event" else []
        if kids:
            inside, sections = set(), []
            for k in kids:
                krows = con.execute("""SELECT f.* FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                                       WHERE fl.label_id=? AND fl.sign=1 GROUP BY f.id ORDER BY f.taken_at""",
                                    (k["id"],)).fetchall()
                inside |= {r["id"] for r in krows}
                sections.append(f'<div class="sub" id="e{k["id"]}"><h3><a href="#e{k["id"]}">{esc(k["name"])}</a>'
                                f'<span class="badge">{len(krows)}</span> <a class="muted" style="font-size:12px;font-weight:400" '
                                f'href="/label/{k["id"]}?own=1">перейменувати</a></h3>{self.grid(con, krows, check=True)}</div>')
            rest = [r for r in rows if r["id"] not in inside]
            if rest:
                sections.append(f'<div class="sub"><h3>Без під-події <span class="badge">{len(rest)}</span></h3>'
                                f'{self.grid(con, rest, check=True)}</div>')
            body_grid = ("<p class='muted'>Під-події — частини, розділені паузами між кадрами "
                         "(зазвичай зміна моделі чи виробу). Назву кожної можна змінити.</p>" + "".join(sections))
        else:
            body_grid = self.grid(con, rows, check=True)
        preset = lab["name"] if lab["type"] in ("event", "tag", "collection", "entity") else ""
        bar = self.bulk_bar(f"/label/{lab['id']}", preset) + \
            f'<input type="hidden" name="label_id" value="{lab["id"]}" form="bulk">' if lab["type"] != "service" else self.bulk_bar(f"/label/{lab['id']}")
        merge = ""
        if lab["type"] not in ("service", "space", "copies", "similar"):
            merge = (f'<form class="inline" method="post" action="/merge"><input type="hidden" name="id" value="{lab["id"]}">'
                     f'Це одне й те саме, що <input name="into" placeholder="назва іншої мітки" style="width:220px" '
                     f'list="labnames"> <button>Об’єднати</button></form>')
        if lab["type"] == "event" and lab["parent_id"] == 0 and (ex.get("period") or {}).get("auto"):
            p_ = ex["period"]
            merge += f' <span class="muted">Приблизні рамки з дат файлів: {esc(p_["from"])} — {esc(p_["to"])}</span>'
        if lab["type"] in ("tag", "entity", "collection", "smart", "event"):
            what = ("Це не подія" if lab["type"] == "event" and not is_mine(lab["type"], lab["extra"])
                    else "Видалити мітку")
            hint = ("система запам'ятає й більше не збиратиме ці файли в подію; самі файли лишаться"
                    if lab["type"] == "event" else "мітка зникне з усіх файлів; самі файли лишаться")
            merge += (f' <form class="inline" method="post" action="/label_delete" '
                      f'onsubmit="return confirm(\'{what}? {hint}.\')"><input type="hidden" name="id" value="{lab["id"]}">'
                      f'<button class="no" title="{hint}">🗑 {what}</button></form>')
        why_apart = ('<p><a href="/fusion?mode=outing">Порівняти події та голоси графів</a></p>'
                     if lab["type"] == "event" and lab["parent_id"] == 0 else "")
        return page(title, f"""<h1>{esc(title)} {info}</h1>{banner}<p>{rename} {own} {hide_btn}</p><p>{merge}</p>{why_apart}
{self.LEGEND}{body_grid}{near}{veto}{bar}""")

    def service(self, con, q, name):
        lab = con.execute("SELECT id FROM label_details WHERE type='service' AND name=?", (name,)).fetchone()
        if not lab:
            if name == db.UNCERTAIN:
                return self.uncertain(con, [])
            return page(name, f"<h1>{esc(name)}</h1><p class='muted'>Нічого нема.</p>")
        rows = con.execute("""SELECT f.*, fl.value, fl.confidence AS proposal_confidence, fl.model AS reason_model FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                              WHERE fl.label_id=? AND f.trashed_at IS NULL ORDER BY f.taken_at""", (lab["id"],)).fetchall()
        if name == db.UNCERTAIN:
            return self.uncertain(con, rows)
        names = self.names(con, list({r["id"] for r in rows}))
        per = {}
        for r in rows:
            per.setdefault(r["id"], [r, []])[1].append(json.loads(r["value"]) if r["value"] else {})
        tiles = []
        for fid, (r, vals) in per.items():
            why = []
            for v in vals:
                txt = esc(v.get("чому", ""))
                if v.get("мітка"):
                    txt += (f'<form method="post" action="/mark"><input type="hidden" name="f" value="{fid}">'
                            f'<input type="hidden" name="label_id" value="{v["мітка"]}">'
                            f'<input type="hidden" name="back" value="/service/{quote(name)}">'
                            f'<button class="yes" name="sign" value="1">✓ належить</button> '
                            f'<button class="no" name="sign" value="-1">✗ ні</button></form>')
                if txt:
                    why.append(f'<div class="why">{txt}</div>')
            tiles.append(self.tile(con, r, names.get(fid, "?"), check=True, extra="".join(why)))
        tiles = "".join(tiles)
        rows = list(per)
        intro = {db.UNCERTAIN: "Система вирішила сама, але сумнівається. Нічого не вимагає — переглянь, коли буде час. "
                               "Позначка знімається сама, коли наступні прогони підтверджують.",
                 db.UNPARSED: "Формат поки не розбирається: файл збережено, він бере участь у пошуку й подіях за назвою, "
                              "шляхом і метаданими. Коли з'явиться читач — розбереться сам."}.get(name, "")
        return page(name, f'<h1>{esc(name)} <span class="badge">{len(rows)}</span></h1><p class="muted">{intro}</p>'
                          f'<div class="grid">{tiles}</div>{self.bulk_bar("/service/" + quote(name))}')

    def uncertain(self, con, rows):
        """«Невпевнено» згруповано за міткою, щодо якої сумнів: поруч — певні файли тієї самої
        мітки для порівняння, і одразу кнопки: належить / ні / усі належать."""
        back = "/service/" + quote(db.UNCERTAIN)
        by_label, other, by_dups = {}, {}, {}
        for r in rows:
            v = json.loads(r["value"]) if r["value"] else {}
            if v.get("дублі"):
                by_dups.setdefault(v["дублі"], {})[r["id"]] = r
            elif v.get("мітка") and r["reason_model"].startswith(("suggest:", "user:")):
                continue
            elif v.get("мітка"):
                by_label.setdefault(v["мітка"], {})[r["id"]] = (r, v.get("чому", ""))
            else:
                other[r["id"]] = (r, v.get("чому", ""))
        names = self.names(con, list({r["id"] for r in rows}))
        out = [f'<h1>{esc(db.UNCERTAIN)} <span class="badge">{len({r["id"] for r in rows})}</span></h1>'
               '<p class="muted">Тут можна перевірити запропоновані мітки й порівняти схожі кадри.</p>']
        questions = checks.questions(con, getattr(self._tl, "session", None), self.hidden(con))
        if questions:
            out.append("<h2>Уточнити мітки</h2>")
        for question in questions:
            fid, lid = question["files"][0], question["labels"][0]
            f = con.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
            name = con.execute("SELECT name FROM label_details WHERE id=?", (lid,)).fetchone()[0]
            sources = self.names(con, self.visible(con, [source for source, _ in question["contributions"]]))
            why = " · ".join(("✓ " if value > 0 else "✗ ") +
                             (f'<a href="/file/{source}">{esc(sources.get(source, source[:8]))}</a>'
                              if source in sources else "файл недоступний")
                             for source, value in question["contributions"])
            add = question["sign"] > 0
            title = f"Додати «{name}»?" if add else f"Прибрати «{name}»?"
            controls = (f'<form method="post" action="/mark"><input type="hidden" name="f" value="{fid}">'
                        f'<input type="hidden" name="label_id" value="{lid}"><input type="hidden" name="back" value="{back}">'
                        f'<button class="yes" name="sign" value="{1 if add else -1}">Так</button> '
                        f'<button class="no" name="sign" value="{-1 if add else 1}">Ні</button></form>')
            tile = self.tile(con, f, self.names(con, [fid]).get(fid, "?"))
            out.append(f'<div class="event"><b>{esc(title)}</b>{tile}'
                       f'<p class="muted">Опорні файли з подібними зв’язками: {why}</p>{controls}</div>')
        if by_dups:
            out.append(f'<h2>Можливі дублікати <span class="badge">{len(by_dups)}</span></h2>'
                       '<p class="muted">Можливо, якийсь кадр зайвий? Відкрий фото, щоб порівняти деталі. '
                       'Можна лишити всі або перемістити окремий кадр у кошик.</p>')
            for lid, items in by_dups.items():
                tiles = "".join(self.tile(con, r, names.get(fid, "?"), extra=(
                    f'<div class="why">{r["width"]}×{r["height"]}<form method="post" action="/trash">'
                    f'<input type="hidden" name="g" value="{lid}"><input type="hidden" name="f" value="{fid}">'
                    f'<input type="hidden" name="back" value="{back}"><button>У кошик лише цей кадр</button></form></div>'))
                    for fid, r in items.items())
                out.append(f'<div class="event"><div class="grid">{tiles}</div>'
                           f'<form method="post" action="/keep_all" style="margin-top:8px"><input type="hidden" name="g" value="{lid}">'
                           f'<input type="hidden" name="back" value="{back}"><button>Лишити всі</button></form></div>')
        hid_ = self.hidden(con)
        for lid, items in sorted(by_label.items(), key=lambda kv: -len(kv[1])):
            lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
            if not lab:
                continue
            sure = con.execute(f"""SELECT f.id, f.ext FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                                   WHERE fl.label_id=? AND fl.sign=1 AND f.trashed_at IS NULL AND f.id NOT IN ({",".join("?" * len(items))})
                                   GROUP BY f.id ORDER BY f.taken_at LIMIT 10""", (lid, *items)).fetchall()
            strip = "".join(f'<a href="/file/{r["id"]}"><img loading="lazy" src="/thumb/{r["id"]}"></a>'
                            if self.has_thumb(r["id"])
                            else f'<div class="ph">{esc((r["ext"] or "?").lstrip(".").upper())}</div>' for r in sure
                            if r["id"] not in hid_)
            tiles = []
            for fid, (r, why) in items.items():
                self.offer([fid], [lid], "membership", r["proposal_confidence"])
                tiles.append(self.tile(con, r, names.get(fid, "?"), extra=(
                    f'<div class="why">{esc(why)}<form method="post" action="/mark"><input type="hidden" name="f" value="{fid}">'
                    f'<input type="hidden" name="label_id" value="{lid}"><input type="hidden" name="back" value="{back}">'
                    f'<button class="yes" name="sign" value="1">✓ належить</button> '
                    f'<button class="no" name="sign" value="-1">✗ ні</button></form></div>')))
            all_f = "".join(f'<input type="hidden" name="f" value="{fid}">' for fid in items)
            out.append(
                f'<div class="event"><b>«<a href="/label/{lid}">{esc(lab["name"])}</a>»</b>'
                f'<span class="muted"> — у цих файлах система впевнена:</span>'
                f'<div class="strip">{strip or "<span class=muted>ще нема</span>"}</div>'
                f'<p class="muted" style="margin:10px 0 6px">А в цих — ні:</p><div class="grid">{"".join(tiles)}</div>'
                f'<form method="post" action="/mark" style="margin-top:8px">{all_f}'
                f'<input type="hidden" name="label_id" value="{lid}"><input type="hidden" name="back" value="{back}">'
                f'<button class="yes" name="sign" value="1">✓ усі належать</button> '
                f'<button class="no" name="sign" value="-1">✗ жоден не належить</button></form></div>')
        if other:
            tiles = "".join(self.tile(con, r, names.get(fid, "?"), extra=f'<div class="why">{esc(why)}</div>')
                            for fid, (r, why) in other.items())
            out.append('<div class="event"><b>Дати не збігаються</b><p class="muted">У файлі кілька різних дат '
                       '(напр. у метаданих і в назві). Система взяла найнадійнішу. Якщо правильна інша — відкрий файл і '
                       '«змінити дату».</p>'
                       f'<div class="grid">{tiles}</div></div>')
        return page(db.UNCERTAIN, "".join(out))

    def wide_label(self, con, lid):
        root = con.execute("SELECT name FROM label_slices WHERE label_id=?", (lid,)).fetchone()
        if root is None:
            return None
        rows = con.execute("""
            SELECT l.id,l.name FROM labels l
            WHERE l.id IN (SELECT label_id FROM label_slices WHERE parent_id=? UNION
                           SELECT from_id FROM label_links WHERE to_id=? AND direction='from_to' AND strength>0)
            AND (l.level='shared' OR l.author IS NULL OR l.author=1)
            ORDER BY l.name
            """, (lid, lid))
        links = " ".join(f'<a class="lchip" href="/label/{r["id"]}">{esc(r["name"])}</a>' for r in rows)
        name = esc(root["name"])
        return page(name, f'<h1>{name}</h1><p>{links or "Ще нема пов’язаних міток."}</p>')

    def labels(self, con, q):
        def items(rows):
            return "".join(f'<span class="lchip{" mine" if r["author"] == 1 else ""}">'
                           f'<a href="/label/{r["id"]}">{esc(r["name"])}</a> <span class="muted">{r["n"]}</span>'
                           + (' <span title="файли сховано звідусіль">🙈</span>'
                              if json.loads(r["properties"]).get("hidden") else "") + '&nbsp;</span>'
                           for r in rows)
        out = ["<h1>Мітки</h1>"]
        from . import tree
        br = tree.slices(con)
        if not br:
            out.append("<div class='lcat'><div class='lcat-h'>Мітки</div><span class='muted'>Ще нема. "
                       "Виділи файли й впиши назву мітки внизу сторінки.</span></div>")
        for name in tree.ranked_slices(con, br):
            subs = br[name]
            n_ = sum(len(v) for v in subs.values())
            body = "".join((f'<div style="margin:4px 0"><span class="muted">{esc(sub)}:</span> {items(v)}</div>'
                            if sub else f'<div style="margin:4px 0">{items(v)}</div>')
                           for sub, v in sorted(subs.items(), key=lambda kv: (kv[0] is not None, kv[0] or "")))
            if name == "Події":
                body += '<div class="muted" style="font-size:12px"><a href="/">мітки з прев\'ю</a></div>'
            if name in tree.COLLAPSED:
                out.append(f'<details class="lcat"><summary>{esc(name)} <span class="muted">({n_})</span></summary>{body}</details>')
            else:
                out.append(f'<div class="lcat"><div class="lcat-h">{esc(name)}</div>{body}</div>')
        from . import labelops
        pairs = labelops.similar_pairs(con, limit=checks.SESSION_LIMIT)
        if pairs:
            out.append("<h2>Можливо, одне й те саме</h2><p class='muted'>Ці мітки стоять майже на тих самих файлах. "
                       "Після об'єднання лишиться одна мітка зі спільною назвою.</p>")
            for a, b, share in pairs:
                self.offer([], [a["id"], b["id"]], "merge", share)
                out.append(f'<div class="event"><a href="/label/{a["id"]}">{esc(a["name"])}</a> і '
                           f'<a href="/label/{b["id"]}">{esc(b["name"])}</a> <span class="muted">— спільних файлів {share:.0%}</span> '
                           f'<form class="inline" method="post" action="/merge"><input type="hidden" name="id" value="{a["id"]}">'
                           f'<input type="hidden" name="into" value="{esc(b["name"])}"><input type="hidden" name="back" value="/labels">'
                           f'<button>Об\'єднати</button></form> '
                           f'<form class="inline" method="post" action="/label_pair"><input type="hidden" name="a" value="{a["id"]}">'
                           f'<input type="hidden" name="b" value="{b["id"]}"><input type="hidden" name="act" value="distinct">'
                           f'<input type="hidden" name="proposal" value="merge">'
                           f'<input type="hidden" name="back" value="/labels"><button>Це різні</button></form></div>')
        return page("Мітки", "".join(out))

    def dups(self, con, q):
        """Службова сторінка: усі групи дублікатів разом з тим, що пішло в кошик, і чому."""
        out = ["<h1>Можливі дублікати</h1>"
               f"<p>Порівняй схожі знімки. Вибрати окремий кадр для кошика або лишити всі можна "
               f"на сторінці <a href='/service/{quote(db.UNCERTAIN)}'>Невпевнено</a>.</p>"]
        exact = con.execute("""SELECT f.*, COUNT(o.id) AS n FROM files f JOIN origins o ON o.file_id=f.id
                               WHERE f.trashed_at IS NULL GROUP BY f.id HAVING n > 1 ORDER BY n DESC LIMIT 300""").fetchall()
        rows = con.execute("SELECT id, name FROM label_details WHERE type IN ('copies','similar') ORDER BY name DESC").fetchall()
        out.append(f"<h2>Групи: {len(rows)}</h2>")
        AS = {"копія": "та сама картинка", "версія": "можлива версія", "серія": "схожий кадр серії"}
        for r in rows:
            fr = con.execute("""SELECT f.*, fl.value FROM applied_statements fl JOIN files f ON f.id=fl.file_id
                                WHERE fl.label_id=? ORDER BY f.trashed_at IS NOT NULL, f.width*f.height DESC""",
                             (r["id"],)).fetchall()
            nm = self.names(con, [x["id"] for x in fr])
            tiles = []
            for x in fr:
                v = json.loads(x["value"] or "{}")
                fx = json.loads(x["extra"] or "{}")
                if x["trashed_at"]:
                    why = (fx.get("dedupe") or {}).get("чому", "у кошику")
                    badge = f' <span class="badge no">у кошику: {esc(why)}</span>'
                else:
                    badge = ' <span class="badge solid">в архіві</span>'
                t_ = self.tile(con, x, nm.get(x["id"], "?"),
                               extra=f'<br><span class="muted">{AS.get(v.get("як"), "")} · {x["width"]}×{x["height"]}</span>'
                                     f'<br>{badge}')
                tiles.append(f'<div class="gone">{t_}</div>' if x["trashed_at"] else t_)
            out.append(f'<div class="event"><div class="grid">{"".join(tiles)}</div></div>')
        out.append(f"<h2>Один файл у кількох місцях: {len(exact)}</h2><p class='muted'>Той самий вміст байт у байт "
                   "зберігається один раз; архів пам'ятає кожне місце.</p>")
        names = self.names(con, [x["id"] for x in exact])
        for x in exact:
            paths = "<br>".join(esc(r[0]) for r in con.execute("SELECT rel FROM origins WHERE file_id=? ORDER BY mtime, id",
                                                                   (x["id"],)))
            out.append(f'<div class="event" style="display:flex;gap:12px;align-items:flex-start">'
                       f'<div style="width:150px;flex:none">{self.tile(con, x, names.get(x["id"], "?"))}</div>'
                       f'<div class="muted" style="font-size:13px">{paths}</div></div>')
        return page("Дублікати", "".join(out))

    def file(self, con, q, fid):
        f = con.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
        if not f:
            return None
        ex = json.loads(f["extra"] or "{}")
        origins = con.execute("SELECT * FROM origins WHERE file_id=? ORDER BY COALESCE(mtime, seen_at), id", (fid,)).fetchall()
        name = origins[-1]["rel"].rsplit("/", 1)[-1] if origins else fid[:10]
        # оригінал відкривається в тій самій вкладці — «назад» повертає сюди
        if self.has_thumb(fid):
            big = f'<a href="/orig/{fid}" title="відкрити оригінал"><img src="/thumb/{fid}"></a>'
        else:
            big = f'<div class="tile"><div class="ph">{esc((f["ext"] or "?").lstrip(".").upper())}</div></div>'
        txt = db.get_result(con, fid, "text")
        text = ""
        if txt and txt.get("text"):
            if f["sensitive"]:
                from . import secrets
                text = (f'<h2>Текст <span class="badge warn">чутливе</span></h2>'
                        f'<pre class="text">{esc(secrets.mask(txt["text"][:20000]))}</pre>'
                        f'<details><summary class="muted">Показати без маскування</summary>'
                        f'<pre class="text">{esc(txt["text"][:20000])}</pre></details>')
            else:
                text = f'<h2>Текст</h2><pre class="text">{esc(txt["text"][:20000])}</pre>'
        ents = db.get_result(con, fid, "entities")
        if ents:
            text += "<h2>Знайдено в тексті</h2><table>" + "".join(
                f"<tr><th>{esc(k)}</th><td>{esc(', '.join(v))}</td></tr>" for k, v in ents.items()) + "</table>"
        rows = con.execute("""SELECT fl.*, l.name, l.type, l.parent_id, l.extra AS lextra, p.name AS pname,
                              p.type AS ptype FROM applied_statements fl
                              JOIN label_details l ON l.id=fl.label_id LEFT JOIN label_details p ON p.id=l.parent_id
                              WHERE fl.file_id=? ORDER BY l.type, p.name, l.name""", (fid,)).fetchall()
        # сумніви — не окрема мітка, а стан тієї мітки, щодо якої сумнів
        doubts, date_doubt = {}, ""
        for r in rows:
            if r["type"] == "service" and r["name"] == db.UNCERTAIN and r["value"]:
                v = json.loads(r["value"])
                if v.get("мітка") and not r["model"].startswith(("suggest:", "user:")):
                    doubts.setdefault(v["мітка"], []).append(v.get("чому", ""))
                elif r["model"] == "dates":
                    date_doubt = v.get("чому", "")
        grouped = {}
        for r in rows:
            grouped.setdefault(r["label_id"], []).append(r)

        # мітки — групами; технічне згорнуто; службове не показується зовсім
        from . import tree
        groups_ = {k: [] for k in tree.BRANCHES}
        extra_labels = []
        places = tree.file_places(con, fid)
        named_parents = tree.named_parents(con, fid)
        sub_parents = {r["parent_id"] for r in rows if r["type"] == "event" and r["parent_id"] and r["sign"] == 1}
        for lid_, rs in grouped.items():
            r0 = rs[0]
            if r0["type"] in ("space", "service", "copies", "similar", "letter"):
                continue
            rejection = any(r["source"] == "user" and r["sign"] < 0 for r in rs)
            user = any(r["attribution"] == "user" and r["sign"] > 0 for r in rs)
            historical = not user and any(r["attribution"] == "historical" and r["sign"] > 0 for r in rs)
            if rejection:
                continue                                      # «точно ні» — не показувати як мітку
            if r0["type"] == "event" and r0["parent_id"] == 0 and lid_ in sub_parents:
                continue                                      # подію видно через її частину: «Подія › частина»
            cat, sub_ = places.get(lid_, (tree.NEUTRAL, None))
            if r0["type"] == "event":
                mine_names = {x["name"] for x in rows if x["type"] in ("tag", "entity", "collection") and x["sign"] == 1}
                sub_part = "" if r0["name"] in mine_names else " › " + r0["name"]
                shown = (r0["pname"] + sub_part if r0["ptype"] == "event" and r0["pname"] else r0["name"])
            elif r0["type"] == "facet" and r0["pname"]:
                shown = (r0["pname"] + ": " if sub_ or cat in ("Люди", tree.SERVICE) else "") + r0["name"]
            else:
                shown = (sub_ + ": " if sub_ else "") + r0["name"]
                if lid_ in named_parents:
                    shown = named_parents[lid_] + " › " + shown
            groups_.setdefault(cat, [])
            # одна мітка — один вигляд; хто її поставив, система пам'ятає сама (твоя — найвища вага, не 100%)
            notes = list(doubts.get(lid_, [])) if not user else []
            if any(r["value"] and '"акцент"' in (r["value"] or "") for r in rs):
                shown += " (акцент)"
            q_ = '<span class="q-inline">?</span>' if notes else ""
            hidden = (f'<input type="hidden" name="f" value="{fid}"><input type="hidden" name="label_id" value="{lid_}">'
                      f'<input type="hidden" name="back" value="/file/{fid}">')
            ctl = ""
            if all(r["model"] == checks.DERIVED for r in rs):
                extra_labels.append(f'<a class="lchip" href="/label/{lid_}">{esc(shown)}</a>')
                continue
            if historical:
                ctl = (f'<form class="inline" method="post" action="/mark">{hidden}'
                       '<input type="hidden" name="review_old" value="1">'
                       '<button class="x yes" name="sign" value="1" title="Підтвердити стару мітку">✓</button>'
                       '<button class="x no" formaction="/drop" title="Прибрати стару мітку">×</button></form>')
                q_ = '<span class="q-inline" title="Походження старої мітки невідоме">?</span>'
            elif notes:
                self.offer([fid], [lid_], "membership",
                           max((r["confidence"] for r in rs if r["source"] == "model"), default=None))
                # система питає — так / ні (як на подіях)
                ctl = (f'<form class="inline" method="post" action="/mark">{hidden}'
                       f'<button class="x yes" name="sign" value="1" title="так, правильно">✓</button>'
                       f'<button class="x no" formaction="/drop" title="ні — прибрати з цього файлу">✗</button></form>')
            elif tree.removable(r0["type"], cat):                          # прибрати з цього файлу (зчитане з файлу — ні)
                ctl = (f'<form class="inline" method="post" action="/drop">{hidden}'
                       f'<button class="x" title="прибрати з цього файлу">×</button></form>')
            groups_[cat].append(
                f'<span class="lchip{" unsure" if notes else ""}" title="{esc("; ".join(notes))}">{q_}'
                f'<a href="/label/{lid_}">{esc(shown)}</a>{ctl}</span>'
                + (f'<div class="why" style="margin:2px 0 6px">{esc("; ".join(notes))}</div>' if notes else ""))
        from . import folders as fo
        for o in origins:                                     # історія файлу — для експорту назад у папки
            segs = " / ".join(f'<a class="muted" href="/folder?p={quote(pre)}" title="папка: що в ній, забути її">'
                              f'{esc(nm_)}</a>' for nm_, pre in fo.crumbs(o["rel"]))
            groups_[tree.SERVICE].append(f'<div class="muted" style="font-size:12px">{segs}'
                                         f'{" / " if segs else ""}{esc(o["rel"].rsplit("/", 1)[-1])}</div>')
        for o in con.execute("""SELECT o.rel FROM files d JOIN origins o ON o.file_id=d.id
                                WHERE d.trashed_at IS NOT NULL AND json_extract(d.extra,'$.dedupe.лишено')=?""", (fid,)):
            groups_[tree.SERVICE].append(f'<div class="muted" style="font-size:12px">{esc(o["rel"])} '
                                     f'<span class="badge">дубль, у кошику</span></div>')
        try:                                                  # «що це» (CLIP): what the graph thinks this picture is
            ko = clip.kind_of(con, fid)
        except Exception:
            ko = None
        if ko:
            kname, shares = ko
            rest = ", ".join(f"{k} {v * 100:.0f} %" for k, v in sorted(shares.items(), key=lambda x: -x[1]) if k != kname
                             and v >= 0.01)
            groups_.setdefault("Вигляд", []).insert(0, (
                f'<span class="lchip" title="так вирішив CLIP для графа «що це»; інші варіанти: {esc(rest or "—")}">'
                f'Що це: {esc(kname)} <span class="muted">{shares[kname] * 100:.0f} %</span>&nbsp;</span>'))
        blocks = []
        order = tree.order(groups_)
        for cat, items in ((k, groups_[k]) for k in order):
            if not items:
                continue
            body = "".join(items)
            if cat in tree.COLLAPSED:
                blocks.append(f'<details class="lcat"><summary>{cat} <span class="muted">({len(items)})</span></summary>'
                              f'{body}</details>')
            else:
                blocks.append(f'<div class="lcat"><div class="lcat-h">{cat}</div>{body}</div>')
        labels_html = "".join(blocks)
        if extra_labels:
            labels_html += '<details><summary>Показати ще мітки</summary>' + " ".join(extra_labels) + "</details>"
        dsrc = DATE_SRC_UA.get(f["date_source"], f["date_source"] or "")
        date_cell = (f'{(f["taken_at"] or "").replace("T", " ")} <span class="muted">(з: {esc(dsrc)})</span>'
                     + (f'<div style="color:#7a5306;font-size:13px"><span class="q-inline">?</span>{esc(date_doubt)}</div>'
                        if date_doubt else ""))
        # дата: можна поставити свою (телефон збився з часовим поясом, а в назві — правильна)
        opts = []
        for src_, label_ in (("exif", "з EXIF"), ("filename", "з назви")):
            d_ = ex.get(f"date_{src_}")
            if d_ and d_[:16] != (f["taken_at"] or "")[:16]:
                opts.append(f'<button name="use" value="{src_}">взяти {label_}: {esc(d_[:16].replace("T", " "))}</button> ')
        date_cell += (f'<details style="margin-top:4px"><summary class="muted" style="font-size:12px;cursor:pointer">'
                      f'змінити дату</summary><form method="post" action="/set_date">'
                      f'<input type="hidden" name="f" value="{fid}"><input type="hidden" name="back" value="/file/{fid}">'
                      f'{"".join(opts)}<input type="datetime-local" name="date" value="{esc((f["taken_at"] or "")[:16])}"> '
                      f'<button>Зберегти свою</button>'
                      + (' <button name="use" value="clear">повернути автоматичну</button>' if ex.get("date_user") else "")
                      + '</form></details>')
        meta = [("Тип", f'{process.KIND_UA.get(f["kind"], f["kind"])} ({f["sniffed"]})'),
                ("Розмір", f'{f["size"] / 1e6:.2f} МБ' if f["size"] > 1e5 else f'{f["size"] / 1e3:.1f} КБ'),
                ("Дата", date_cell)]
        if f["width"]:
            meta.append(("Розмір зображення", f'{f["width"]}×{f["height"]}'))
        meta.append(("Назва файлу", f'<span class="muted">{esc(name)}</span>'))
        if ex.get("gps"):
            la, lo = ex["gps"]
            meta.append(("GPS", f'<a href="https://www.openstreetmap.org/?mlat={la}&mlon={lo}#map=14/{la}/{lo}">{la}, {lo}</a>'))
        if ex.get("duration"):
            meta.append(("Тривалість", f'{ex["duration"]} с'))
        if ex.get("title"):
            meta.append(("Назва в документі", esc(ex["title"])))
        if ex.get("pages"):
            meta.append(("Сторінок", ex["pages"]))
        if f["parse_state"] != "ok":
            meta.append(("Розбір", "вміст не розібрано (формат поки не підтримується)"))
        mtab = "".join(f"<tr><th>{k}</th><td>{v}</td></tr>" for k, v in meta)

        # поруч — окремими розділами, що згортаються
        def section(title, sql, args, open_=True):
            rs = con.execute(sql, args).fetchall()
            if not rs:
                return ""
            return (f'<details{" open" if open_ else ""} class="near"><summary><b>{title}</b> '
                    f'<span class="badge">{len(rs)}</span></summary>{self.grid(con, rs)}</details>')
        same_label = """SELECT DISTINCT f.* FROM applied_statements a JOIN label_details l ON l.id=a.label_id AND l.type IN ({t})
                        JOIN applied_statements b ON b.label_id=a.label_id AND b.sign=1 JOIN files f ON f.id=b.file_id
                        WHERE a.file_id=? AND a.sign=1 AND b.file_id<>? ORDER BY f.taken_at LIMIT {n}"""
        near = (section("Можливі дублікати цього файлу", same_label.format(t="'copies','similar'", n=60), (fid, fid))
                + section("Та сама подія", same_label.format(t="'event'", n=120), (fid, fid))
                + section("З того самого листа", same_label.format(t="'letter'", n=60), (fid, fid))
                + section("З твоїми мітками", same_label.format(t="'tag','entity','collection'", n=120), (fid, fid),
                          open_=False))
        similar_link = (f'<p><a href="/similar/{fid}">Знайти схожі за виглядом →</a></p>'
                        if con.execute("SELECT 1 FROM embeddings WHERE file_id=?", (fid,)).fetchone() else "")
        add = (f'<details class="addl"><summary>+ мітка</summary><form method="post" action="/mark">'
               f'<input type="hidden" name="f" value="{fid}"><input type="hidden" name="back" value="/file/{fid}">'
               f'<input name="label" list="labnames" placeholder="почни писати — підкажу наявні" autofocus '
               f'style="width:240px" ondrop="return false" maxlength="165"> <button class="yes" name="sign" value="1">Додати</button>'
               f'</form></details>{self.label_names(con)}')
        desc = db.get_result(con, fid, "describe")
        desch = ""
        if desc and desc.get("description"):
            desch = (f'<h2>Опис</h2><p>{md_links(desc["description"], con)}</p>'
                     f'<p class="muted" style="font-size:12px">{esc(desc.get("model", ""))} — з урахуванням міток і події</p>')
        hid = f'<input type="hidden" name="f" value="{fid}"><input type="hidden" name="back" value="/file/{fid}">'
        if f["trashed_at"]:
            dd = ex.get("dedupe") or {}
            dwhy = (f' Попередня причина переміщення: {esc(dd.get("чому", ""))}. Для порівняння — <a href="/file/{esc(dd["лишено"])}">цей файл</a>.'
                    if dd.get("лишено") else "")
            trash = (f'<div class="event" style="background:#f6e3b8">У кошику з {esc(f["trashed_at"][:16].replace("T", " "))}.{dwhy} '
                     f'<form class="inline" method="post" action="/restore">{hid}<button class="yes">↩ Відновити</button></form></div>')
        else:
            trash = (f'<form class="inline" method="post" action="/trash">{hid}'
                     f'<button title="файл лишається на диску, можна відновити">🗑 У кошик</button></form>')
        kind_ = process.KIND_UA.get(f["kind"], "файл")
        heading = f'{kind_[:1].upper()}{kind_[1:]} · {(f["taken_at"] or "")[:16].replace("T", " ")}'
        toast = ""
        dropped = (q.get("dropped") or [""])[0]
        if label_schema.uuid_text(dropped):
            dn = con.execute("SELECT name FROM label_details WHERE id=?", (dropped,)).fetchone()
            if dn:
                toast = (f'<div class="toast">Прибрано «{esc(dn[0])}» з цього файлу. <form class="inline" method="post" '
                         f'action="/undrop"><input type="hidden" name="f" value="{fid}"><input type="hidden" name="label_id" '
                         f'value="{dropped}"><input type="hidden" name="was" value="{esc((q.get("was") or [""])[0])}">'
                         f'<input type="hidden" name="back" value="/file/{fid}"><button>↩ Повернути</button></form></div>')
        return page(heading, f"""{toast}<h1>{esc(heading)}</h1>{trash if f["trashed_at"] else ""}<div class="two"><div class="big">{big}
<p><a href="/orig/{fid}">Відкрити оригінал</a> {"" if f["trashed_at"] else trash}</p>{similar_link}<table>{mtab}</table></div>
<div>{desch}<h2>Мітки</h2>{labels_html}{self.exp_card(con, fid)}{add}
{text}</div></div><h2>Поруч</h2>{near or '<p class="muted">Нічого.</p>'}""")

    def search(self, con, q):
        query = (q.get("q") or [""])[0].strip()
        if not query:
            rows = con.execute("SELECT * FROM files ORDER BY taken_at DESC LIMIT 300").fetchall()
            return page("Усі файли", f"<h1>Усі файли</h1>{self.grid(con, rows, check=True)}{self.bulk_bar('/search?q=')}")
        toks = [t for t in re.findall(r"[^\W_]+", query, re.U)]
        if not toks:
            return page("Пошук", "<h1>Пошук</h1><p>Порожній запит.</p>")
        labels = label_schema.search(con, query)
        def result_name(r):
            return esc(r["name"]) + (f' <small>({esc(r["alias"])})</small>' if r["alias"] else "")
        found_labels = ("<h2>Мітки</h2><p>" + " ".join(
            f'<a class="lchip" href="/label/{r["id"]}">{result_name(r)}</a>' for r in labels) + "</p>"
                        if labels else "")
        fts = " ".join(f'"{stem(t)}"*' for t in toks)
        rows = con.execute("""SELECT f.*, snippet(search, 3, '[', ']', '…', 12) AS snip FROM search
                              JOIN files f ON f.id=search.file_id WHERE search MATCH ? ORDER BY rank LIMIT 300""",
                           (fts,)).fetchall()
        matched_aliases = [r["id"] for r in labels if r["alias"]]
        if matched_aliases:
            seen = {r["id"] for r in rows}
            rows.extend(r for r in con.execute("""SELECT DISTINCT f.*, '' AS snip FROM files f
                JOIN applied_statements s ON s.file_id=f.id WHERE f.trashed_at IS NULL AND s.sign=1
                AND s.label_id IN (SELECT value FROM json_each(?)) AND NOT EXISTS
                (SELECT 1 FROM label_statements veto WHERE veto.file_id=f.id AND veto.label_id=s.label_id
                 AND veto.source='user' AND veto.sign=-1) ORDER BY f.taken_at DESC LIMIT 300""",
                (db.dumps(matched_aliases),)) if r["id"] not in seen and r["id"] not in self.hidden(con))
        names = self.names(con, [r["id"] for r in rows])
        tiles = "".join(self.tile(con, r, names.get(r["id"], "?"), check=True,
                                  extra=f'<br><span class="muted" style="white-space:normal;font-size:11px">{esc(r["snip"] or "")}</span>'
                                  if r["snip"] and not r["sensitive"] else "") for r in rows)
        seen = {r["id"] for r in rows}
        visual = ""
        if clip.can_search(con):
            try:
                strong, weak = clip.search_text(con, query)
            except Exception as e:
                strong, weak, visual = [], [], f'<p class="muted">Пошук за змістом не спрацював: {esc(str(e))}</p>'
            strong = [h for h in strong if h[0] not in seen]
            weak = [h for h in weak if h[0] not in seen]
            if strong or weak:
                allh = strong + weak
                frows = {r["id"]: r for r in con.execute(
                    f"SELECT * FROM files WHERE id IN ({','.join('?' * len(allh))})", [h[0] for h in allh])}
                visual = (f'<h2>За змістом картинок <span class="badge">{len(strong)}</span></h2>'
                          + (self.grid(con, [frows[h[0]] for h in strong if h[0] in frows], check=True) if strong
                             else '<p class="muted">Нічого явно схожого.</p>'))
                if weak:
                    visual += (f'<details style="margin-top:14px"><summary class="muted">Менш схожі ({len(weak)})</summary>'
                               + self.grid(con, [frows[h[0]] for h in weak if h[0] in frows], check=True) + "</details>")
        else:
            visual = '<p class="muted">Пошук за змістом картинок з\'явиться, коли встановлено CLIP і розібрано фото.</p>'
        return page(f"Пошук: {query}", f'<h1>Пошук: «{esc(query)}»</h1>{found_labels}'
                                       f'<h2>У назвах, папках, тексті й мітках <span class="badge">{len(rows)}</span></h2>'
                                       f'<div class="grid">{tiles}</div>{visual}{self.bulk_bar("/search?q=" + quote(query))}')

    def similar(self, con, q, fid):
        f = con.execute("SELECT * FROM files WHERE id=?", (fid,)).fetchone()
        if not f:
            return None
        hits = clip.similar(con, fid) if clip.available() else []
        frows = {r["id"]: r for r in con.execute(
            f"SELECT * FROM files WHERE id IN ({','.join('?' * len(hits))})", [h[0] for h in hits])} if hits else {}
        name = self.names(con, [fid]).get(fid, fid[:10])
        return page(f"Схожі на {name}", f'<h1>Схожі за виглядом на «{esc(name)}»</h1>'
                                       f'<div style="width:220px">{self.tile(con, f, name)}</div>'
                                       f'<p class="muted">Найсхожіші — першими. Виділи свої й постав мітку внизу.</p>'
                                       f'{self.grid(con, [frows[h[0]] for h in hits if h[0] in frows], check=True)}'
                                       f'{self.bulk_bar("/similar/" + fid)}')

    def journal(self, con, q):
        rows = con.execute("SELECT * FROM journal ORDER BY id DESC LIMIT 300").fetchall()
        ACT = {"vision": "модель зору", "process": "розбір", "trash": "у кошик", "restore": "з кошика",
               "mark": "мітка", "unmark": "зняв мітку", "drop": "прибрав мітку", "undrop": "повернув мітку",
               "rename": "перейменування", "events-error": "помилка перерахунку подій", "set-date": "своя дата", "keep-all": "лишити всі",
               "delete-label": "видалив мітку", "spread": "мітку поставила система", "undo": "повернуто",
               "merge-auto": "мітки злила система", "merge": "об'єднання міток", "distinct": "мітки різні",
               "part-of": "мітка — частина іншої", "forget-folder": "забув папку", "hide-label": "сховав файли мітки",
               "unhide-label": "знову показав файли мітки",
               "pause": "звільнив комп'ютер (пауза)", "resume": "рахувати далі"}
        tr = []
        for r in rows:
            d = json.loads(r["data"] or "{}")
            what = esc(r["data"][:300])
            if r["action"] == "merge-auto":
                what = (f'«{esc(d.get("src", {}).get("name", ""))}» + «{esc(d.get("tgt_name", ""))}» → '
                        f'«<a href="/label/{esc(r["entity_id"])}">{esc(d.get("name", ""))}</a>» — {esc(d.get("чому", ""))}')
            if r["action"] == "forget-folder":
                what = (f'«{esc(r["entity_id"])}»: прибрано місць {len(d.get("rows", []))}, '
                        f'у кошик {len(d.get("trashed", []))} файлів, що лежали лише там')
            if r["action"] == "spread":
                what = (f'«<a href="/label/{esc(r["entity_id"])}">{esc(d.get("name", ""))}</a>» на {len(d.get("files", []))} '
                        f'файлів — {esc(d.get("чому", ""))}')
            undo = ""
            if d.get("скасовано"):
                sk = d["скасовано"].get("пропущено", 0)
                undo = '<span class="badge">повернуто</span>' + (
                    f' <span class="muted" style="font-size:12px">{sk} файлів ти вже змінював після — їх не чіпав</span>' if sk else "")
            elif r["action"] in ("spread", "trash", "merge-auto", "forget-folder"):
                undo = (f'<form class="inline" method="post" action="/undo"><input type="hidden" name="id" value="{r["id"]}">'
                        f'<input type="hidden" name="back" value="/journal"><button>↩ Повернути</button></form>')
            tr.append(f'<tr><td class="muted">{esc(r["at"][:19].replace("T", " "))}</td>'
                      f'<td>{esc(ACT.get(r["action"], r["action"]))}</td><td>{esc(r["entity"])} {esc(r["entity_id"][:12] if r["entity"] != "folder" else "")}</td>'
                      f'<td style="font-size:12px">{what}</td><td>{undo}</td></tr>')
        return page("Журнал", "<h1>Журнал змін</h1><p class='muted'>«Повернути» відкочує лише саму цю дію. "
                              "Те, що ти змінював пізніше на тих самих файлах, лишається, як ти вирішив.</p>"
                              f"<table><tr><th>Коли</th><th>Дія</th><th>Що</th><th>Дані</th><th></th></tr>{''.join(tr)}</table>")

    def undo(self, con, form):
        """Відкотити одну дію з журналу. Конфлікти: файли, які ти змінював після цієї дії, не чіпаються —
        твоє пізніше рішення важливіше за відкат."""
        jid = (form.get("id") or [""])[0]
        if not jid.isdigit():
            return
        with con:
            row = con.execute("SELECT * FROM journal WHERE id=?", (int(jid),)).fetchone()
            if not row:
                return
            d = json.loads(row["data"] or "{}")
            if d.get("скасовано"):
                return
            skipped = 0
            if row["action"] == "spread":
                lid = label_schema.existing_id(con, row["entity_id"])
                if not con.execute("SELECT 1 FROM labels WHERE id=?", (lid,)).fetchone():
                    return
                for f in d.get("files", []):
                    later = con.execute("""SELECT 1 FROM applied_statements WHERE file_id=? AND label_id=? AND source='user'
                                           AND updated_at > ?""", (f, lid, row["at"])).fetchone()
                    if later:
                        skipped += 1
                        continue
                    self.decision(con).record("reject", files=[f], labels=[lid], details={"journal": row["id"]})
                    con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND model='spread'", (f, lid))
                    # щоб не повернулась з наступною перевіркою — «тут не треба»
                    db.assign(con, f, lid, "user", sign=-1, confidence=checks.statement_weight(con, lid),
                              statement_source="set", attribution="user")
                    con.execute("UPDATE label_statements SET solid=1, sign=-1 WHERE file_id=? AND label_id=? AND source='user'",
                                (f, lid))
                    process.reindex_labels(con, f)
            elif row["action"] == "forget-folder":
                from . import folders as fo
                skipped = fo.unforget(con, d)
            elif row["action"] == "merge-auto":
                from . import labelops
                self.decision(con).record("split", labels=[label_schema.existing_id(con, row["entity_id"])], details={"journal": row["id"]})
                labelops.unmerge(con, label_schema.existing_id(con, row["entity_id"]), d)
            elif row["action"] == "trash":
                f = row["entity_id"]
                if con.execute("SELECT trashed_at FROM files WHERE id=?", (f,)).fetchone()[0]:
                    con.execute("UPDATE files SET trashed_at=NULL WHERE id=?", (f,))
                    dups.keep_flag(con, f)
                    db.enqueue(con, "regroup", "", 0, priority=40)
                else:
                    skipped = 1
            else:
                return
            d["скасовано"] = {"коли": db.now(), "пропущено": skipped}
            con.execute("UPDATE journal SET data=? WHERE id=?", (db.dumps(d), row["id"]))
            db.log(con, "undo", "journal", row["id"], {"дія": row["action"], "пропущено": skipped}, user_id=1)

    # ------------------------------------------------------------ дії
    def mark(self, con, form):
        """Ручна мітка «залізобетон» на один чи кілька файлів."""
        fids = [x for x in form.get("f", []) if re.fullmatch(r"[0-9a-f]{64}", x)]
        sign = -1 if (form.get("sign") or ["1"])[0] == "-1" else 1
        name = (form.get("label") or [""])[0].strip()
        lid = label_schema.existing_id(con, (form.get("label_id") or [""])[0])
        typ = (form.get("type") or ["tag"])[0]
        if typ not in ("tag", "entity", "event", "collection"):
            typ = "tag"
        if not fids:
            return
        name, alias = label_links_text.parse(name) if name else ("", None)
        if name and not valid_name(name):
            return
        with con:
            if name:
                lid = find_label(con, name, typ) or db.label_id(con, typ, name, author=1)
            elif not label_schema.uuid_text(lid):
                return
            lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
            if not lab:
                return
            if alias:
                label_links_text.add(con, lid, alias)
            capture = self.decision(con)
            review_old = (form.get("review_old") or [""])[0] == "1"
            weight = checks.statement_weight(con, lid)
            for fid in dict.fromkeys(fids):
                action = capture.record("reject" if sign == -1 else "confirm" if review_old else "set",
                                        files=[fid], labels=[lid], proposal_kind="membership", details={"sign": sign})
                if lab["type"] == "service" and lab["name"] == db.SENSITIVE:
                    fx = json.loads(con.execute("SELECT extra FROM files WHERE id=?", (fid,)).fetchone()[0])
                    fx["sensitive_user"] = sign == 1
                    con.execute("UPDATE files SET sensitive=?, extra=? WHERE id=?", (1 if sign == 1 else 0, db.dumps(fx), fid))
                db.assign(con, fid, lid, "user", sign=sign, confidence=weight,
                          statement_source="confirmed" if action == "confirm" else "set", attribution="user")
                con.execute("UPDATE label_statements SET solid=1, sign=? WHERE file_id=? AND label_id=? AND source='user'",
                            (sign, fid, lid))
                db.log(con, "mark", "file", fid, {"label": lid, "sign": sign}, user_id=1)
                unsure = db.label_id(con, "service", db.UNCERTAIN)
                con.execute("""DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='model'
                               AND model IN (?, ?)""", (fid, unsure, f"events:{lid}", f"suggest:{lid}"))
                if sign == -1:
                    con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='model' AND model IN ('suggest','clip-suggest')",
                                (fid, lid))
                con.execute("""DELETE FROM label_statements WHERE file_id=? AND source='model' AND model='secrets'
                               AND label_id=?""", (fid, db.label_id(con, "service", db.UNCERTAIN))) \
                    if lab["name"] == db.SENSITIVE else None
                process.reindex_labels(con, fid)
            checks.derive(con, fids)
            if lab["type"] == "event":
                db.enqueue(con, "regroup", "", 0, priority=40)
            # перевірка інших файлів з цією міткою — лише у фонову чергу, не зараз
            db.enqueue(con, "recheck", "", lid, priority=90)

    def unmark(self, con, form):
        """Зняти своє «залізобетон» — рішення знову за системою."""
        fids = [x for x in form.get("f", []) if re.fullmatch(r"[0-9a-f]{64}", x)]
        lid = label_schema.existing_id(con, (form.get("label_id") or [""])[0])
        if not (fids and label_schema.uuid_text(lid)):
            return
        with con:
            capture = self.decision(con)
            for fid in dict.fromkeys(fids):
                capture.record("remove", files=[fid], labels=[lid])
                con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='user'", (fid, lid))
                db.log(con, "unmark", "file", fid, {"label": lid}, user_id=1)
                process.reindex_labels(con, fid)
            if con.execute("SELECT 1 FROM label_details WHERE id=? AND type='event'", (lid,)).fetchone():
                db.enqueue(con, "regroup", "", 0, priority=40)
            db.enqueue(con, "recheck", "", lid, priority=90)

    def merge(self, con, form):
        """Об'єднати мітку з іншою («HML» і «Андрій» — одне й те саме). Файли переходять до цільової,
        стара назва стає псевдонімом: впишеш «HML» — потрапить у «Андрій»."""
        lid = label_schema.existing_id(con, (form.get("id") or [""])[0])
        into = (form.get("into") or [""])[0].strip()
        if not (label_schema.uuid_text(lid) and into and valid_name(into)):
            return None
        from . import labelops
        with con:
            src = con.execute("SELECT * FROM label_details WHERE id=?", (lid,)).fetchone()
            if not src:
                return None
            row = con.execute("""SELECT id FROM label_details WHERE name=? AND (level='shared' OR author IS NULL OR author=1) AND (type IN ('tag','entity','collection')
                                 OR (type='event' AND parent_id=0)) ORDER BY type='event' DESC LIMIT 1""", (into,)).fetchone()
            tgt = row[0] if row else (find_label(con, into) or db.label_id(con, "tag", into, author=1))
            if tgt == src["id"]:
                return None
            self.decision(con).record("merge", labels=[src["id"], tgt], proposal_kind="merge")
            tgt, fids = labelops.merge(con, src["id"], tgt)
            for fid in fids:
                process.reindex_labels(con, fid)
        return f"/label/{tgt}"

    def delete_label(self, con, form):
        """Видалити мітку. Твою — повністю (з усіх файлів). Автоматичну подію — «це не подія»:
        система запам'ятовує цей набір файлів і більше не збирає його в подію.
        Ознаки (папка, камера…) не видаляються — це зчитане з файлу."""
        lid = label_schema.existing_id(con, (form.get("id") or [""])[0])
        if not label_schema.uuid_text(lid):
            return "/labels"
        with con:
            lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
            if not lab or lab["type"] in ("facet", "service", "space", "copies", "similar", "letter"):
                return "/labels"
            ids = [lab["id"]] + [r[0] for r in con.execute("SELECT id FROM label_details WHERE parent_id=? AND type='event'",
                                                             (lab["id"],))]
            fids = [r[0] for r in con.execute(
                f"SELECT DISTINCT file_id FROM applied_statements WHERE label_id IN ({','.join('?' * len(ids))})", ids)]
            self.decision(con).record("remove", labels=ids, details={"files": fids})
            if lab["type"] == "event" and lab["parent_id"] == 0:
                row = con.execute("SELECT value FROM meta WHERE key='dismissed_events'").fetchone()
                dismissed = json.loads(row[0]) if row else []
                dismissed.append(sorted(fids))
                con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('dismissed_events', ?)",
                            (db.dumps(dismissed[-500:]),))
                label_schema.sync_meta(con, "dismissed_events")
            unsure = db.label_id(con, "service", db.UNCERTAIN)
            for i in ids:
                con.execute("DELETE FROM label_statements WHERE label_id=?", (i,))
                con.execute("DELETE FROM label_statements WHERE label_id=? AND json_extract(value,'$.мітка')=?", (unsure, i))
                con.execute("DELETE FROM label_details WHERE id=?", (i,))
            for fid in fids:
                process.reindex_labels(con, fid)
            db.log(con, "delete-label", "label", lab["id"], {"name": lab["name"], "type": lab["type"], "files": fids},
                   user_id=1)
            db.enqueue(con, "recheck", "", priority=90)
        return "/events" if lab["type"] == "event" else "/labels"

    def drop(self, con, form):
        """Прибрати мітку з файлу(ів): твою — просто зникає, автоматичну — система запам'ятовує
        «тут не треба» й більше її сюди не ставить. Повертає, чи стояла вона там як твоя (для «Повернути»)."""
        fids = [x for x in form.get("f", []) if re.fullmatch(r"[0-9a-f]{64}", x)]
        name = (form.get("label") or [""])[0].strip()
        lid = label_schema.existing_id(con, (form.get("label_id") or [""])[0])
        lid = find_label(con, name) if name else (lid if label_schema.uuid_text(lid) else None)
        if not (fids and lid):
            return None, None
        was = None
        with con:
            lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
            if not lab:
                return None, None
            capture = self.decision(con)
            for fid in dict.fromkeys(fids):
                capture.record("reject", files=[fid], labels=[lid], proposal_kind="membership")
                prev = con.execute("SELECT sign FROM applied_statements WHERE file_id=? AND label_id=? AND source='user'",
                                   (fid, lid)).fetchone()
                was = 1 if prev and prev[0] == 1 else 0
                if lab["type"] in ("tag", "entity", "collection"):
                    con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source<>'user'", (fid, lid))
                db.assign(con, fid, lid, "user", sign=-1, confidence=checks.statement_weight(con, lid), statement_source="set", attribution="user")
                con.execute("UPDATE label_statements SET solid=1, sign=-1 WHERE file_id=? AND label_id=? AND source='user'",
                            (fid, lid))
                for why in (f"suggest:{lid}", f"events:{lid}", f"user:{lid}"):
                    db.clear_uncertain(con, fid, why)
                process.reindex_labels(con, fid)
                db.log(con, "drop", "file", fid, {"label": lid, "name": lab["name"], "was": was}, user_id=1)
            db.enqueue(con, "recheck", "", lid, priority=90)
            if lab["type"] == "event":
                db.enqueue(con, "regroup", "", 0, priority=40)
        return lid, was

    def undrop(self, con, form):
        """«Повернути» після ×: мітка знову на файлі (як була)."""
        fid = (form.get("f") or [""])[0]
        lid = label_schema.existing_id(con, (form.get("label_id") or [""])[0])
        if not (re.fullmatch(r"[0-9a-f]{64}", fid) and label_schema.uuid_text(lid)):
            return
        with con:
            was = (form.get("was") or [""])[0] == "1"
            prior = None
            if was:
                row = con.execute("""
                    SELECT evidence FROM decisions d
                    WHERE action='reject' AND EXISTS (SELECT 1 FROM json_each(d.files) WHERE value=?)
                    AND EXISTS (SELECT 1 FROM json_each(d.label_uuids) WHERE value=?)
                    ORDER BY id DESC LIMIT 1
                    """, (fid, lid)).fetchone()
                if row:
                    old = json.loads(row[0]).get("files", [])
                    prior = next((entry for item in old for entry in item["before"]
                                  if entry["source"] == "user" and entry["sign"] == 1), None)
            self.decision(con).record("set" if was else "remove", files=[fid], labels=[lid],
                                      details={"undo": "reject"})
            if was:
                db.assign(con, fid, lid, "user", confidence=prior["confidence"] if prior else checks.statement_weight(con, lid),
                          statement_source=(prior or {}).get("statement_source") or "set",
                          attribution=(prior or {}).get("attribution") or "historical")
            else:
                con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source='user'", (fid, lid))
            process.reindex_labels(con, fid)
            db.log(con, "undrop", "file", fid, {"label": lid}, user_id=1)
            db.enqueue(con, "recheck", "", lid, priority=90)
            db.enqueue(con, "regroup", "", 0, priority=40)

    def trash(self, con, form, restore=False):
        """У кошик: файл зникає з подій, міток і пошуку, але лишається на диску (поки є місце).
        Нічого не видаляється назавжди без окремої дії."""
        fids = [x for x in form.get("f", []) if re.fullmatch(r"[0-9a-f]{64}", x)]
        if not fids:
            return
        with con:
            for fid in fids:
                con.execute("UPDATE files SET trashed_at=? WHERE id=?", (None if restore else db.now(), fid))
                if restore:
                    dups.keep_flag(con, fid)          # повернув дубль — значить, він потрібен
                db.log(con, "restore" if restore else "trash", "file", fid, {}, user_id=1)
            db.enqueue(con, "regroup", "", 0, priority=40)

    def set_date(self, con, form):
        """Твоя дата файлу — понад EXIF і назву. Розбір файлу й події перераховуються у фоні."""
        fid = (form.get("f") or [""])[0]
        if not re.fullmatch(r"[0-9a-f]{64}", fid):
            return
        use = (form.get("use") or [""])[0]
        raw = (form.get("date") or [""])[0].strip()
        with con:
            ex = json.loads(con.execute("SELECT extra FROM files WHERE id=?", (fid,)).fetchone()[0] or "{}")
            if use == "clear":
                ex.pop("date_user", None)
            else:
                val = ex.get(f"date_{use}") if use in ("exif", "filename") else raw
                try:
                    from datetime import datetime
                    ex["date_user"] = datetime.fromisoformat(val).isoformat()
                except (TypeError, ValueError):
                    return
                con.execute("UPDATE files SET taken_at=?, date_source='user' WHERE id=?", (ex["date_user"], fid))
            con.execute("UPDATE files SET extra=? WHERE id=?", (db.dumps(ex), fid))
            db.log(con, "set-date", "file", fid, {"date": ex.get("date_user")}, user_id=1)
            db.enqueue(con, "parse", fid, priority=5)

    def exp_result(self, con):
        """The experiment result, parsed once per analysis (it is ~1 MB of JSON)."""
        row = con.execute("SELECT value FROM meta WHERE key='experiment'").fetchone()
        if not row:
            return None
        key = row[0]
        if EXP_CACHE.get("key") != key:
            res = json.loads(row[0])
            if res.get("version", 1) >= 4:
                res["pos"] = {f: i for i, f in enumerate(res["ids"])}
            EXP_CACHE.update(res=res, key=key)
        return EXP_CACHE["res"]

    def exp_card(self, con, fid):
        """File card: which experiment background / thing / shoot this frame is in (links)."""
        res = self.exp_result(con)
        if not res or res.get("version", 1) < 4:
            return ""
        i = res["pos"].get(fid)
        if i is None:
            return ""
        bits = []
        if res["shoot_of"][i]:
            st = res["sets"][res["shoot_of"][i] - 1]
            bits.append(f'<a href="/experiment?shoot={st["id"]}">зйомка {esc(st["day"])} · {st["n"]} фото</a>')
        if res["bg_of"][i]:
            bits.append(f'<a href="/experiment?bg={res["bg_of"][i]}">фон {res["bg_of"][i]}</a>')
        else:
            bits.append('<span class="muted">фон — без групи</span>')
        if res["thing_of"][i]:
            bits.append(f'<a href="/experiment?thing={res["thing_of"][i]}">річ {res["thing_of"][i]}</a>')
        else:
            bits.append('<span class="muted">річ — без групи</span>')
        return ('<div class="lcat"><div class="lcat-h">Експеримент</div>' + " · ".join(bits) + '</div>')

    def folder(self, con, q):
        """A folder the files came from: its subfolders and what «Забути цю папку» would do."""
        from . import folders as fo
        pre = (q.get("p") or [""])[0].strip("/")
        out = []
        crumbs = ['<a href="/folder">Усі папки</a>'] + [
            f'<a href="/folder?p={quote(p_)}">{esc(n_)}</a>' for n_, p_ in fo.crumbs(pre + "/x")] if pre else []
        if crumbs:
            out.append("<p>" + " / ".join(crumbs) + "</p>")
        out.append(f"<h1>{esc(pre.rsplit('/', 1)[-1]) if pre else 'Папки, звідки взято файли'}</h1>")
        subs = fo.children(con, pre)
        if pre:
            s_ = fo.summary(con, pre)
            if not s_["placements"]:
                out.append("<p class='muted'>У цій папці архів не має жодного файлу (можливо, її вже забуто).</p>")
                return page("Папка", "".join(out))
            out.append(f"<p>Файлів у цій папці й нижче: <b>{s_['files']}</b> (місць: {s_['placements']}). "
                       f"З них лежать ще й деінде: <b>{s_['keep']}</b>, лише тут: <b>{len(s_['only_here'])}</b>.</p>")
            out.append("<details class='lcat' open><summary>Забути цю папку</summary>"
                       "<p>Архів прибере лише те, що ці файли <b>лежали в цій папці</b> (і в її підпапках): папка перестане "
                       "впливати на події, дати й мітки. Самі файли й інші їхні місця лишаються. "
                       f"{len(s_['only_here'])} файлів, які лежали лише тут, підуть у кошик, як завжди. "
                       "Скасувати можна в журналі («↩ Повернути»).</p>"
                       f"<form method='post' action='/forget_folder'><input type='hidden' name='p' value='{esc(pre)}'>"
                       "<label><input type='checkbox' name='sure' value='1' required> так, це тестова / зайва папка</label> "
                       f"<button class='no'>Забути «{esc(pre.rsplit('/', 1)[-1])}»</button></form></details>")
            if s_["only_here"]:
                sample = self.visible(con, s_["only_here"])[:24]
                out.append(f"<h2>Лежать лише тут ({len(s_['only_here'])})</h2><div class='strip' style='flex-wrap:wrap'>"
                           + "".join(self.mini(f) for f in sample)
                           + "</div>")
        if subs:
            out.append(f"<h2>Підпапки ({len(subs)})</h2><table><tr><th>Папка</th><th>Місць файлів</th></tr>"
                       + "".join(f'<tr><td><a href="/folder?p={quote((pre + "/" if pre else "") + n_)}">{esc(n_)}</a></td>'
                                 f'<td>{c_}</td></tr>' for n_, c_ in subs) + "</table>")
        return page("Папка", "".join(out))

    def fusion_event(self, con, res, k, when):
        """One event of «Графи»: all its files, why they hold together, and, for the pieces lying near it
        in time, why they are apart — the average of each graph's votes over the pairs between them."""
        mq_ = getattr(self._tl, "mq", "")
        from . import facts, fusion as fu
        groups = res["groups"]
        F = facts.load(con)
        idx = {f.id: i for i, f in enumerate(F)}
        model = fu.Model.from_table(res["weights"], res["prior"], graphs=fu.event_graphs(res.get("outing")),
                                    params=res.get("params"))

        def span_of(gids):
            ds = sorted((when.get(f) or "") for f in gids if when.get(f))
            return (ds[0], ds[-1]) if ds else ("", "")

        def span_txt(a, b):
            return a[:10] if a[:10] == b[:10] else f"{a[:10]} — {b[:10]}"

        def votes_table(ex, apart):
            if not ex.get("pairs"):
                return "<p class='muted'>Нема пар для порівняння.</p>"
            rows = [f"<tr><td><b>будь-які два файли</b></td><td class='muted'>вихідна точка: два випадкові файли "
                    f"архіву майже ніколи не з однієї зйомки</td><td style='text-align:right'>{ex['start']:+.1f}</td></tr>"]
            for r in sorted(ex["graphs"], key=lambda r: r["vote"] if apart else -r["vote"]):
                v = r["vote"]
                seen = (f"найчастіше «{esc(r['level'])}» ({r['share'] * 100:.0f} % пар)" if r["known"]
                        else "не знає")
                if r["known"] and r["known"] < 0.95:
                    seen += f", знає для {r['known'] * 100:.0f} % пар"
                if r["graph"] == "що це" and ex.get("kinds_a"):        # which kind, not only "the same"
                    ka = ", ".join(f"{k} {n}" for k, n in ex["kinds_a"].items())
                    seen += (f"<br><span class='muted'>тут: {esc(ka)}" + (
                        f"; там: {esc(', '.join(f'{k} {n}' for k, n in ex['kinds_b'].items()))}"
                        if ex.get("kinds_b") else "") + "</span>")
                col = "#6a8f4e" if v > 0.3 else "#b0573f" if v < -0.3 else "var(--mute)"
                gname = r["graph"] + (" (CLIP)" if r["graph"] in ("вигляд", "що це") else "")
                rows.append(f"<tr><td>{esc(gname)}</td><td>{seen}</td>"
                            f"<td style='text-align:right;color:{col}'>{v:+.1f}</td></tr>")
            verdict = ("разом" if ex["p_avg"] >= 0.5 else "окремо")
            head = (f"<p>Пар: {ex['pairs']}. У середньому ці пари «з однієї зйомки» на <b>{ex['p_avg'] * 100:.0f} %</b> "
                    f"(щоб бути однією подією, треба в середньому ≥ 50 %) → <b>{verdict}</b>. "
                    f"Найсильніша пара: {ex['p_max'] * 100:.0f} %.</p>")
            return (head + "<table><tr><th>Граф</th><th>Що бачить між ними</th><th>Голос у середньому</th></tr>"
                    + "".join(rows) + "</table>")

        me = [f for f in groups[k] if f in idx]
        a0, a1 = span_of(me)
        back = f"/fusion?{mq_.lstrip('&')}" if mq_ else "/fusion"
        out = [f"<p><a href='{back}'>← Події з графів</a></p>",
               f"<h1>{esc(span_txt(a0, a1))} <span class='badge'>{len(me)} файлів</span></h1>",
               '<div class="pickgroup">' + self.PICKALL + '<div class="strip" style="flex-wrap:wrap">'
               + "".join(self.mini(f) for f in sorted(self.visible(con, me), key=lambda f: when.get(f) or ""))
               + "</div></div>",
               (lambda ps: f"<p class='muted'>Частина зйомки, де всього {len(ps)} частин(и) — "
                           f"<a href='/fusion?all=1{mq_}#p{k}'>подивитись усю зйомку</a>.</p>" if len(ps) > 1 else "")(
                   next((ps for ps in res.get("sessions", []) if k in ps), [k])),
               "<h2>Чому ці файли разом</h2>",
               votes_table(fu.explain(F, [idx[f] for f in me], None, model), apart=False)]
        # neighbours: other pieces whose time range lies within a day of this one
        from datetime import datetime, timedelta

        def dt(s_):
            try:
                return datetime.fromisoformat(s_[:19])
            except ValueError:
                return None
        lo, hi = dt(a0), dt(a1)
        near = []
        if lo and hi:
            for j, g in enumerate(groups):
                if j == k:
                    continue
                b0, b1 = span_of(g)
                blo, bhi = dt(b0), dt(b1)
                if not blo or not bhi:
                    continue
                gap = max(timedelta(0), blo - hi, lo - bhi)
                if gap <= timedelta(days=1):
                    near.append((gap, -len(g), j))
        near.sort()
        out.append(f"<h2>Сусідні частини (до доби від цієї) — чому окремо</h2>")
        if not near:
            out.append("<p class='muted'>Поруч у часі інших пачок нема.</p>")
        for _gap, _n, j in near[:8]:
            g = [f for f in groups[j] if f in idx]
            b0, b1 = span_of(g)
            gv = self.visible(con, g)
            sample = gv if len(gv) <= 12 else [gv[x * len(gv) // 12] for x in range(12)]
            ex = fu.explain(F, [idx[f] for f in me], [idx[f] for f in g], model)
            out.append(f'<div class="event"><a href="/fusion?ev={j}{mq_}"><b>{esc(span_txt(b0, b1))}</b></a> '
                       f'<span class="badge">{len(g)} файлів</span>'
                       + self.PICKALL + f'<div class="strip" style="flex-wrap:wrap">'
                       + "".join(self.mini(f) for f in sorted(gv, key=lambda f: when.get(f) or "")) + "</div>"
                       f"<details style='margin-top:8px'><summary>Чому окремо від цієї події</summary>"
                       f"{votes_table(ex, apart=True)}</details></div>")
        out.append(self.bulk_bar(f"/fusion?ev={k}{mq_}"))
        return page("Подія з графів", "".join(out))

    def graph_map(self):
        content = Path(__file__).with_name("static").joinpath("graph_map.html").read_text(encoding="utf-8")
        return page("Карта графів", content)

    def graph_map_data(self, con, q):
        from . import fusion, graph_map

        def option(name, default=""):
            return (q.get(name) or [default])[0]

        action = option("action", "view")
        hidden = self.hidden(con)
        dates = {fid: taken for fid, taken in con.execute("""
            SELECT id,taken_at FROM files WHERE sensitive=0 AND trashed_at IS NULL ORDER BY id
            """) if fid not in hidden}

        if action == "preview":
            fid = option("file")
            if fid not in dates:
                raise ValueError("Файл недоступний на карті.")
            if self.has_thumb(fid):
                return {"thumb": f"/thumb/{fid}"}
            result = db.get_result(con, fid, "text") or {}
            return {"excerpt": " ".join((result.get("text") or "").split(maxsplit=55)[:55])[:320]}

        completed = con.execute("SELECT value FROM meta WHERE key='fusion_outings_generation'").fetchone()
        last_decision = con.execute("SELECT coalesce(max(id),0) FROM decisions").fetchone()[0]
        revision = (tuple(dates.items()), completed[0] if completed else None, last_decision)
        with self._graph_map_lock:
            if not self._graph_map_cache or revision != self._graph_map_cache[0]:
                question = fusion.SAME_THING
                records = [f for f in question.load(con) if f.id in dates]
                label_names = dict(con.execute("SELECT l.id,coalesce(n.name,l.name) FROM labels l LEFT JOIN personal_label_names n ON l.id=n.label_id AND n.user_id=1 WHERE l.service=0"))
                atlas = graph_map.ArchiveMap(records, dates, question.label_parents(con), label_names)
                self._graph_map_cache = revision, atlas
            atlas = self._graph_map_cache[1]
            view = option("view", graph_map.SUMMARY)
            layout = option("layout", graph_map.SUMMARY)
            if layout == "active":
                layout = view
            if view not in atlas.scores or layout not in atlas.scores:
                raise ValueError("Цей граф недоступний.")
            result = {"token": atlas.token}
            if action == "view":
                scores, counts = atlas.overview(view)
                result.update(scores=scores, counts=counts, lines=atlas.lines(view), layout=layout)
                if option("token") != atlas.token:
                    result.update(nodes=atlas.nodes, options=atlas.options)
                if option("token") != atlas.token or option("positions") != layout:
                    result["points"] = atlas.positions(layout)
            elif option("token") != atlas.token:
                result["changed"] = True
            else:
                anchor, target = option("anchor"), option("target")
                if anchor not in atlas.index:
                    raise ValueError("Опорний файл недоступний.")
                if action == "focus":
                    result["scores"], result["lines"] = atlas.focus(view, anchor)
                elif action == "pair" and target in atlas.index and target != anchor:
                    result.update(atlas.detail(anchor, target))
                else:
                    raise ValueError("Пара файлів недоступна.")
            return result

    def same_thing(self, con, q):
        """Review groups proposed by the independent same-thing question."""
        from . import fusion as fu

        query = "/fusion?mode=thing"
        if q.get("snapshot"):
            row = con.execute("SELECT value FROM meta WHERE key='fusion_same_thing'").fetchone()
            result = json.loads(row[0]) if row else {"groups": []}
        else:
            result = fu.review_same_thing(con, force=bool(q.get("run")))

        hidden = self.hidden(con)
        visible = {fid: (taken_at or "")[:10] for fid, taken_at in con.execute(
            "SELECT id,taken_at FROM files WHERE sensitive=0 AND trashed_at IS NULL") if fid not in hidden}

        def members(group):
            return sorted((f for f in group if f in visible), key=lambda f: (visible[f], f))

        def date_span(ids):
            dates = [visible[f] for f in ids if visible[f]]
            if not dates:
                return "Без дати"
            return dates[0] if dates[0] == dates[-1] else f"{dates[0]} — {dates[-1]}"

        def strip(ids):
            return '<div class="strip" style="flex-wrap:wrap">' + "".join(self.mini(fid) for fid in ids) + "</div>"

        groups = result["groups"]
        index = (q.get("ev") or [""])[0]
        if index.isascii() and index.isdigit() and len(index) <= len(str(len(groups))) and int(index) < len(groups):
            ids = members(groups[int(index)])
            if len(ids) >= 2:
                F = fu.SAME_THING.load(con)
                positions = {f.id: i for i, f in enumerate(F)}
                group_positions = [positions[f] for f in ids if f in positions]
                model = fu.SAME_THING.restore(result)
                analysis = fu.explain(F, group_positions, None, model)
                votes = "".join(
                    f"<tr><td>{esc(r['graph'])}</td><td>{esc(r['level'])}</td><td>{r['vote']:+.2f}</td></tr>"
                    for r in sorted(analysis.get("graphs", []), key=lambda r: -abs(r["vote"])))
                marks = next(g for g in model.graphs if isinstance(g, fu.G.SharedLabels))
                common = frozenset.intersection(*(F[i].user_labels for i in group_positions)) if group_positions else frozenset()
                chosen = marks.select(common)
                shared = ""
                if chosen is not None:
                    name = con.execute("SELECT name FROM labels WHERE id=?", (chosen,)).fetchone()
                    if name:
                        shared = f"<p>Спільна мітка: <a href='/label/{esc(chosen)}'>{esc(name[0])}</a></p>"
                return page("Та сама річ",
                            f"<p><a href='{query}'>← Усі збіги</a></p>"
                            f"<h1>{esc(date_span(ids))} <span class='badge'>{len(ids)} файлів</span></h1>"
                            + strip(ids) + shared + "<h2>Чому ці файли разом</h2>"
                            "<table><tr><th>Граф</th><th>Що бачить</th><th>Середній голос</th></tr>"
                            + votes + "</table>")
        # A group may have become hidden or dropped from the archive since the review.
        active = [(i, ids) for i, group in enumerate(groups) if len((ids := members(group))) >= 2]
        # Show the longest cross-date examples first. The archive stores every group.
        from datetime import date
        def span_days(item):
            dates = [visible[f] for f in item[1] if visible[f]]
            try:
                return (date.fromisoformat(dates[-1]) - date.fromisoformat(dates[0])).days if dates else 0
            except ValueError:
                return 0

        active.sort(key=lambda item: (-span_days(item), -len(item[1]), item[0]))
        if not q.get("all"):
            display = active[:60]
        else:
            display = active
        rows = "".join(
            f"<div class='event'><a href='{query}&ev={i}'><b>{esc(date_span(ids))}</b> · {len(ids)} файлів</a>"
            + strip(ids[:12]) + "</div>" for i, ids in display)
        more = f"<p><a href='{query}&all=1'>Показати всі збіги</a></p>" if len(display) < len(active) else ""
        return page("Та сама річ",
                    "<h1>Та сама річ</h1><p><a href='/fusion'>← Графи</a></p>"
                    "<form method='get' action='/fusion'><input type='hidden' name='mode' value='thing'>"
                    "<button name='run' value='1'>Перерахувати</button></form>"
                    f"<p>Збігів: {len(active)}. Перевірено пар: {result['pairs']}.</p>"
                    + (rows or "<p>Поки нема груп зі схожими файлами.</p>") + more)

    def fusion(self, con, q):
        """Events from the fusion of graphs (docs/fusion-graph.md): a check page before they replace the
        old events. Computed on request (seconds), kept in meta 'fusion_events'."""
        from . import fusion as fu
        # user's switch (2026-12-09): votes kept in order of closeness (as «Події» use) or exactly as learned
        mode = (q.get("mode") or [""])[0]
        if mode == "thing":
            return self.same_thing(con, q)
        free, outing = mode == "free", mode == "outing"
        mq = f"&mode={mode}" if free or outing else ""
        res = fu.review_events(con, mode, rebuild=bool((q.get("run") or [""])[0]))
        ev_q = (q.get("ev") or [""])[0]
        when = {r[0]: r[1] for r in con.execute("SELECT id, taken_at FROM files WHERE trashed_at IS NULL")}
        if ev_q.isdigit() and int(ev_q) < len(res.get("groups", [])):
            self._tl.mq = mq
            return self.fusion_event(con, res, int(ev_q), when)
        pause = res.get("pause")
        pause_txt = (f"{pause / 3600:.1f} год" if pause and pause >= 3600 else f"{pause / 60:.0f} хв" if pause else "—")
        out = ["<h1>Події з графів <span class='muted' style='font-size:14px'>перевірка</span></h1>",
               "<p class='muted'>Два рівні. <b>Зйомка</b> — усе, знято за один вихід: кадри з годинником, що знає "
               f"момент, ідуть підряд без паузи, довшої за <b>{pause_txt}</b> (цю паузу система вивчила з твого архіву). "
               "<b>Частини</b> всередині зйомки — що саме знято: тут кожен граф голосує за пару файлів, а скільки важить "
               "кожен голос, система теж вивчила сама. Жоден голос не буває певним на всі сто. Сторінка «Події» тепер "
               "будується з цього: зйомка — подія, частини — під-події.</p>",
               "<div class='event' style='padding:8px 12px'><b>Порядок у часі:</b> "
               + ("<a href='/fusion'>увімкнено</a> · <b>вимкнено</b>" if free else
                  "<b>увімкнено</b> · <a href='/fusion?mode=free'>вимкнено</a>")
               + "<div class='muted' style='font-size:13px;margin-top:4px'>"
               + ("<b>Увімкнено</b> (так будуються «Події»): більша пауза в часі не може голосувати «разом» сильніше "
                  "за меншу — «через тиждень» не важить більше, ніж «через хвилину». Ваги вчаться самі, обмежено лише "
                  "порядок." if not free else
                  "<b>Вимкнено</b>: голоси рівно такі, як система вивчила, навіть якщо «через тиждень» вийшло "
                  "сильніше за «через хвилину». Лише для порівняння — «Події» будуються з увімкненим.")
               + " Порівняй таблицю «Чого навчилась система» і зйомки нижче в обох режимах.</div></div>",
               f"<form method='get' action='/fusion'><input type='hidden' name='run' value='1'>"
               + (f"<input type='hidden' name='mode' value='{mode}'>" if free or outing else "")
               + f"<button>Перерахувати</button> <span class='muted'>пораховано {esc(res.get('computed', '')[:16].replace('T', ' '))}, "
               f"{res.get('seconds', 0)} с</span></form>"]
        if outing:
            out[1:3] = [
                "<p>Один рівень. Кожен граф голосує за пару файлів. Час має один голос; "
                "межі подій визначає їхня спільна оцінка.</p>",
                "<p><a href='/fusion'>Порівняти з поточними «Подіями»</a></p>",
            ]
        else:
            out.insert(1, "<p><a href='/fusion?mode=outing'>Перевірити події за сукупністю графів</a></p>")
        out.insert(1, "<p><a href='/graph-map'>Карта графів</a> · "
                      "<a href='/fusion?mode=thing'>Перевірити, де знята та сама річ</a></p>")
        tr = {t["step"]: t for t in res.get("trace", [])}
        cmp_ = res.get("compare") or {}
        changed = tr.get("оновлені зйомки")
        stats = (f"Перевірено {changed['files']} файлів після змін, пар для порівняння: {changed['pairs']}."
                 if changed else f"Пар для порівняння: {tr.get('пари-кандидати', {}).get('pairs', 0)}.")
        parts = f", частин у них: {len(res.get('groups', []))}" if not outing else ""
        out.append(f"<p>Файлів: {tr.get('факти', {}).get('files', 0)}. {stats} "
                   f"Зйомок: <b>{len(res.get('sessions', []))}</b>{parts}. "
                   f"Теперішніх подій: {cmp_.get('old_events', 0)}.</p>")
        if outing and (probes := tr.get("перевірка нових графів", {}).get("graphs")):
            probe_rows = []
            for probe in probes:
                associations = ", ".join(f"{item['graph']} ({item['v']:.2f}, {item['pairs']} пар)"
                                         for item in probe["compared"])
                probe_rows.append(f"<tr><td>{esc(probe['graph'])}</td><td>{probe['known']}</td>"
                                  f"<td>{esc(associations or 'бракує різних рівнів для порівняння')}</td></tr>")
            out.append("<details class='lcat'><summary>Перевірка нових сигналів</summary>"
                       "<p>Ці сигнали ще не голосують. V Крамера показує зв’язок з іншими сигналами.</p>"
                       "<table><tr><th>Граф</th><th>Відомих пар</th><th>Зв’язок з іншими графами</th></tr>"
                       + "".join(probe_rows) + "</table></details>")
        if cmp_.get("pairs_new"):
            out.append(f"<p class='muted'>Порівняння зйомок з теперішніми подіями (пари файлів): з пар у зйомках "
                       f"{cmp_['pairs_both']} з {cmp_['pairs_new']} разом і в теперішніх; з теперішніх пар нові події "
                       f"зберегли {cmp_['pairs_both']} з {cmp_['pairs_old']}.</p>")
        # learned votes
        rows_, last = [], None
        for w in res.get("weights", []):
            v = w["vote"]
            bar = (f'<span style="display:inline-block;height:10px;width:{min(120, abs(v) * 17):.0f}px;'
                   f'background:{"#6a8f4e" if v > 0 else "#b0573f"};border-radius:2px"></span>')
            gn = w["graph"] + (" (CLIP)" if w["graph"] in ("вигляд", "що це") else "")
            name = "" if w["graph"] == last else f"<b>{esc(gn)}</b>"
            last = w["graph"]
            rows_.append(f"<tr><td>{name}</td><td>{esc(w['level'])}</td>"
                         f"<td style='text-align:right'>{'за' if v > 0.3 else 'проти' if v < -0.3 else 'не важить'} {v:+.1f}</td>"
                         f"<td>{bar}</td></tr>")
        out.append("<details class='lcat'><summary>Чого навчилась система: голос кожного графа</summary>"
                   "<table><tr><th>Граф</th><th>Що він бачить у парі</th><th>Голос</th><th></th></tr>"
                   + "".join(rows_) + "</table></details>")
        # events, newest first
        when = {r[0]: r[1] for r in con.execute("SELECT id, taken_at FROM files WHERE trashed_at IS NULL")}
        groups = res.get("groups", [])

        def span_of(gids):
            ds = sorted(when.get(f) or "" for f in gids)
            return (ds[0], ds[-1]) if ds else ("", "")

        def span_txt(a, b):
            return a[:10] if a[:10] == b[:10] else f"{a[:10]} — {b[:10]}"

        def thumbs(gids, k=12):
            gids = sorted(gids, key=lambda f: when.get(f) or "")
            sample = gids if len(gids) <= k else [gids[j * len(gids) // k] for j in range(k)]
            rest = [f for f in gids if f not in set(sample)]     # not shown, but «усі» selects them too
            return ("".join(self.mini(f) for f in sample)
                    + "".join(f'<span class="tile" style="display:none"><input type="checkbox" name="f" value="{f}" '
                              f'form="bulk"></span>' for f in rest)
                    + (f'<span class="muted" style="align-self:center;font-size:12px;padding:0 6px">+{len(rest)}</span>'
                       if rest else ""))
        evs = []
        for ps in res.get("sessions", []):
            files = [f for p in ps for f in groups[p]]
            a, b = span_of(files)
            evs.append((b, a, ps))
        evs.sort(key=lambda e: (e[0], e[1]), reverse=True)
        show_all = bool((q.get("all") or [""])[0])
        lim = len(evs) if show_all else 60
        out.append(f"<h2>Зйомки ({len(evs)})</h2>")
        for last_, first, ps in evs[:lim]:
            parts_ = [(p, [f for f in self.visible(con, groups[p]) if f in when]) for p in ps]   # bin: gone
            parts_ = [(p, g) for p, g in parts_ if g]
            if not parts_:
                continue
            n = sum(len(g) for _, g in parts_)
            head = (f'<b>{esc(span_txt(first, last_))}</b> <span class="badge">{n} файлів</span>')
            if len(parts_) == 1:
                p, g = parts_[0]
                out.append(f'<div class="event" id="p{p}"><a href="/fusion?ev={p}{mq}">{head}</a> '
                           f'<a class="muted" href="/fusion?ev={p}{mq}">усі {len(g)} і чому так</a>{self.PICKALL}'
                           f'<div class="strip">{thumbs(g)}</div></div>')
                continue
            rows_ = []
            for p, g in parts_:
                a, b = span_of(g)
                rows_.append(f'<div class="sub" id="p{p}"><a href="/fusion?ev={p}{mq}">частина · {len(g)} файлів</a> '
                             f'<span class="muted" style="font-size:13px">{esc(span_txt(a, b))}</span>{self.PICKALL}'
                             f'<div class="strip">{thumbs(g, 10)}</div></div>')
            out.append(f'<div class="event">{head} <span class="badge">частин: {len(parts_)}</span>{self.PICKALL}'
                       + "".join(rows_) + '</div>')
        if len(evs) > lim:
            out.append(f"<p><a href='/fusion?all=1{mq}'>показати всі {len(evs)}</a></p>")
        out.append(self.bulk_bar(("/fusion?all=1" if show_all else "/fusion?x=1") + mq))
        return page("Події з графів", "".join(out))

    def experiment(self, con, q):
        """Experiment page (docs/self-organizing.md, step 1): backgrounds, things and shoots from DINOv2 patch maps.
        ?bg=N / ?thing=N / ?shoot=N — one group in full, with links to the related ones."""
        from . import patches
        have = con.execute("SELECT COUNT(*) FROM results WHERE step='patches' AND model=?",
                           (patches.model_name(),)).fetchone()[0]
        total = con.execute("SELECT COUNT(*) FROM files WHERE kind='image' AND parse_state='ok' AND trashed_at IS NULL").fetchone()[0]
        left = con.execute("SELECT COUNT(*) FROM tasks WHERE kind IN ('patches','patches_gray') AND state IN ('queued','running')").fetchone()[0]
        have_g = con.execute("SELECT COUNT(*) FROM results WHERE step='patches_gray' AND model=?",
                             (patches.model_name(),)).fetchone()[0]
        res = self.exp_result(con)
        running = EXPERIMENT["running"]
        head = ['<h1>Експеримент: що знайшлось</h1>']
        err = con.execute("SELECT value FROM meta WHERE key='experiment_error'").fetchone()
        if err and err[0]:
            head.append(f'<div class="event" style="background:#f3d3d3">Аналіз упав — скинь скрін цього блоку:'
                        f'<pre class="text">{esc(err[0])}</pre></div>')
        if not patches.can_analyze():
            head.append('<div class="event">Для аналізу потрібна ще одна бібліотека. Зупини сторінку (Ctrl+C) і в PowerShell: '
                        '<code>pip install scikit-learn</code>, потім запусти сторінку знову.</div>')
        if not patches.available():
            head.append('<div class="event">Модель ще не встановлена. У PowerShell: <code>pip install timm scikit-learn</code>, '
                        'потім <code>python -m skrynia --data "W:\\Скриня" patches</code>.</div>')
        # progress: maps (how many done, how many left, at what speed) and the analysis step
        recent = con.execute("""SELECT COUNT(*) FROM results WHERE step IN ('patches','patches_gray') AND model=?
                                AND created_at >= ?""", (patches.model_name(), _ago(600))).fetchone()[0] if left else 0
        eta = f", ще ~{max(1, round(left / recent * 10))} хв" if left and recent else ""
        maps = (f'Карти кадру: <b>{have}</b> з {total} фото ({round(100 * have / total) if total else 0}%), '
                f'чорно-білі: <b>{have_g}</b>' + (f'. У черзі ще {left}{eta}' if left else '. Усі готові'))
        if running:
            head.append(f'<div class="event" style="background:#f6e3b8">⏳ <span id="exp-text">'
                        f'{esc(exp_progress_text())}</span></div>')
            # no full-page refresh (it flickered): ask quietly, reload once when done
            head.append('<script>(function(){const s=document.getElementById("exp-text");const t=setInterval(()=>{'
                        'fetch("/experiment_status").then(r=>r.json()).then(j=>{if(!j.running){clearInterval(t);'
                        'location.reload();}else if(s){s.textContent=j.text;}}).catch(()=>{});},2000);})();</script>')
        when = (f'Аналіз: {esc(res["computed"][:16].replace("T", " "))}, {res.get("n", 0)} фото, {res.get("seconds", "?")} с'
                if res else "Аналізу ще нема")
        head.append(f'<p>{maps}. {when} <form class="inline" method="post" action="/experiment">'
                    f'<input type="hidden" name="back" value="/experiment">'
                    f'<button{"" if patches.can_analyze() and have >= 8 and not running else " disabled"}>'
                    f'{"Рахую…" if running else "Перерахувати"}</button></form></p>')
        if not res or not res.get("places") and not res.get("things"):
            if res and res.get("note"):
                head.append(f'<p class="muted">{esc(res["note"])}</p>')
            return page("Експеримент", "".join(head))
        if res.get("version", 1) < 4:
            head.append('<div class="event" style="background:#f6e3b8">Це результат старої версії аналізу. '
                        'Натисни «Перерахувати».</div>')
            return page("Експеримент", "".join(head))
        ids = res["ids"]
        rows_by = {}

        def rows(members):
            need = [ids[i] for i in members if ids[i] not in rows_by]
            for k in range(0, len(need), 500):
                ch = need[k:k + 500]
                for r in con.execute(f"SELECT * FROM files WHERE id IN ({','.join('?' * len(ch))})", ch):
                    rows_by[r["id"]] = r
            return [rows_by[ids[i]] for i in members if ids[i] in rows_by]

        hid_x = self.hidden(con)

        def strip(members, k=10, expand=True):
            members = [i for i in members if ids[i] not in hid_x]
            sample = members if len(members) <= k else [members[j * len(members) // k] for j in range(k)]
            imgs = "".join(f'<a href="/file/{ids[i]}"><img loading="lazy" src="/thumb/{ids[i]}"></a>' for i in sample)
            more = ""
            if expand and len(members) > len(sample):
                more = (f'<details class="near"><summary class="muted">усі {len(members)}</summary>'
                        + self.grid(con, rows(members)) + '</details>')
            return f'<div class="strip">{imgs}</div>{more}'

        def bg_link(b):
            return f'<a href="/experiment?bg={b}">фон {b}</a>'

        def thing_link(t):
            return f'<a href="/experiment?thing={t}">річ {t}</a>'

        def shoot_link(s):
            st = res["sets"][s - 1]
            return f'<a href="/experiment?shoot={s}">{esc(st["day"])}</a> <span class="muted">({st["n"]})</span>'

        def links(items, fn, limit=40):
            items = list(items)
            out = ", ".join(fn(x) for x in items[:limit])
            return out + (f' <span class="muted">і ще {len(items) - limit}</span>' if len(items) > limit else "")

        def part_title(pt):
            if pt["thing"] > 0:
                return thing_link(pt["thing"])
            return "річ лише з цієї зйомки" if pt["thing"] == -2 else "без окремої речі (пейзаж, крупний план)"

        def shoot_block(st, full=False):
            parts = "".join(f'<div style="margin:6px 0"><span class="muted">{part_title(pt)} · {len(pt["m"])}</span>'
                            f'{self.grid(con, rows(pt["m"])) if full else strip(pt["m"])}</div>' for pt in st["parts"])
            span = (f' <span class="muted">{esc(st["from"])} — {esc(st["to"])}</span>' if st["days"] > 1 else "")
            weak = (f' <span class="badge" title="дата з файлу, не з фотоапарата">слабка дата: {st["weak"]}</span>'
                    if st["weak"] else "")
            return (f'<div class="event" id="s{st["id"]}"><b><a href="/experiment?shoot={st["id"]}">{esc(st["day"])}</a></b> '
                    f'<span class="badge">{st["n"]} фото</span>{weak}{span}'
                    f'<div class="muted" style="font-size:13px">фони: {links(st["places"], bg_link) or "лише цієї зйомки"}</div>{parts}</div>')
        back = '<p><a href="/experiment">← усі групи експерименту</a></p>'
        # ---- one group in full
        for key, coll in (("bg", "places"), ("thing", "things"), ("shoot", "sets")):
            v = (q.get(key) or [""])[0]
            if v.isdigit() and 1 <= int(v) <= len(res[coll]):
                g = res[coll][int(v) - 1]
                if key == "shoot":
                    return page(f'Зйомка {g["day"]}', back + f'<h1>Зйомка {esc(g["day"])}</h1>' + shoot_block(g, full=True))
                if key == "bg":
                    title = f'Фон {g["id"]}'
                    rel = (f'<p>Речі на цьому фоні: {links(g["things"], thing_link) or "—"}</p>'
                           f'<p>Зйомки: {links(g["shoots"], shoot_link)}</p>')
                else:
                    title = f'Річ {g["id"]}'
                    bgs = sorted({res["bg_of"][i] for i in g["m"] if res["bg_of"][i]})
                    rel = (f'<p>Фони: {links(bgs, bg_link) or "—"}</p><p>Зйомки: {links(g["shoots"], shoot_link)}</p>'
                           + "".join(f'<div style="margin:4px 0"><span class="muted">варіант {k + 1} · {len(vm)}</span>'
                                     f'{strip(vm)}</div>' for k, vm in enumerate(g.get("variants", []))))
                return page(title, back + f'<h1>{title} <span class="badge">{g["n"]} фото</span>'
                                          f'<span class="badge">днів: {g["days"]}</span></h1>'
                                          f'<p class="muted">{esc(g["from"])} — {esc(g["to"])}</p>{rel}'
                                          f'<h2>Усі фото</h2>{self.grid(con, rows(g["m"]))}')
        out = head
        out.append('<p class="muted">Нічого в архіві не змінює. Для кожного фото — «карта кадру» (DINOv2). '
                   '<b>Предмет</b> — те, що виділяється в кадрі (TokenCut); <b>фон</b> — усе інше (вигляд, не GPS). '
                   '<b>Зйомки</b> — групи кадрів, які разом тримає граф доказів: час, вигляд, той самий кадр, папка, GPS — '
                   'кожен сигнал додає «за» чи «проти», окремих правил нема. Назви — посилання.</p>')
        out.append(f'<h2>Підсумок</h2><p>Фото: {res["n"]}. Фонів, що повторюються: <b>{len(res["places"])}</b> '
                   f'(без групи: {res["no_place"]}). Речей: <b>{len(res["things"])}</b> (кадри з предметом, але без '
                   f'групи: {res["no_thing"]}; без окремого предмета — пейзаж, крупний план: {res["uniform"]}). '
                   f'Зйомок: <b>{len(res["sets"])}</b> (кадрів поза зйомками: {res["no_shoot"]}). '
                   f'Зараз подій на цих фото: {res["events_now"]}.</p>')
        if res.get("trace"):
            tr = "".join(f'<tr><td>{esc(r["step"])}</td><td>{r["s"]}</td><td>{r.get("groups", "")}</td>'
                         f'<td>{r.get("largest", "")}</td><td>{r.get("loose", "")}</td>'
                         f'<td class="muted">{esc(", ".join(f"{k}: {v}" for k, v in r.items() if k not in ("step", "s", "groups", "largest", "loose")))}</td></tr>'
                         for r in res["trace"])
            out.append('<details><summary class="muted">Як рахувалось (крок за кроком — скинь скрін, якщо щось не так)</summary>'
                       '<table><tr><th>крок</th><th>с</th><th>груп</th><th>найбільша</th><th>без групи</th><th></th></tr>'
                       f'{tr}</table></details>')
        nav = '<p><a href="#shoots">Зйомки</a> · <a href="#bgs">Фони</a> · <a href="#things">Речі</a></p>'
        out.append(nav)
        out.append('<h2 id="shoots">Зйомки</h2><p class="muted">Нові зверху. Усередині — частини за річчю; '
                   'фони цієї зйомки — підписом.</p>')
        for st in res["sets"][::-1][:80]:
            out.append(shoot_block(st))
        if len(res["sets"]) > 80:
            out.append(f'<p class="muted">Показано 80 найновіших з {len(res["sets"])}. Старіші — за посиланнями з фонів і речей.</p>')
        out.append('<h2 id="bgs">Фони, що повторюються</h2><p class="muted">Те, що позаду предмета. Багато днів — '
                   'студія чи місце, куди повертались.</p>')
        for p in res["places"][:60]:
            out.append(f'<div class="event" id="b{p["id"]}"><b>{bg_link(p["id"])}</b> <span class="badge">{p["n"]} фото</span>'
                       f'<span class="badge">днів: {p["days"]}</span><span class="badge">зйомок: {len(p["shoots"])}</span> '
                       f'<span class="muted">{esc(p["from"])} — {esc(p["to"])}</span>{strip(p["m"])}</div>')
        out.append('<h2 id="things">Речі (моделі)</h2><p class="muted">Те, що виділяється в кадрі. Модель — варіанти за кольором '
                   'з однаковою формою (чорно-біла карта кадру); перед і зад, що чергуються в одній зйомці, — одна річ.</p>')
        for t in res["things"][:80]:
            out.append(f'<div class="event" id="t{t["id"]}"><b>{thing_link(t["id"])}</b> <span class="badge">{t["n"]} фото</span>'
                       f'<span class="badge">фонів: {t["places"]}</span><span class="badge">зйомок: {len(t["shoots"])}</span> '
                       f'<span class="muted">{esc(t["from"])} — {esc(t["to"])}</span>{strip(t["m"])}'
                       + "".join(f'<div style="margin:4px 0 0 14px"><span class="muted">варіант {k + 1} · {len(vm)}</span>'
                                 f'{strip(vm, 6, expand=False)}</div>' for k, vm in enumerate(t.get("variants", [])))
                       + '</div>')
        out.append(nav)
        return page("Експеримент", "".join(out))

    def trash_page(self, con, q):
        previous = q.get("source") == ["auto"]
        restriction = (" AND json_extract(extra,'$.dedupe') IS NOT NULL "
                       "AND coalesce(json_extract(extra,'$.dedupe.чому'),'') <> 'ти обрав інший кадр'"
                       if previous else "")
        rows = con.execute("SELECT * FROM files WHERE trashed_at IS NOT NULL" + restriction
                           + " ORDER BY trashed_at DESC").fetchall()
        self._tl.allow = {r["id"] for r in rows}
        back = "/trash?source=auto" if previous else "/trash"
        return page("Кошик", f'<h1>Кошик <span class="badge">{len(rows)}</span></h1>'
                    '<p><a href="/trash">Усі файли</a> · '
                    '<a href="/trash?source=auto">Раніше прибрані автоматично</a></p>'
                    '<p>Відкрий кадр, щоб переглянути його й відновити, або вибери кілька.</p>'
                    + self.grid(con, rows, check=True, trashed=True)
                    + '<div class="bar"><button class="pickbtn" type="button" onclick="skPick()">Вибрати</button>'
                    '<form class="when-pick" id="bulk" method="post" action="/restore">'
                    f'<input type="hidden" name="back" value="{back}"><button>Відновити виділені</button>'
                    '</form></div>')

    def adopt(self, con, form):
        """Автоматичну мітку (папку, подію) зробити своєю: усі її файли — твоя мітка з тією самою назвою."""
        lid = label_schema.existing_id(con, (form.get("id") or [""])[0])
        if not label_schema.uuid_text(lid):
            return None
        with con:
            lab = con.execute("""SELECT * FROM label_details WHERE id=?
                             AND (level='shared' OR author IS NULL OR author=1)""", (lid,)).fetchone()
            if not lab:
                return None
            row = con.execute("SELECT id FROM label_details WHERE type='tag' AND parent_id=0 AND name=?", (lab["name"],)).fetchone()
            new = row[0] if row else db.label_id(con, "tag", lab["name"], author=1)
            fids = [r[0] for r in con.execute(
                "SELECT DISTINCT file_id FROM applied_statements WHERE label_id=? AND sign=1", (lab["id"],))]
            capture = self.decision(con)
            for fid in fids:
                capture.record("set", files=[fid], labels=[new], details={"adopted_from": lab["id"]})
                db.assign(con, fid, new, "user", confidence=checks.statement_weight(con, new), statement_source="set", attribution="user")
                con.execute("UPDATE label_statements SET solid=1, sign=1 WHERE file_id=? AND label_id=? AND source='user'",
                            (fid, new))
                process.reindex_labels(con, fid)
            db.log(con, "adopt", "label", new, {"from": lab["id"], "files": len(fids)}, user_id=1)
            db.enqueue(con, "recheck", "", new, priority=90)
        return f"/label/{new}"

    def period(self, con, form):
        lid = label_schema.existing_id(con, (form.get("id") or [""])[0])
        if not label_schema.uuid_text(lid):
            return
        lo = (form.get("from") or [""])[0][:10]
        hi = (form.get("to") or [""])[0][:10]
        with con:
            ex = json.loads(con.execute("SELECT extra FROM label_details WHERE id=?", (lid,)).fetchone()[0])
            if lo or hi:
                ex["period"] = {"from": lo, "to": hi}
            else:
                ex.pop("period", None)
            con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex), lid))
            db.log(con, "period", "label", lid, {"from": lo, "to": hi}, user_id=1)
            db.enqueue(con, "recheck", "", lid, priority=90)

    def rename(self, con, form):
        lid = label_schema.existing_id(con, (form.get("id") or [""])[0])
        name = (form.get("name") or [""])[0].strip()
        if not (label_schema.uuid_text(lid) and name):
            return
        name, alias = label_links_text.parse(name)
        with con:
            label = con.execute("SELECT * FROM label_details WHERE id=?", (lid,)).fetchone()
            if not label or con.execute("SELECT 1 FROM label_details WHERE type=? AND parent_id=? AND name=? AND id<>?",
                                        (label["type"], label["parent_id"], name[:200], lid)).fetchone():
                return
            if alias:
                label_links_text.add(con, lid, alias)
                if label["name"] == name:
                    return
            self.decision(con).record("rename", labels=[lid], details={"name": name[:200]})
            if label["level"] == "shared":
                label_schema.set_personal_name(con, lid, 1, name[:200])
                db.log(con, "rename", "label", lid, {"name": name}, user_id=1)
                return
            ex = json.loads(label["extra"])
            ex["renamed"] = True
            con.execute("UPDATE label_details SET name=?, extra=? WHERE id=?", (name[:200], db.dumps(ex), lid))
            db.log(con, "rename", "label", lid, {"name": name}, user_id=1)


def make_handler(app: App):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def start_session(self):
            try:
                cookie = SimpleCookie(self.headers.get("Cookie", "")).get("skrynia_session")
            except CookieError:
                cookie = None
            if cookie and re.fullmatch(r"[0-9a-f]{32}", cookie.value):
                self.session_cookie = None
                app._tl.session = cookie.value
            else:
                app._tl.session = secrets.token_hex(16)
                self.session_cookie = f"skrynia_session={app._tl.session}; Path=/; HttpOnly; SameSite=Lax"

        def save_offers(self, con):
            if app._tl.offers:
                with con:
                    for offer in app._tl.offers:
                        decisions.show(con, app._tl.session, *offer)

        def send_html(self, body, code=200):
            data = body.encode("utf-8")
            try:
                self.send_response(code)
                if self.session_cookie:
                    self.send_header("Set-Cookie", self.session_cookie)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
            except (ConnectionError, OSError):
                pass        # браузер пішов на іншу сторінку, не дочекавшись — не помилка

        def send_file(self, path, ctype, cache=True):
            try:
                data = path.read_bytes()
            except OSError:
                return self.send_html(page("Нема", "<h1>Файл недоступний</h1><p>Можливо, диск від'єднано.</p>"), 404)
            try:
                self.send_response(200)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(data)))
                if cache:
                    self.send_header("Cache-Control", "max-age=86400")
                self.end_headers()
                self.wfile.write(data)
            except (ConnectionError, OSError):
                pass

        def send_map_data(self, con, q):
            try:
                payload = app.graph_map_data(con, q)
                code = 200
            except ValueError as exc:
                payload, code = {"error": str(exc)}, 400
            data = db.dumps(payload).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json; charset=utf-8")
            self.send_header("Cache-Control", "no-store")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            self.start_session()
            app._tl.offers = []
            u = urlparse(self.path)
            q = parse_qs(u.query)
            parts = [p for p in u.path.split("/") if p]
            con = app.con()
            app._tl.allow = set()
            app._tl.hidden = None
            try:
                from urllib.parse import unquote
                parts = [unquote(p) for p in parts]
                if not parts:
                    return self.send_html(app.home(con, q))
                head, arg = parts[0], (parts[1] if len(parts) > 1 else None)
                if head == "graph-map.js" and arg is None:
                    asset = Path(__file__).with_name("static") / "graph_map.js"
                    return self.send_file(asset, "text/javascript; charset=utf-8", cache=False)
                if head == "graph-map":
                    return self.send_map_data(con, q) if arg == "data" else self.send_html(app.graph_map())
                if head == "thumb" and arg and re.fullmatch(r"[0-9a-f]{64}", arg):
                    return self.send_file(process.preview_path(app.cfg, arg), "image/jpeg")
                if head == "orig" and arg and re.fullmatch(r"[0-9a-f]{64}", arg):
                    p = file_path(con, arg)
                    ctype = (mimetypes.guess_type(str(p))[0] or "application/octet-stream") if p else ""
                    if ctype.startswith("text/"):
                        ctype += "; charset=utf-8"
                    return self.send_file(p, ctype, cache=False) if p else self.send_html(page("Нема", "<h1>Нема</h1>"), 404)
                if head == "experiment_status":
                    run_ = EXPERIMENT["running"]
                    data = json.dumps({"running": bool(run_), "seconds": int(time.time() - run_) if run_ else 0,
                                       "text": exp_progress_text()}, ensure_ascii=False).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json; charset=utf-8")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                if head == "status":
                    data = json.dumps({"text": status_text()}, ensure_ascii=False).encode("utf-8")
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json; charset=utf-8")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                if head in {"events", "fusion", "experiment"} and not q:
                    self.send_response(303)
                    self.send_header("Location", "/")
                    self.end_headers()
                    return
                routes = {"archive": app.archive, "fusion": app.fusion, "experiment": app.experiment, "trash": app.trash_page, "events": app.events, "labels": app.labels, "dups": app.dups, "search": app.search,
                          "journal": app.journal, "folder": app.folder}
                if head in routes:
                    if head in {"fusion", "experiment"} and q.get("snapshot"):
                        from . import discoveries
                        _, current = discoveries.collect(con, app.hidden(con), app.exp_result(con))
                        group = current.get(q["snapshot"][0])
                        if not group or urlparse(group.detail).path != u.path:
                            return self.send_html(page("Знахідки", '<p>Склад групи змінився.</p><a href="/">До знахідок</a>'), 409)
                        q = parse_qs(urlparse(group.detail).query)
                    body = routes[head](con, q)
                    self.save_offers(con)
                    return self.send_html(body)
                if head == "label" and arg:
                    arg = label_schema.existing_id(con, arg)
                    body = app.wide_label(con, arg)
                    if body is not None:
                        return self.send_html(body)
                    sub = con.execute("""SELECT parent_id FROM label_details WHERE id=? AND type='event' AND parent_id<>0""",
                                      (arg,)).fetchone()
                    if sub and not q.get("own"):
                        # під-подія — у своїй події: уся зйомка, прокручена до цієї частини й підсвічена
                        self.send_response(303)
                        self.send_header("Location", f"/label/{sub[0]}#e{arg}")
                        self.end_headers()
                        return
                    body = app.label(con, q, arg)
                    if body:
                        with con:
                            con.execute("""INSERT INTO label_use(label_id,user_id,opens)
                                SELECT id,1,1 FROM labels WHERE id=?
                                ON CONFLICT(label_id,user_id) DO UPDATE SET opens=opens+1""", (arg,))
                elif head == "similar" and arg and re.fullmatch(r"[0-9a-f]{64}", arg):
                    body = app.similar(con, q, arg)
                elif head == "file" and arg:
                    body = app.file(con, q, arg)
                elif head == "service" and arg:
                    body = app.service(con, q, arg)
                else:
                    body = None
                if body is None:
                    return self.send_html(page("Нема", "<h1>Сторінку не знайдено</h1>"), 404)
                self.save_offers(con)
                return self.send_html(body)
            except (ConnectionError, BrokenPipeError):
                return
            except Exception as e:   # сторінка з помилкою замість мовчазного обриву
                import traceback
                return self.send_html(page("Помилка", f"<h1>Помилка</h1><pre>{esc(traceback.format_exc())}</pre>"), 500)
            finally:
                con.close()

        def do_POST(self):
            self.start_session()
            n = int(self.headers.get("Content-Length") or 0)
            form = parse_qs(self.rfile.read(n).decode("utf-8"), keep_blank_values=True)
            con = app.con()
            app._tl.allow, app._tl.hidden = set(), None
            try:
                path = urlparse(self.path).path
                if path == "/mark":
                    app.mark(con, form)
                elif path == "/review-label-finding":
                    from . import discoveries
                    with con:
                        con.execute("BEGIN IMMEDIATE")
                        _, groups = discoveries.collect(con, app.hidden(con), app.exp_result(con))
                        group = groups.get((form.get("group") or [""])[0])
                        if not group or not group.proposed_label:
                            return self.send_html(page("Знахідки", "<p>Склад пропозиції змінився.</p>"), 409)
                        act = (form.get("act") or [""])[0]
                        fids = form.get("f", []) if act == "selected" else group.members
                        if act not in ("selected", "all", "reject") or not fids or not set(fids) <= set(group.members):
                            return self.send_html(page("Знахідки", "<p>Вибери файли цієї пропозиції.</p>"), 400)
                        app.mark(con, {"label_id": [group.proposed_label], "f": fids, "review_old": ["1"],
                                       "sign": ["-1" if act == "reject" else "1"]})
                elif path == "/label-alias":
                    lid = (form.get("id") or [""])[0]
                    alias, display = label_links_text.parse((form.get("alias") or [""])[0])
                    with con:
                        if not display and con.execute("""SELECT 1 FROM label_details WHERE id=? AND
                            (level='shared' OR author IS NULL OR author=1) AND type IN ('tag','collection','entity','event')""", (lid,)).fetchone():
                            label_links_text.add(con, lid, alias)
                    form["back"] = ["/label/" + lid]
                elif path == "/name-finding":
                    from . import discoveries
                    key = (form.get("group") or [""])[0]
                    with con:
                        con.execute("BEGIN IMMEDIATE")
                        _, groups = discoveries.collect(con, app.hidden(con), app.exp_result(con))
                        group = groups.get(key)
                        name = (form.get("label") or [""])[0].strip()
                        if not name or not valid_name(label_links_text.parse(name)[0]):
                            return self.send_html(page("Назва мітки", "<p>Введи коротку назву мітки.</p>"), 400)
                        if group and not group.proposed_label and not group.detail.startswith("/label/"):
                            if group.visits:
                                con.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", ("named_series:" + key, name))
                            app.mark(con, {"label": form["label"], "f": group.members})
                        elif not group:
                            return self.send_html(page("Знахідки", '<p>Склад групи змінився.</p><a href="/">До знахідок</a>'), 409)
                elif path == "/kind":
                    from . import labelops
                    lid_ = label_schema.existing_id(con, (form.get("id") or [""])[0])
                    with con:
                        nid = labelops.set_kind(con, lid_, (form.get("kind") or [""])[0]) if label_schema.uuid_text(lid_) else None
                    form["back"] = [f"/label/{nid or lid_}"]
                elif path == "/to_tag":
                    from . import labelops
                    lid_ = label_schema.existing_id(con, (form.get("id") or [""])[0])
                    with con:
                        tg = labelops.to_tag(con, lid_) if label_schema.uuid_text(lid_) else None
                    form["back"] = [f"/label/{tg}" if tg else "/events"]
                elif path == "/to_event":
                    from . import labelops
                    lid_ = label_schema.existing_id(con, (form.get("id") or [""])[0])
                    with con:
                        ev = labelops.to_event(con, lid_) if label_schema.uuid_text(lid_) else None
                    form["back"] = [f"/label/{ev}" if ev else "/labels"]
                elif path == "/label_delete":
                    form["back"] = [app.delete_label(con, form)]
                elif path in ("/unlabel", "/drop"):
                    if form.get("current_label"):
                        form["label_id"] = form["current_label"]
                        form.pop("label", None)
                    lid_, was = app.drop(con, form)
                    back_ = (form.get("back") or [""])[0]
                    if lid_ and back_.startswith("/file/") and "?" not in back_:
                        form["back"] = [f"{back_}?dropped={lid_}&was={was}"]
                elif path == "/undrop":
                    app.undrop(con, form)
                elif path == "/undo":
                    app.undo(con, form)
                elif path == "/project":
                    from . import structure
                    id_, act = (form.get("id") or [""])[0], (form.get("act") or [""])[0]
                    if label_schema.uuid_text(id_):
                        with con:
                            app.decision(con).record("confirm" if act == "yes" else "reject",
                                                     labels=[id_], proposal_kind="project")
                            (structure.confirm if act == "yes" else structure.not_project)(con, id_)
                        if act != "yes" and (form.get("back") or [""])[0].startswith("/label/"):
                            form["back"] = ["/labels"]
                elif path == "/label_pair":
                    from . import labelops
                    a_, b_, act = (form.get("a") or [""])[0], (form.get("b") or [""])[0], (form.get("act") or [""])[0]
                    a_, b_ = label_schema.existing_id(con, a_), label_schema.existing_id(con, b_)
                    if a_ and b_:
                        with con:
                            labels = [a_, b_]
                            if act in ("merge", "part", "distinct"):
                                proposal = (form.get("proposal") or [act])[0]
                                app.decision(con).record({"merge": "merge", "part": "direction", "distinct": "reject"}[act],
                                                         labels=labels, proposal_kind=proposal)
                            if act == "merge":
                                labelops.merge(con, a_, b_)
                            elif act == "part":
                                labelops.set_part(con, a_, b_)
                            elif act == "distinct":
                                labelops.mark_distinct(con, a_, b_)
                elif path == "/merge":
                    nxt = app.merge(con, form)
                    if not (form.get("back") and nxt):
                        form["back"] = [nxt or f"/label/{(form.get('id') or [''])[0]}"]
                elif path == "/keep_all":
                    g = label_schema.existing_id(con, (form.get("g") or [""])[0])
                    if label_schema.uuid_text(g):
                        with con:
                            dups.keep_all(con, g)
                elif path == "/experiment":
                    from . import patches
                    if patches.can_analyze() and not EXPERIMENT["running"]:
                        # in the background: the page answers at once with «рахую…» and refreshes itself
                        EXPERIMENT.update(running=time.time(), step=0, steps=0, text="", frac=None)

                        def _prog(step, steps, text, frac):
                            EXPERIMENT.update(step=step, steps=steps, text=text, frac=frac)

                        def _run(cfg=app.cfg):
                            c2 = db.connect(cfg.db_path)
                            try:
                                patches.analyze(cfg, c2, _prog)
                            except Exception:              # shown on the page instead of being lost
                                import traceback
                                c2.rollback()
                                c2.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('experiment_error', ?)",
                                           (traceback.format_exc()[-3000:],))
                                c2.commit()
                            finally:
                                c2.close()
                                EXPERIMENT["running"] = 0
                        threading.Thread(target=_run, daemon=True).start()
                elif path == "/set_date":
                    app.set_date(con, form)
                elif path == "/pause":
                    flag = app.cfg.data / "paused"
                    if flag.exists():
                        flag.unlink()
                        db.log(con, "resume", "worker", "", {}, user_id=1)
                    else:
                        flag.write_text(db.now(), encoding="utf-8")
                        db.log(con, "pause", "worker", "", {}, user_id=1)
                    con.commit()
                    ref = self.headers.get("Referer") or "/"
                    u_ = urlparse(ref)
                    form["back"] = [(u_.path or "/") + (("?" + u_.query) if u_.query else "")]
                elif path == "/hide_label":
                    lid_ = label_schema.existing_id(con, (form.get("id") or [""])[0])
                    if label_schema.uuid_text(lid_):
                        with con:
                            r_ = con.execute("SELECT extra FROM label_details WHERE id=?", (lid_,)).fetchone()
                            if r_:
                                ex_ = json.loads(r_[0] or "{}")
                                if ex_.get("hidden"):
                                    ex_.pop("hidden")
                                else:
                                    ex_["hidden"] = 1
                                con.execute("UPDATE label_details SET extra=? WHERE id=?", (db.dumps(ex_), lid_))
                                db.log(con, "hide-label" if ex_.get("hidden") else "unhide-label", "label", lid_, {},
                                       user_id=1)
                        form.setdefault("back", [f"/label/{lid_}"])
                elif path == "/forget_folder":
                    from . import folders as fo
                    pre = (form.get("p") or [""])[0].strip("/")
                    if pre and (form.get("sure") or [""])[0] == "1":
                        fo.forget(con, pre)
                        form["back"] = ["/journal"]
                elif path == "/trash":
                    app.trash(con, form)
                elif path == "/restore":
                    app.trash(con, form, restore=True)
                elif path == "/adopt":
                    nxt = app.adopt(con, form)
                    if nxt:
                        form["back"] = [nxt]
                elif path == "/period":
                    app.period(con, form)
                    form.setdefault("back", [f"/label/{(form.get('id') or [''])[0]}"])
                elif path == "/unmark":
                    app.unmark(con, form)
                elif path == "/rename":
                    app.rename(con, form)
                    form.setdefault("back", [f"/label/{(form.get('id') or [''])[0]}"])
            except label_links_text.InvalidLink as exc:
                return self.send_html(page("Мітки", "<p>" + esc(str(exc)) + "</p>"), 400)
            finally:
                con.close()
            back = (form.get("back") or ["/"])[0]
            if not back.startswith("/"):
                back = "/"
            self.send_response(303)
            if self.session_cookie:
                self.send_header("Set-Cookie", self.session_cookie)
            self.send_header("Location", back)
            self.end_headers()

    return H


class Worker(threading.Thread):
    """Фоновий розбір, поки сторінка працює: бере задачі з черги (свої й поставлені командою
    import/process з іншого вікна), а коли черга спорожніла — перераховує дублікати й події.
    Сторінка в цей час відповідає: читання бази не чекає на запис (WAL)."""

    def __init__(self, cfg):
        super().__init__(daemon=True)
        self.cfg, self.stop = cfg, threading.Event()

    def run(self):
        con = db.connect(self.cfg.db_path)
        dirty = True                              # при старті — раз перерахувати
        run = {"t0": None, "n": {}}               # для запису в журнал: скільки й як довго
        try:
            process.requeue_unparsed(con)
            process.requeue_clip(con)
            from . import patches
            patches.requeue(con)                  # experiment: patch maps for photos that have none yet
            con.commit()
        except Exception:
            pass
        unloaded = False
        kinds_done = False
        events_error = ""
        reviewed = None
        while not self.stop.is_set():
            if (self.cfg.data / "paused").exists():           # «Звільнити комп'ютер»
                if not unloaded:
                    from . import vision
                    vision.unload()
                    clip.unload()
                    unloaded = True
                set_status("розрахунки на паузі — комп'ютер вільний")
                self.stop.wait(2)
                continue
            if unloaded:
                unloaded = False
                set_status("")
            if not kinds_done:
                # «що це» needs a few CLIP text vectors once — at once, not after the CLIP / parse queue
                # (user, 2026-12-08: every file «не знає» while CLIP was still embedding pictures)
                kinds_done = True
                try:
                    if clip.available() and not clip.kind_prompts(con):
                        set_status("«що це»: CLIP рахує підказки (раз, ~1–2 хв)")
                        clip.kind_prompts(con, compute=True)
                        con.execute("DELETE FROM meta WHERE key='fusion_events'")   # «Графи» recount with it
                        con.commit()
                except Exception as e:
                    set_status(f"«що це»: CLIP не порахував підказки: {e}")
                    self.stop.wait(5)
            try:
                # quick things first, every round — the vision queue (hours of descriptions) must not hold them
                # back (user, 2026-12-08: «що це» stayed «не знає», events were not rebuilt for hours)
                if con.execute("SELECT 1 FROM tasks WHERE kind='regroup' AND state='queued' LIMIT 1").fetchone():
                    con.execute("UPDATE tasks SET state='done', done_at=? WHERE kind='regroup' AND state='queued'", (db.now(),))
                    con.commit()
                    dirty = True                  # кошик змінив склад — перерахувати події
                # «точно так/ні», «зробити своєю», період → перевірити й поширити твої мітки (швидко)
                if con.execute("SELECT 1 FROM tasks WHERE kind='recheck' AND state='queued' LIMIT 1").fetchone():
                    set_status("перевірка твоїх міток")
                    checks.user_marks(con, complete_tasks=True)
                fast = [k for k in process.ALL_KINDS if k != "vision"]
                if dirty and not process.queued(con, fast):
                    set_status("перерахунок подій і дублікатів")
                    try:
                        clip.kind_prompts(con, compute=True)    # «що це» graph: prompt vectors once per model
                    except Exception as e:
                        set_status(f"«що це»: CLIP не порахував підказки: {e}")
                        self.stop.wait(5)
                    result = process.finish(con, set_status)
                    events_error = result["events"].get("error", "")
                    if run["t0"]:
                        process.log_run(con, run["n"], time.time() - run["t0"])
                        run.update(t0=None, n={})
                    dirty = False
                from . import fusion
                revision = fusion.thing_revision(con)
                if reviewed != revision and not process.queued(con, fast):
                    set_status("пошук тих самих речей у різних зйомках")
                    try:
                        fusion.review_same_thing(con)
                    except Exception as error:
                        with con:
                            db.log(con, "same-thing-error", "worker", "", {"error": str(error)})
                    from . import series
                    set_status("пошук серій між відвідуваннями")
                    try:
                        series.review(con)
                    except Exception as error:
                        with con:
                            db.log(con, "series-error", "worker", "", {"error": str(error)})
                    reviewed = revision
                left = process.queued(con, process.ALL_KINDS)
                if left:
                    by = dict(con.execute("""SELECT kind, COUNT(*) FROM tasks WHERE state IN ('queued','running')
                                             GROUP BY kind""").fetchall())
                    parts = [f"розбір {by['parse']}" if by.get("parse") else "",
                             f"CLIP {by['clip']}" if by.get("clip") else "",
                             f"карти кадру {by['patches']}" if by.get("patches") else "",
                             process.vision_eta(by)]
                    queue_status = "у черзі: " + ", ".join(p for p in parts if p)
                    set_status(f"{events_error} · {queue_status}" if events_error else queue_status)
                    r = process.run_queue(con, self.cfg, lambda *_: None, limit=10, stop=self.stop,
                                          kinds=process.ALL_KINDS)
                    if any(r.values()):
                        if any(v for k, v in r.items() if k != "vision"):
                            dirty = True          # нові дані — після черги перерахувати події
                            if not run["t0"]:
                                run["t0"] = time.time()
                            for k, v in r.items():
                                run["n"][k] = run["n"].get(k, 0) + v
                        continue
                    # усе забрав інший виконавець (команда в іншому вікні) — чекаємо
                    queue_status = f"розбір в іншому вікні: у черзі {left}"
                    set_status(f"{events_error} · {queue_status}" if events_error else queue_status)
                    self.stop.wait(3)
                    continue
                set_status(events_error)
            except Exception as e:                # сторінка має жити далі
                set_status(f"помилка фонового розбору: {e}")
                try:
                    con.rollback()
                except Exception:
                    pass
            self.stop.wait(3)
        con.close()


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def handle_error(self, request, client_address):
        import sys
        if isinstance(sys.exc_info()[1], (ConnectionError, OSError)):
            return                   # обірване з'єднання (перейшов на іншу сторінку) — не засмічувати консоль
        super().handle_error(request, client_address)


def run_worker(cfg, parent: int = 0) -> None:
    """The background work in its own process at low priority (python -m skrynia worker), so a long parse,
    CLIP or a recount never holds the page: the page's process keeps the processor for clicks (Python
    runs one thread at a time per process). Stops when the page that started it is gone."""
    from . import cpu
    STATUS["file"] = cfg.data / "status.txt"
    w = Worker(cfg)
    w.start()
    try:
        while w.is_alive():
            if parent and not cpu.alive(parent):
                break
            w.stop.wait(2)
    except KeyboardInterrupt:
        pass
    w.stop.set()
    w.join(timeout=30)
    set_status("")


def serve(cfg, host="127.0.0.1", port=8765, open_browser=True):
    import os
    import subprocess
    import sys
    srv = Server((host, port), make_handler(App(cfg)))
    url = f"http://{'127.0.0.1' if host in ('0.0.0.0', '') else host}:{port}/"
    STATUS["file"], STATUS["data"] = cfg.data / "status.txt", cfg.data
    try:
        child = subprocess.Popen([sys.executable, "-m", "skrynia", "--data", str(cfg.data.resolve()), "worker",
                                  "--parent", str(os.getpid())])
        worker = None
    except OSError:                                   # cannot start a process — work in this one as before
        STATUS["file"] = None
        child, worker = None, Worker(cfg)
        worker.start()
    print(f"Скриня: {url}  (зупинити — Ctrl+C). Черга розбирається у фоні.", flush=True)
    if open_browser:
        threading.Timer(0.6, lambda: webbrowser.open(url)).start()
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        if worker:
            worker.stop.set()
        if child and child.poll() is None:
            child.terminate()
