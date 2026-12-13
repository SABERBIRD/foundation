#!/usr/bin/env python3
"""The basic window scenarios of docs/ui-scenarios.md, run in the real Скриня window through tauri-driver.

    rust/ui-tests/run.sh            build the app, make a test archive, run every scenario
    scenarios.py APP ARCHIVE [S1 S2 …]

Needs tauri-driver (cargo install tauri-driver) and WebKitWebDriver (package webkit2gtk-driver); without a
screen it starts Xvfb. The user's own settings are never touched: the window gets its own config folder.
Each scenario prints PASS or FAIL with the reason; the exit code is the number of failures."""
import json, os, shutil, subprocess, sys, tempfile, time, traceback, urllib.request

ELEM = "element-6066-11e4-a52e-4f735466cecf"
PORT = 4444


class Fail(Exception):
    pass


def check(ok, why):
    if not ok:
        raise Fail(why)


class Window:
    """A tiny W3C WebDriver client: enough to click, double-click, type and read the page."""

    def __init__(self, app):
        caps = {"capabilities": {"alwaysMatch": {"browserName": "wry", "tauri:options": {"application": app}}}}
        self.sid = self.call("POST", "/session", caps)["sessionId"]

    def call(self, method, path, body=None, sid=True):
        url = f"http://127.0.0.1:{PORT}" + (f"/session/{self.sid}" if sid and path != "/session" else "") + path
        data = json.dumps(body).encode() if body is not None else (b"{}" if method == "POST" else None)
        req = urllib.request.Request(url, data=data, method=method, headers={"Content-Type": "application/json"})
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return json.loads(r.read() or b"{}").get("value")
        except urllib.error.HTTPError as e:
            raise Fail(f"WebDriver {path}: {e.read()[:300]!r}")

    def js(self, script, *args):
        return self.call("POST", "/execute/sync", {"script": script, "args": list(args)})

    def find(self, css, timeout=10):
        end = time.time() + timeout
        while True:
            v = self.js("const e=[...document.querySelectorAll(arguments[0])].find(x=>x.offsetParent||x.getClientRects().length);return e||null;", css)
            if v:
                return v
            if time.time() > end:
                raise Fail(f"не знайдено на сторінці: {css}")
            time.sleep(0.2)

    def wait(self, cond_js, why, timeout=10, *args):
        end = time.time() + timeout
        while time.time() < end:
            if self.js(cond_js, *args):
                return
            time.sleep(0.2)
        raise Fail(why)

    def at(self, e):
        """The middle of the element on screen, after scrolling it into view if it is outside."""
        return self.js("""const e=arguments[0];const r0=e.getBoundingClientRect();
            if(r0.bottom<0||r0.top>innerHeight||r0.right<0||r0.left>innerWidth)e.scrollIntoView({block:'center',behavior:'instant'});
            const r=e.getBoundingClientRect();return [Math.round(r.left+Math.min(r.width/2,r.width-2)),Math.round(r.top+Math.min(r.height/2,r.height-2))]""", e)

    def click(self, e, button=0, count=1, mods=()):
        """A real pointer click (or several) at the middle of the element, or at [x, y] in the window."""
        x, y = e if isinstance(e, (list, tuple)) else self.at(e)
        acts = [{"type": "pointerMove", "origin": "viewport", "x": x, "y": y}]
        for _ in range(count):
            acts += [{"type": "pointerDown", "button": button}, {"type": "pointerUp", "button": button}]
        chain = [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": acts}]
        if mods:
            keys = [{"type": "keyDown", "value": m} for m in mods] + [{"type": "pause", "duration": 0}] * len(acts)
            keys += [{"type": "keyUp", "value": m} for m in mods]
            chain.insert(0, {"type": "key", "id": "kbd", "actions": keys})
        self.call("POST", "/actions", {"actions": chain})
        self.call("DELETE", "/actions")
        time.sleep(0.3)

    def key(self, *keys):
        acts = []
        for k in keys:
            acts += [{"type": "keyDown", "value": k}, {"type": "keyUp", "value": k}]
        self.call("POST", "/actions", {"actions": [{"type": "key", "id": "kbd", "actions": acts}]})
        self.call("DELETE", "/actions")
        time.sleep(0.3)

    def type(self, e, text):
        self.call("POST", f"/element/{e[ELEM]}/value", {"text": text})
        time.sleep(0.3)

    def tab(self, name):
        self.click(self.find(f'nav.pages button[data-tab="{name}"]'))
        time.sleep(0.6)

    def shot(self, path):
        import base64
        open(path, "wb").write(base64.b64decode(self.call("GET", "/screenshot")))

    def close(self):
        try:
            self.call("DELETE", "")
        except Exception:
            pass


KEY = {"esc": "\ue00c", "enter": "\ue007", "backspace": "\ue003", "left": "\ue012", "right": "\ue014",
       "ctrl": "\ue009", "shift": "\ue008", "delete": "\ue017"}

# -------------------------------------------------------------------------------------- the scenarios

def tiles(w):
    return w.js("return document.querySelectorAll('#hits .hit').length")


def picked(w):
    return w.js("const h=[...document.querySelectorAll('#hits .hit')];return h.map((x,i)=>x.classList.contains('on')?i:-1).filter(i=>i>=0)")


def ql_open(w):
    return w.js("return !document.getElementById('ql').hidden")


def home(w):
    """Back to «Усі файли», nothing selected, the viewer closed, all files shown."""
    if ql_open(w):
        w.key(KEY["esc"])
    w.tab("search")
    w.js("document.querySelectorAll('dialog[open]').forEach(d=>d.close())")
    w.wait("return document.querySelectorAll('#hits .hit').length>0", "у «Усі файли» немає файлів", 20)


def setup(w):
    """Two labels on the test archive, as he would put them: «Море» on the sea photos, «Гори» on the mountains."""
    for folder, name in [("море-", "Море"), ("гори-", "Гори")]:
        ids = w.js("return [...document.querySelectorAll('#hits .hit')].filter(h=>h._hit&&h._hit.name.startsWith(arguments[0])).map(h=>h._hit.id)", folder)
        check(ids, f"у тестовому архіві немає файлів {folder}")
        w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];act('mark',{files:arguments[0],name:arguments[1],sign:1}).then(()=>d(1),(e)=>d(String(e)))", "args": [ids, name]})
    w.call("POST", "/refresh")
    w.wait("return document.querySelectorAll('#slice-chips [data-label]').length>=2", "мітки не з'явились у рядку чипів", 20)


def s1(w):
    home(w)
    t = w.js("return document.querySelectorAll('#hits .hit')[2]")
    w.click(t)
    check(picked(w) == [2], f"після кліку вибрано {picked(w)}, а мав бути третій файл")
    check(not ql_open(w), "один клік відкрив перегляд")


def s2(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[1]"), count=2)
    w.wait("return !document.getElementById('ql').hidden", "подвійний клік не відкрив перегляд")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
    w.click(w.js("return document.querySelectorAll('#hits .hit')[3]"))
    w.key(KEY["enter"])
    w.wait("return !document.getElementById('ql').hidden", "Enter на вибраному файлі не відкрив перегляд")
    w.key(KEY["esc"])


def s3(w):
    home(w)
    hs = lambda i: w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i)
    w.click(hs(0))
    w.click(hs(2), mods=[KEY["ctrl"]])
    check(picked(w) == [0, 2], f"Ctrl+клік: вибрано {picked(w)}")
    w.click(hs(2), mods=[KEY["ctrl"]])
    check(picked(w) == [0], f"Ctrl+клік удруге не зняв вибір: {picked(w)}")
    w.click(hs(0))
    w.click(hs(3), mods=[KEY["shift"]])
    check(picked(w) == [0, 1, 2, 3], f"Shift+клік: вибрано {picked(w)}")
    w.key(KEY["right"])
    check(picked(w) == [4], f"стрілка → не перенесла вибір: {picked(w)}")


def s5(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"))
    check(picked(w), "файл не вибрався")
    # an empty place of the page: the heading area above the grid
    gap = w.js("""const h=[...document.querySelectorAll('#hits .hit')];const a=h[0].getBoundingClientRect(),b=h[1].getBoundingClientRect();
        return b.left>a.right+2?[Math.round((a.right+b.left)/2),Math.round(a.top+a.height/2)]:[Math.round(a.left+a.width/2),Math.round(a.bottom+2)]""")
    w.click(gap)
    check(not picked(w), f"клік на порожньому місці не зняв вибір: {picked(w)}")


def s6(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"), count=2)
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    pos = []
    for _ in range(3):
        r = w.js("const b=document.getElementById('ql-next').getBoundingClientRect();return [Math.round(b.x),Math.round(b.y)]")
        pos.append(tuple(r))
        name = w.js("return document.getElementById('ql-name').textContent")
        w.key(KEY["right"])
        w.wait("return document.getElementById('ql-name').textContent!==arguments[0]", "→ не перейшла до наступного файлу", 5, name)
    check(len(set(pos)) == 1, f"кнопка «Наступний» рухається між файлами: {pos}")
    w.key(KEY["esc"])


def s8(w):
    """Every kind opens in the viewer with a name, and the stage is not empty."""
    home(w)
    kinds = w.js("""const out={};document.querySelectorAll('#hits .hit').forEach((h,i)=>{const k=(h._hit&&h._hit.kind)||'?';if(!(k in out))out[k]=i});return out""")
    bad = []
    for kind, i in kinds.items():
        w.click(w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i), count=2)
        try:
            w.wait("return !document.getElementById('ql').hidden && document.getElementById('ql-name').textContent.trim() && document.getElementById('ql-stage').children.length", f"{kind}: порожній перегляд", 6)
        except Fail as e:
            bad.append(str(e))
            if os.environ.get("SHOTS"):
                w.shot(f"{os.environ['SHOTS']}/S8-{kind}.png")
        w.key(KEY["esc"])
        time.sleep(0.3)
    check(not bad, "; ".join(bad))
    check(len(kinds) >= 3, f"у тестовому архіві мало видів файлів: {list(kinds)}")


def s9(w):
    home(w)
    w.js("document.getElementById('hits').scrollTop = 400")
    time.sleep(0.5)
    top = w.js("return document.getElementById('hits').scrollTop")
    i = w.js("const r=document.getElementById('hits').getBoundingClientRect();const h=[...document.querySelectorAll('#hits .hit')];return h.findIndex(x=>x.getBoundingClientRect().top>r.top+20)")
    w.click(w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i), count=2)
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
    check(w.js("return document.getElementById('search').classList.contains('on')"), "після закриття відкрилась інша сторінка")
    now = w.js("return document.getElementById('hits').scrollTop")
    check(abs(now - top) < 40, f"сітка прокрутилась: була {top}, стала {now}")
    check(picked(w) == [i], f"щойно переглянутий файл не вибраний: {picked(w)}, мав бути {i}")


def s10(w):
    """Add a label in the viewer: type, a visible «Додати», it shows at once; × takes it off."""
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"), count=2)
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    if not w.js("return !document.getElementById('ql-side').hidden"):
        w.click(w.find("#ql-info"))
    add = w.find("#ql-side .add-label, #ql-side [data-act=add-label]", 5)
    w.click(add)
    field = w.find("#ql-side input", 5)
    w.type(field, "Tests")
    btn = w.js("return [...document.querySelectorAll('#ql-side button')].find(b=>b.textContent.trim()==='Додати')||null")
    check(btn, "у полі мітки немає видимої кнопки «Додати»")
    w.click(btn)
    w.wait("return [...document.querySelectorAll('#ql-side .label, #ql-side .chip')].some(x=>x.textContent.includes('Tests'))", "мітка не з'явилась одразу")
    w.key(KEY["esc"])


def s11(w):
    home(w)
    hs = lambda i: w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i)
    w.click(hs(0))
    w.click(hs(1), mods=[KEY["ctrl"]])
    bar = w.find(".selbar", 5)
    text = w.js("return arguments[0].textContent", bar)
    for want in ["Вибрано 2", "Додати мітку", "У кошик"]:
        check(want in text, f"у панелі вибраних немає «{want}»: «{text.strip()[:120]}»")
    check("Міток немає" in text or w.js("return !!arguments[0].querySelector('.label, .chip')", bar), "панель мовчить про мітки вибраних файлів")


def s13(w):
    home(w)
    t = w.js("return document.querySelectorAll('#hits .hit')[0]")
    w.click(t)
    w.click(t, button=2)
    menu = w.find(".ctx, .pop-menu, [role=menu]", 5)
    text = w.js("return arguments[0].textContent", menu)
    w.key(KEY["esc"])
    for want in ["Відкрити", "Прибрати мітку", "Додати мітку", "У кошик"]:
        check(want in text, f"у меню правого кліку немає «{want}»: «{text.strip()[:160]}»")


def s14(w):
    home(w)
    first = w.js("const c=document.querySelector('#slice-chips > *');return c?c.textContent.trim():''")
    check(first.startswith("Усі файли"), f"перший чип «{first}», а не «Усі файли»")
    labels = w.js("return [...document.querySelectorAll('#slice-chips [data-label]')].map(x=>x.textContent.trim())")
    check(labels, "у рядку чипів немає жодної мітки")
    check(all(t.startswith("#") for t in labels), f"чипи міток без «#»: {labels[:4]}")


def s15(w):
    home(w)
    before = tiles(w)
    chip = w.js("return document.querySelector('#slice-chips [data-label]')")
    check(chip, "немає чипа мітки")
    w.click(chip)
    w.wait("return document.querySelectorAll('#ff .tok, #ff .chip').length>0", "мітка не стала в поле")
    time.sleep(0.8)
    check(tiles(w) < before, f"файли не відфільтрувались ({before} → {tiles(w)})")
    check(not w.js("const p=document.querySelector('.label-panel');return !!(p&&p.offsetParent)"), "відкрилась панель мітки")
    w.click(w.js("return document.querySelector('#slice-chips [data-label][aria-pressed=true]')"))
    w.wait("return document.querySelectorAll('#ff .tok:not(.op), #ff .chip').length===0", "другий клік не прибрав мітку з поля")


def s16(w):
    home(w)
    all_ = w.js("return document.querySelector('#slice-chips > *')")
    before = w.js("return document.getElementById('hits').scrollTop")
    w.click(all_)
    time.sleep(0.6)
    check(w.js("return document.querySelectorAll('#ff .tok, #ff .chip').length") == 0, "поле не порожнє після «Усі файли»")
    check(abs(w.js("return document.getElementById('hits').scrollTop") - before) < 5, "сітка стрибнула, хоча вже були всі файли")


def s17(w):
    home(w)
    w.click(w.js("return document.querySelector('#slice-chips [data-label]')"))
    w.wait("return document.querySelectorAll('#ff .tok:not(.op), #ff .chip').length===1", "мітка не стала в поле")
    w.click(w.find("#ff-input"))
    w.key(KEY["backspace"])
    w.wait("return document.querySelectorAll('#ff .tok:not(.op), #ff .chip').length===0", "Backspace у порожньому полі не прибрав чип")


def s20(w):
    """Every tab shows its title and layout at once."""
    home(w)
    names = w.js("return [...document.querySelectorAll('nav.pages button[data-tab]')].filter(b=>!b.hidden).map(b=>b.dataset.tab)")
    blank = []
    for n in names:
        w.tab(n)
        sec = "folders" if n == "folders-root" else n
        ok = w.js("const s=document.querySelector('main > .tab.on');return !!s && s.innerText.trim().length>3")
        if not ok:
            blank.append(sec)
    check(not blank, f"порожні вкладки: {blank}")


def s23(w):
    home(w)
    n = tiles(w)
    name = w.js("return document.querySelectorAll('#hits .hit')[0]._hit.name")
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"))
    w.key(KEY["delete"])
    w.wait("return document.querySelectorAll('#hits .hit').length===arguments[0]-1", "Delete не прибрав файл зі сторінки", 8, n)
    undo = w.js("return [...document.querySelectorAll('#toast button')].find(b=>/Повернути|Скасувати/.test(b.textContent))||null")
    check(undo, "немає «Повернути» після «У кошик»")
    w.click(undo)
    w.wait("return [...document.querySelectorAll('#hits .hit')].some(h=>h._hit&&h._hit.name===arguments[0])", "«Повернути» не повернуло файл", 8, name)


def s25(w):
    home(w)
    if w.js("return document.querySelector('nav.pages button[data-tab=dups]').hidden"):
        raise Fail("«Дублікати» не видно в меню, хоча в архіві є копії")
    w.tab("dups")
    w.wait("return document.querySelectorAll('#dups .dup-file').length>0", "на сторінці дублікатів немає файлів", 10)
    heads = w.js("return [...document.querySelectorAll('#dups .dup-part > h3')].map(h=>h.textContent)")
    check(any(h.startswith("Дублікати") for h in heads) and any(h.startswith("Схожі") for h in heads), f"розділи: {heads}")
    bad = w.js("""return [...document.querySelectorAll('#dups .dup-file')].map(f=>f.innerText).filter(t=>!(/Папка:|У кошику/.test(t) && /\\d+(,\\d)? (Б|КБ|МБ|ГБ)/.test(t) && /\\d+ × \\d+/.test(t) && /(Знято|Змінено|Створено|Дата|Додано)/.test(t)))""")
    check(not bad, f"картка без папки, розміру, пікселів чи дати: {bad[:1]}")


def s26(w):
    home(w)
    w.tab("dictate")
    w.wait("return document.querySelector('#dictate').innerText.length>10", "«Нотатки» порожні")
    notes = w.js("return document.querySelectorAll('#dictate .note-row, #dictate .notes-list > *').length")
    check(notes >= 2, f"у списку нотаток {notes}, а в архіві їх 2")


def s27(w):
    """A sheet opened in Settings can be left by Esc and by a click outside."""
    home(w)
    w.tab("setup")
    b = w.js("return [...document.querySelectorAll('#setup button')].find(x=>x.textContent.trim()==='Модель…')||null")
    check(b, "у Параметрах немає «Модель…»")
    w.click(b)
    w.wait("return !!document.querySelector('dialog[open]')", "вікно вибору моделі не відкрилось")
    w.key(KEY["esc"])
    w.wait("return !document.querySelector('dialog[open]')", "Esc не закрив вікно")
    w.click(b)
    w.wait("return !!document.querySelector('dialog[open]')", "вікно не відкрилось удруге")
    w.click(w.find("nav.pages button[data-tab=setup]"))
    w.wait("return !document.querySelector('dialog[open]')", "клік поза вікном не закрив його")


def s28(w):
    """No paths or commands anywhere in the pages."""
    home(w)
    bad = []
    for n in w.js("return [...document.querySelectorAll('nav.pages button[data-tab]')].filter(b=>!b.hidden).map(b=>b.dataset.tab)"):
        w.tab(n)
        hit = w.js(r"""const t=document.querySelector('main > .tab.on').innerText;const m=t.match(/([A-Za-z]:\\|\/home\/|\/tmp\/|\/mnt\/|\\\\|skrynia-rs|pip install|--[a-z]+)/);return m?m[0]:null""")
        if hit:
            bad.append(f"{n}: «{hit}»")
    check(not bad, "; ".join(bad))


SCENARIOS = {"S1": s1, "S2": s2, "S3": s3, "S5": s5, "S6": s6, "S8": s8, "S9": s9, "S10": s10, "S11": s11,
             "S13": s13, "S14": s14, "S15": s15, "S16": s16, "S17": s17, "S20": s20, "S23": s23, "S25": s25,
             "S26": s26, "S27": s27, "S28": s28}
BY_EYE = ["S4 (рамка мишею)", "S7 (коліщатко й масштаб)", "S12 (× у панелі вибраних)", "S18 (зберегти зріз)",
          "S19 (нова мітка в рядку чипів)", "S21 (назад/вперед)", "S22 (стовпчик років)", "S24 (відновлення з кошика)"]


def main():
    app, archive = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    only = sys.argv[3:] or list(SCENARIOS)
    shots = os.environ.get("SHOTS")
    procs = []
    if not os.environ.get("DISPLAY"):
        procs.append(subprocess.Popen(["Xvfb", ":98", "-screen", "0", "1280x820x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        os.environ["DISPLAY"] = ":98"
        time.sleep(1)
    conf = tempfile.mkdtemp(prefix="skrynia-ui-")
    os.makedirs(f"{conf}/ua.skrynia.app")
    json.dump({"data": archive, "work_ok": [archive], "recent": [archive]}, open(f"{conf}/ua.skrynia.app/settings.json", "w"))
    env = dict(os.environ, XDG_CONFIG_HOME=conf, WEBKIT_DISABLE_COMPOSITING_MODE="1")
    procs.append(subprocess.Popen(["tauri-driver", "--port", str(PORT)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
    time.sleep(1.5)
    failed = 0
    w = None
    try:
        w = Window(app)
        w.wait("return document.querySelectorAll('#hits .hit').length>0", "архів не відкрився", 40)
        setup(w)
        for name in only:
            try:
                SCENARIOS[name](w)
                print(f"PASS {name}")
            except Exception as e:
                failed += 1
                why = str(e) if isinstance(e, Fail) else traceback.format_exc(limit=2).strip().splitlines()[-1]
                print(f"FAIL {name}: {why}")
                if shots:
                    try:
                        w.shot(f"{shots}/{name}.png")
                    except Exception:
                        pass
        print("By eye:", ", ".join(BY_EYE))
    finally:
        if w:
            w.close()
        for p in procs:
            p.terminate()
        shutil.rmtree(conf, ignore_errors=True)
    print(f"{len(only) - failed} of {len(only)} passed")
    sys.exit(failed)


if __name__ == "__main__":
    main()
