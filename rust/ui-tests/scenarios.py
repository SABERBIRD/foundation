#!/usr/bin/env python3
"""The basic window scenarios of docs/ui-scenarios.md, run in the real Скриня window through tauri-driver.

    rust/ui-tests/run.sh            build the app, make a test archive, run every scenario
    scenarios.py APP ARCHIVE [S1 S2 …]

Needs tauri-driver (cargo install tauri-driver) and WebKitWebDriver (package webkit2gtk-driver); without a
screen it starts Xvfb. The user's own settings are never touched: the window gets its own config folder.
Each scenario prints PASS or FAIL with the reason; the exit code is the number of failures."""
import json, os, re, shutil, subprocess, sys, tempfile, time, traceback, urllib.request

ELEM = "element-6066-11e4-a52e-4f735466cecf"
PORT = 4444
VIEW = "127.0.0.1:9222"  # the web view on Windows


class Fail(Exception):
    pass


def check(ok, why):
    if not ok:
        raise Fail(why)


class Window:
    """A tiny W3C WebDriver client: enough to click, double-click, type and read the page."""

    def __init__(self, app):
        ask = {"browserName": "wry", "tauri:options": {"application": app}}
        self.app = None
        if os.name == "nt":
            # The web view takes no orders from the driver when the program runs with an administrator's rights, as
            # everything does on GitHub's machines. So the program is opened first, with the port the machine's
            # settings give the web view (.github/workflows/check.yml), and the driver joins it there.
            self.app = subprocess.Popen([app])
            end = time.time() + 60
            while True:
                try:
                    urllib.request.urlopen(f"http://{VIEW}/json/version", timeout=5).read()
                    break
                except OSError:
                    if time.time() > end or self.app.poll() is not None:
                        raise Fail(f"вікно не відкрилось (програма {'закрилась' if self.app.poll() is not None else 'працює'})")
                    time.sleep(0.5)
            ask = {"browserName": "webview2", "ms:edgeOptions": {"debuggerAddress": VIEW}}
        caps = {"capabilities": {"alwaysMatch": ask}}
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
            got = self.js(cond_js, *args)
            if got:
                return got
            time.sleep(0.2)
        raise Fail(why)

    def at(self, e):
        """The middle of the element on screen, after scrolling it into view if it is outside."""
        return self.js("""const e=arguments[0];
            const mid=()=>{const r=e.getBoundingClientRect();return [Math.round(r.left+r.width/2),Math.round(r.top+Math.min(r.height/2,r.height-2))]};
            let [x,y]=mid();const top=document.elementFromPoint(x,y);
            if(x<0||y<0||x>=innerWidth||y>=innerHeight||!(top&&(top===e||e.contains(top)))){e.scrollIntoView({block:'center',behavior:'instant'});[x,y]=mid();}
            return [x,y]""", e)

    def click(self, e, button=0, count=1, mods=()):
        """A real pointer click (or several) at the middle of the element, or at [x, y] in the window."""
        if isinstance(e, (list, tuple)):
            x, y = e
        else:
            # what lies under the message at the bottom is pressed when the message has gone, as a person does
            hidden = "const t=document.elementFromPoint(arguments[0],arguments[1])?.closest('#toast');return !!t&&!t.contains(arguments[2])"
            end = time.time() + 10
            x, y = self.at(e)
            while self.js(hidden, x, y, e) and time.time() < end:
                time.sleep(0.3)
                x, y = self.at(e)
        if os.environ.get("UI_DEBUG"):
            print("click at", x, y, self.js("return [innerWidth, innerHeight]"))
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

    def keys(self, text):
        """Type into whatever has the keyboard, key by key, as a person does. Small Latin letters only: after a
        right click (S13) WebKitWebDriver sends Cyrillic keys as «Unidentified» and drops Shift (the
        driver's keymap, not the app; a real keyboard is not affected)."""
        acts = []
        for ch in text:
            acts += [{"type": "keyDown", "value": ch}, {"type": "keyUp", "value": ch}]
        self.call("POST", "/actions", {"actions": [{"type": "key", "id": "kbd", "actions": acts}]})
        self.call("DELETE", "/actions")
        time.sleep(0.4)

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
        if self.app:
            self.app.kill()


KEY = {"esc": "\ue00c", "enter": "\ue007", "backspace": "\ue003", "left": "\ue012", "right": "\ue014",
       "ctrl": "\ue009", "shift": "\ue008", "delete": "\ue017", "down": "\ue015", "up": "\ue013"}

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
    # an open «Назва мітки» field and the selection are left the way he would leave them: Esc, then Esc
    f = w.js("return document.querySelector('.tab.on .selbar-pick.picking input')")
    if f:
        w.click(f)
        w.key(KEY["esc"])
        w.wait("return !document.querySelector('.tab.on .selbar-pick.picking')", "Esc не закрив поле «Назва мітки»")
    if w.js("return !!document.querySelector('.tab.on .hit.on')"):
        w.js("document.activeElement&&document.activeElement.blur&&document.activeElement.blur()")
        w.key(KEY["esc"])
        w.wait("return !document.querySelector('.tab.on .hit.on')", "Esc не зняв вибір")


def setup(w):
    """Two labels on the test archive, as he would put them: «Море» on the sea photos, «Гори» on the mountains."""
    for folder, name in [("море-", "Море"), ("гори-", "Гори")]:
        ids = w.js("return [...document.querySelectorAll('#hits .hit')].filter(h=>h._hit&&h._hit.name.startsWith(arguments[0])).map(h=>h._hit.id)", folder)
        check(ids, f"у тестовому архіві немає файлів {folder}")
        w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];act('mark',{files:arguments[0],name:arguments[1],sign:1}).then(()=>d(1),(e)=>d(String(e)))", "args": [ids, name]})
    w.call("POST", "/refresh")
    w.wait("return document.querySelectorAll('#slice-chips [data-label]').length>=2", "мітки не з'явились у рядку чипів", 20)


def s1(w):
    """Ctrl+click selects a file and does not open it (one click opens, 2026-12-15)."""
    home(w)
    t = w.js("return document.querySelectorAll('#hits .hit')[2]")
    w.click(t, mods=[KEY["ctrl"]])
    check(picked(w) == [2], f"після Ctrl+кліку вибрано {picked(w)}, а мав бути третій файл")
    check(not ql_open(w), "Ctrl+клік відкрив перегляд")


def s2(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[1]"))
    w.wait("return !document.getElementById('ql').hidden", "один клік не відкрив перегляд")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
    w.click(w.js("return document.querySelectorAll('#hits .hit')[3]"), mods=[KEY["ctrl"]])
    w.key(KEY["enter"])
    w.wait("return !document.getElementById('ql').hidden", "Enter на вибраному файлі не відкрив перегляд")
    w.key(KEY["esc"])


def s3(w):
    home(w)
    hs = lambda i: w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i)
    w.click(hs(0), mods=[KEY["ctrl"]])
    w.click(hs(2), mods=[KEY["ctrl"]])
    check(picked(w) == [0, 2], f"Ctrl+клік: вибрано {picked(w)}")
    w.click(hs(2), mods=[KEY["ctrl"]])
    check(picked(w) == [0], f"Ctrl+клік удруге не зняв вибір: {picked(w)}")
    w.click(hs(0), mods=[KEY["ctrl"]])
    w.click(hs(0), mods=[KEY["ctrl"]])
    w.click(hs(3), mods=[KEY["shift"]])
    check(picked(w) == [0, 1, 2, 3], f"Shift+клік: вибрано {picked(w)}")
    w.key(KEY["right"])
    check(picked(w) == [4], f"стрілка → не перенесла вибір: {picked(w)}")


def s5(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"), mods=[KEY["ctrl"]])
    check(picked(w), "файл не вибрався")
    # an empty place of the page: the heading area above the grid
    gap = w.js("""const h=[...document.querySelectorAll('#hits .hit')];const a=h[0].getBoundingClientRect(),b=h[1].getBoundingClientRect();
        return b.left>a.right+2?[Math.round((a.right+b.left)/2),Math.round(a.top+a.height/2)]:[Math.round(a.left+a.width/2),Math.round(a.bottom+2)]""")
    w.click(gap)
    check(not picked(w), f"клік на порожньому місці не зняв вибір: {picked(w)}")


def s6(w):
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"))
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
        w.click(w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i))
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
    w.click(w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i))
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
    check(w.js("return document.getElementById('search').classList.contains('on')"), "після закриття відкрилась інша сторінка")
    now = w.js("return document.getElementById('hits').scrollTop")
    check(abs(now - top) < 40, f"сітка прокрутилась: була {top}, стала {now}")
    # viewing selects nothing (one click opens, 2026-12-15); the file just seen has the keyboard
    check(picked(w) == [], f"перегляд вибрав файли: {picked(w)}")
    check(w.js("return document.activeElement===document.querySelectorAll('#hits .hit')[arguments[0]]", i), "щойно переглянутий файл не має клавіатури")


def s10(w):
    """Add a label in the viewer: type, a visible «Додати», it shows at once; × takes it off; Esc leaves the field."""
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"))
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    if w.js("return document.getElementById('ql-side').hidden"):
        w.click(w.find("#ql-info"))
    w.click(w.find("#ql-side .side-pick button", 5))
    field = w.find("#ql-side .side-pick input", 5)
    w.type(field, "Tests")
    check(w.js("return [...document.querySelectorAll('#ql-side .side-pick button')].map(b=>b.textContent.trim()).join('|')") == "Додати|Скасувати",
          "біля поля мітки немає «Додати» і «Скасувати»")
    w.click(w.js("return [...document.querySelectorAll('#ql-side .side-pick button')].find(b=>b.textContent.trim()==='Додати')"))
    w.wait("return [...document.querySelectorAll('#ql-side .labs .label')].some(x=>x.textContent.includes('Tests'))", "мітка не з'явилась одразу")
    x = w.js("return [...document.querySelectorAll('#ql-side .labs .label')].find(x=>x.textContent.includes('Tests')).querySelector('button.x')")
    check(x, "на мітці немає ×")
    w.click(x)
    w.wait("return ![...document.querySelectorAll('#ql-side .labs .label')].some(x=>x.textContent.includes('Tests'))", "× не прибрав мітку")
    w.click(w.find("#ql-side .side-pick button", 5))
    w.type(w.find("#ql-side .side-pick input", 5), "Zzz")
    w.key(KEY["esc"])
    check(not w.js("return !!document.querySelector('#ql-side .side-pick input')"), "Esc не закрив поле мітки")
    check(not w.js("return document.getElementById('ql').hidden"), "Esc у полі закрив увесь перегляд")
    check(not w.js("return [...document.querySelectorAll('#ql-side .labs .label')].some(x=>x.textContent.includes('Zzz'))"), "Esc поставив мітку")
    w.key(KEY["esc"])


def s19(w):
    """A label put on in the selection bar shows in the chip row at once (R1.6), with «#»."""
    home(w)
    w.click(w.js("return document.querySelectorAll('#hits .hit')[2]"), mods=[KEY["ctrl"]])
    w.click(w.find("#search .selbar .selbar-pick > button", 5))
    w.wait("return document.activeElement && document.activeElement.matches('#search .selbar input')", "поле мітки не отримало курсор")
    w.keys("lis")
    check(w.js("return document.querySelector('#search .selbar input').value") == "lis", "набране не потрапило в поле мітки")
    w.key(KEY["enter"])
    w.wait("return [...document.querySelectorAll('#search-top .tok.label')].some(x=>x.textContent.trim().startsWith('#lis'))",
           "нова мітка не з'явилась у ряду чипів")


def s29(w):
    """A merge or split proposal shows before and after sets on one screen, captioned; a file on one side only is
    marked; the names typed above change the captions. Drawn from made-up data (the core does not propose merges
    or splits on the small test archive), and nothing is answered."""
    home(w)
    w.js("""const h=[...document.querySelectorAll('#hits .hit')].map(x=>x._hit).filter(Boolean);
      const g={key:'t-split',ask:'split',label:'x',about:{id:'x',name:'Море'},names:['Пляж','Пірс'],count:6,files:h.slice(0,6),
        before:[{label_id:'x',name:'Море',count:6,files:h.slice(0,6)}],after:[{label_id:'x',name:'Пляж',count:3,files:h.slice(0,3)},{label_id:null,name:'Пірс',count:2,files:h.slice(3,5)}]};
      openView((v)=>drawFinding(v,'t-split',g),{tab:'findings'})""")
    w.wait("return document.querySelectorAll('#view .set').length===3", "розділення: на екрані немає трьох наборів (зараз один, після два)")
    heads = w.js("return [...document.querySelectorAll('#view .sets-head')].map(x=>x.textContent)")
    check(heads == ["Зараз", "Після «Так»"], f"підписи «до» і «після»: {heads}")
    caps = w.js("return [...document.querySelectorAll('#view .set-cap .tok')].map(x=>x.textContent)")
    check(caps == ["#Море", "#Пляж", "#Пірс"], f"підписи наборів: {caps}")
    q = w.js("return document.querySelector('#view .finding-q').textContent")
    check(q == "Розділити мітку «Море» на «Пляж» і «Пірс»?", f"питання: «{q}»")
    check(w.js("return document.querySelectorAll('#view .set-mark').length") == 1, "файл, що не пасує жодній частині, не позначений")
    f = w.js("return document.querySelector('#view .label-ask .ask-name')")
    w.click(f)
    w.js("arguments[0].select()", f)
    w.keys("beach")
    cap = w.js("return document.querySelectorAll('#view .set-cap .tok')[1].textContent")
    check(cap == "#beach", f"нова назва не змінила підпис набору: «{cap}»")
    w.key(KEY["esc"])
    w.js("""const h=[...document.querySelectorAll('#hits .hit')].map(x=>x._hit).filter(Boolean);
      const g={key:'t-merge',ask:'merge',label:'a',about:{id:'a',name:'Море'},other:{id:'b',name:'Узбережжя'},suggest:'Море',count:5,files:h.slice(0,5),
        before:[{label_id:'a',name:'Море',count:4,files:h.slice(0,4)},{label_id:'b',name:'Узбережжя',count:4,files:h.slice(1,5)}],after:[{label_id:null,name:'Море',count:5,files:h.slice(0,5)}]};
      openView((v)=>drawFinding(v,'t-merge',g),{tab:'findings'})""")
    w.wait("return document.querySelector('#view .label-ask.k-merge') && document.querySelectorAll('#view .set').length===3", "злиття: на екрані немає трьох наборів (зараз два, після один)")
    q = w.js("return document.querySelector('#view .finding-q').textContent")
    check(q == "Злити «Море» і «Узбережжя» в одну?", f"питання: «{q}»")
    marks = w.js("return [...document.querySelectorAll('#view .set-mark')].map(x=>x.textContent)")
    check(sorted(marks) == ["лише в «Море»", "лише в «Узбережжя»"], f"файли лише в одній мітці: {marks}")
    # S38: the name of the merged label is his: an empty field, «Злити» waits for it, a click lists the two labels
    name = w.find("#view .label-ask .merge-name")
    check(w.js("return arguments[0].value", name) == "", "поле назви при злитті не порожнє")
    yes = w.find("#view .label-ask .yes")
    check(w.js("return arguments[0].textContent", yes) == "Злити", "кнопка злиття не «Злити»")
    check(w.js("return arguments[0].disabled", yes), "«Злити» можна натиснути з порожньою назвою")
    w.click(name)
    w.wait("return !document.querySelector('#view .merge-drop').hidden", "клік на порожнє поле не відкрив список міток, що зливаються")
    opts = w.js("return [...document.querySelectorAll('#view .merge-drop .pick-name')].map(x=>x.textContent)")
    check(opts == ["#Море", "#Узбережжя"], f"у списку не ті мітки: {opts}")
    row = w.js("return document.querySelectorAll('#view .merge-drop .pick-row')[0]")
    if os.environ.get("UI_DEBUG"):
        print("S29 row", w.js("""const r=arguments[0].getBoundingClientRect();const t=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2);
            return [r.top,r.height,innerHeight,t&&t.className,document.activeElement&&document.activeElement.className]""", row))
    if os.environ.get("UI_DEBUG"):
        w.js("""window._log=[];for(const t of ['pointerdown','mousedown','pointerup','click','focus','blur'])document.addEventListener(t,(e)=>window._log.push(t+':'+(e.target.className||e.target.tagName)),true)""")
    w.click(row)
    if os.environ.get("UI_DEBUG"):
        print("S29 log", w.js("return [window._log, arguments[0].value, document.querySelector('#view .merge-drop').hidden, document.activeElement&&document.activeElement.className]", name))
    check(w.js("return arguments[0].value", name) == "Море", "вибрана мітка не стала назвою")
    check(not w.js("return arguments[0].disabled", yes), "«Злити» не ввімкнулось після вибору назви")
    what = w.js("return document.querySelector('#view .ask-what').textContent")
    check("«Узбережжя» зникне" in what, f"рядок під питанням: «{what}»")
    w.js("arguments[0].select()", name)
    w.keys("bereg")
    opts = w.js("return [...document.querySelectorAll('#view .merge-drop .pick-row')].map(x=>x.textContent)")
    check(opts and opts[0].startswith("#bereg") and "нова назва" in opts[0], f"нова назва не перша в списку: {opts}")
    w.key(KEY["esc"])
    w.key(KEY["esc"])


def s30(w):
    """The label page: reachable from the search (one label chosen), switches with a line each, other names in place."""
    home(w)
    chip = w.js("return [...document.querySelectorAll('#search-top .tok.label.pick')].find(x=>x.textContent.includes('Море'))")
    check(chip, "немає чипа #Море над полем")
    w.click(chip)
    link = w.find(".label-page-link", 8)
    w.click(link)
    w.wait("return !!document.querySelector('#view .label-settings')", "сторінка мітки без налаштувань")
    rows = w.js("return [...document.querySelectorAll('#view .label-settings .set-name')].map(x=>x.firstChild.textContent.trim())")
    for want in ["Показувати файли мітки скрізь", "Чутливе", "18+", "Інші назви"]:
        check(want in rows, f"на сторінці мітки немає «{want}»")
    lines = w.js("return [...document.querySelectorAll('#view .label-settings .set-name small')].filter(x=>x.textContent.trim()).length")
    check(lines >= 4, "не в кожного перемикача є пояснення")
    w.type(w.find("#view .alias-edit input"), "Sea")
    w.key(KEY["enter"])
    w.wait("return [...document.querySelectorAll('#view .alias-chips .chip')].some(x=>x.textContent.toLowerCase().includes('sea'))", "інша назва не додалась")
    title = w.find("#view .album-title")
    size = w.js("return getComputedStyle(arguments[0]).fontSize", title)
    w.click(title, count=2)
    edit = w.find("#view .album-title-edit", 5)
    check(w.js("return getComputedStyle(arguments[0]).fontSize", edit) == size, "при перейменуванні змінюється розмір шрифту")
    w.key(KEY["esc"])
    w.key(KEY["backspace"])


def s21(w):
    """From the viewer to a label page and Back: the viewer opens again on the same file. First, one click on a file
    opens the viewer while the selection bar's «Назва мітки» field is open (round 3, R3.1, under one click)."""
    home(w)
    hs = w.js("return [...document.querySelectorAll('#hits .hit')]")
    w.click(hs[0], mods=[KEY["ctrl"]])
    w.wait("return !document.querySelector('#search .selbar').hidden", "панель вибраного не з'явилась")
    time.sleep(0.4)
    pick = w.js("return [...document.querySelectorAll('#search .selbar button')].find(x=>x.textContent.includes('мітк'))")
    check(pick, "у панелі вибраного немає «Додати мітку…»")
    w.click(pick)
    w.wait("return !!document.querySelector('#search .selbar-pick.picking input')", "поле «Назва мітки» не відкрилось")
    t = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit&&h._hit.name.startsWith('море-'))")
    w.click(t)
    w.wait("return !document.getElementById('ql').hidden", "при відкритому полі «Назва мітки» клік по файлу не відкрив перегляд")
    check(not w.js("return !!document.querySelector('#search .selbar-pick.picking')"), "поле «Назва мітки» лишилось відкритим після кліку по файлу")
    name = w.js("return document.getElementById('ql-name').textContent")
    if w.js("return document.getElementById('ql-side').hidden"):
        w.click(w.find("#ql-info"))
    link = w.find("#ql-side .labs .label a", 8)
    w.click(link)
    w.wait("return document.getElementById('ql').hidden && document.getElementById('view').classList.contains('on')", "мітка з перегляду не відкрила сторінку мітки")
    w.key(KEY["backspace"])
    w.wait("return !document.getElementById('ql').hidden", "«Назад» не повернув до перегляду")
    check(w.js("return document.getElementById('ql-name').textContent") == name, "перегляд відкрився на іншому файлі")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
    check(w.js("return document.getElementById('search').classList.contains('on')"), "після перегляду не та сторінка")


def s39(w):
    """The label page's «…» menu has no «Коли діє мітка…» (the user, 2026-12-14)."""
    home(w)
    chip = w.js("return [...document.querySelectorAll('#search-top .tok.label.pick')].find(x=>x.textContent.includes('Море'))")
    check(chip, "немає чипа #Море над полем")
    if not w.js("return !!document.querySelector('.label-page-link')"):
        w.click(chip)
    w.click(w.find(".label-page-link", 8))
    w.wait("return !!document.querySelector('#view .label-settings')", "сторінка мітки не відкрилась")
    w.click(w.find("#view .omenu-btn"))
    items = w.js("return [...document.querySelectorAll('#view .omenu-list button')].map(x=>x.textContent)")
    check(items, "меню «…» мітки порожнє")
    check(not any("Коли діє" in i or "Період" in i for i in items), f"у меню мітки лишився період: {items}")
    w.key(KEY["esc"])
    w.key(KEY["backspace"])


def s40(w):
    """After a change the grid is drawn again in place: scrolled down, a label put on a file and the selection let go,
    the files at the top of the window stay there (the user, 2026-12-14)."""
    home(w)
    # «Що нового» read and put away: with every entry unread it leaves no room for a whole row of tiles
    w.js("document.querySelector('#news:not([hidden]) button')?.click()")
    box = w.find("#hits")
    w.js("arguments[0].scrollTop=arguments[0].scrollHeight/2", box)
    time.sleep(0.5)
    top_id = lambda: w.js("""const b=arguments[0], t=b.getBoundingClientRect().top;
        const h=[...b.querySelectorAll('.hit')].find(x=>x.getBoundingClientRect().bottom>t+40);return h&&h._hit.id""", box)
    first, was = top_id(), w.js("return arguments[0].scrollTop", box)
    check(was > 0, "сітку не вдалося прокрутити (замало файлів у тестовому архіві)")
    t = w.js("""const b=arguments[0], r=b.getBoundingClientRect();
        return [...b.querySelectorAll('.hit')].find(x=>{const q=x.getBoundingClientRect();return q.top>r.top+60&&q.bottom<r.bottom-120})""", box)
    w.click(t, mods=[KEY["ctrl"]])
    time.sleep(0.6)
    bar = "document.getElementById('hits').previousElementSibling"
    w.click(w.js(f"return {bar}.querySelector('.selbar-pick button')"))
    w.keys("check")
    w.key(KEY["enter"])
    w.wait(f"return /check/.test({bar}.textContent)", "мітка не стала на вибраний файл")
    w.click(w.js(f"return {bar}.querySelector('.selbar-x')"))
    time.sleep(1.5)
    check(w.js("return arguments[0].scrollTop", box) > 0, "після зміни сітка прокрутилась на самий верх")
    check(top_id() == first, "після зміни вгорі вікна інші файли")


def s11(w):
    home(w)
    hs = lambda i: w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i)
    w.click(hs(0), mods=[KEY["ctrl"]])
    w.click(hs(1), mods=[KEY["ctrl"]])
    bar = w.find(".selbar", 5)
    text = w.js("return arguments[0].textContent", bar)
    for want in ["Вибрано 2", "Додати мітку", "У кошик"]:
        check(want in text, f"у панелі вибраних немає «{want}»: «{text.strip()[:120]}»")
    # the labels are asked of the core, so they come a moment after the bar
    w.wait("return /Міток немає/.test(arguments[0].textContent)||!!arguments[0].querySelector('.selchip')", "панель мовчить про мітки вибраних файлів", 5, bar)


def s13(w):
    home(w)
    t = w.js("return document.querySelectorAll('#hits .hit')[0]")
    w.click(t, mods=[KEY["ctrl"]])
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
    w.click(w.js("return document.querySelectorAll('#hits .hit')[0]"), mods=[KEY["ctrl"]])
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
    # round 3 (R3.3): each heading once, what differs in words, the whole folder, both answers, one click opens a picture
    text = w.js("return document.getElementById('dups').innerText")
    check("≠" not in text, "на картках лишився знак «≠» без слів")
    check(sum(1 for h in heads if h.startswith("Дублікати")) == 1, f"заголовок «Дублікати» не один: {heads}")
    root = w.js("return folderName(archive.data)")
    wh = w.js("return [...document.querySelectorAll('#dups .dup-facts li')].map(x=>x.textContent).filter(t=>t.startsWith('Папка:'))")
    check(wh and all(t.startswith(f"Папка: {root}") for t in wh), f"папка не від головної папки архіву: {wh[:2]}")
    btns = w.js("return [...document.querySelectorAll('#dups .group-actions button')].map(b=>b.textContent)")
    check("Зберегти дублікати" in btns, f"немає «Зберегти дублікати»: {btns}")
    if w.js("return [...document.querySelectorAll('#dups .dup-part')][1].querySelectorAll('.dupcard').length"):
        check("Це не дублікати" in btns, f"у схожих немає «Це не дублікати»: {btns}")
    th = w.js("return document.querySelector('#dups .dup-file .thumb')")
    w.click(th)
    w.wait("return !document.getElementById('ql').hidden", "клік по мініатюрі не відкрив перегляд")
    w.key(KEY["esc"])


def s26(w):
    """«Нотатки»: the list of every note, newest first; a typed note joins it; one click opens a note."""
    home(w)
    w.tab("dictate")
    w.wait("return document.querySelectorAll('#notes-list .note-row').length>=3", "у списку «Усі нотатки» менше 3 нотаток архіву")
    check(w.js("return document.activeElement && document.activeElement.matches('#phrases .seg')"), "поле нотатки не готове для набору")
    w.js("window._kd=[];document.addEventListener('keydown',e=>_kd.push(e.key),true)")
    w.keys("perevirka spysku notatok")
    try:
        w.wait("return [...document.querySelectorAll('#notes-list .note-title')].some(x=>x.textContent.includes('perevirka spysku'))",
               "набрана нотатка не з'явилася в списку")
    except Exception as e:
        raise Fail(f"{e}; клавіші: {w.js('return _kd.join(\'\')')}; поле: «{w.js('return [...document.querySelectorAll(\'#phrases .seg\')].map(x=>x.textContent).join(\'/\')')}»; "
                   f"список: {w.js('return [...document.querySelectorAll(\'#notes-list .note-title\')].slice(0,2).map(x=>x.textContent).join(\' / \')')}")
    first = w.js("return document.querySelector('#notes-list .note-title').textContent")
    check("perevirka spysku" in first, f"нова нотатка не перша в списку: «{first}»")
    row = w.js("return [...document.querySelectorAll('#notes-list .note-row')].find(r=>r.textContent.includes('З архіву'))")
    w.click(row)
    w.wait("return !document.getElementById('ql').hidden", "клік не відкрив нотатку з архіву")
    w.key(KEY["esc"])
    w.wait("return document.getElementById('ql').hidden", "Esc не закрив переглядач")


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
    time.sleep(0.5)
    w.click([30, 400])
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


def pictures(w, out):
    """The screens of this round, for the report (PICTURES=<folder> ./run.sh)."""
    os.makedirs(out, exist_ok=True)
    home(w)
    # «Розповіді»: cards by years and months, then one opened
    w.tab("story")
    w.wait("return document.querySelectorAll('#batch-list .batch-card').length>0", "немає карток імпортів", 20)
    time.sleep(1)
    w.shot(f"{out}/01-story-cards.png")
    w.click(w.js("""const b=[...batches].sort((x,y)=>y.files-x.files)[0];return document.querySelector(`.batch-card[data-batch="${b.id}"]`)"""))
    w.wait("return document.querySelectorAll('#story-strip .hit').length>0", "картка не відкрилась", 15)
    time.sleep(1)
    w.js("document.getElementById('story').scrollTop=400")
    time.sleep(0.5)
    w.shot(f"{out}/02-story-opened-header-stays.png")
    w.click(w.find("#story-back"))
    # the second panel in «Папки» and in «Мітки»
    w.js("localStorage.setItem('panel2-closed','0')")
    w.tab("folders-root")
    w.find("#panel2 .tree-item.folder")
    time.sleep(1)
    w.shot(f"{out}/03-panel2-folders.png")
    w.tab("labels")
    w.wait("return document.querySelectorAll('#panel2 .tree-item[data-label]').length>=2", "у панелі немає міток")
    time.sleep(0.8)
    w.shot(f"{out}/04-panel2-labels.png")
    # «Повернути» after a merge
    home(w)
    w.call("POST", "/execute/async", {"script": """const d=arguments[arguments.length-1];page('albums').then(a=>{const m=Object.fromEntries(a.labels.map(l=>[l.name,l.id]));
      return act('merge',{id:m['Гори'],into_id:m['Море']})}).then(r=>{mergedToast('«Гори» тепер у «Море».',[r.label]);d(1)},e=>d(String(e)))""", "args": []})
    time.sleep(0.5)
    w.shot(f"{out}/05-merge-undo-toast.png")
    w.click(w.find("#toast button"))
    time.sleep(1)
    # Дублікати
    w.js("goTo('dups')")
    w.wait("return document.querySelectorAll('#dups .dup-file').length>0", "немає дублікатів", 20)
    time.sleep(1)
    w.shot(f"{out}/06-duplicates.png")
    # the viewer's side panel
    home(w)
    w.click(w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit&&h._hit.name.startsWith('море-'))"))
    w.wait("return !document.getElementById('ql').hidden", "перегляд не відкрився")
    time.sleep(0.6)
    if w.js("return !!document.getElementById('ql-info')") and not w.js("return !!document.querySelector('.ql-side:not([hidden]), #ql-side:not([hidden])')"):
        w.click(w.find("#ql-info"))
    time.sleep(0.8)
    w.shot(f"{out}/07-viewer-side-panel.png")
    w.key(KEY["esc"])
    # R3.9: the explanations in Параметри and one icon size on a bar
    w.tab("setup")
    time.sleep(1)
    w.shot(f"{out}/08-settings.png")
    w.js("const t=document.querySelector('#setup');t&&(t.scrollTop=700)")
    time.sleep(0.5)
    w.shot(f"{out}/09-settings-lower.png")
    home(w)
    sea = w.js("return [...document.querySelectorAll('#hits .hit')].filter(h=>h._hit&&h._hit.name.startsWith('море-')).slice(0,2)")
    w.click(sea[0], mods=(KEY["ctrl"],))
    w.click(sea[1], mods=(KEY["ctrl"],))
    time.sleep(0.6)
    w.shot(f"{out}/10-selection-bar-icons.png")
    w.key(KEY["esc"])


def s48(w):
    """«Повернути» in the toast after two labels are merged brings both back with their files (R3.2)."""
    home(w)
    count = "const d=arguments[arguments.length-1];page('albums').then(a=>d(Object.fromEntries(a.labels.map(l=>[l.name,[l.id,l.files]]))),e=>d(String(e)))"
    was = w.call("POST", "/execute/async", {"script": count, "args": []})
    check("Море" in was and "Гори" in was, f"немає міток Море і Гори: {was}")
    sea, hills = was["Море"][0], was["Гори"][0]
    w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];act('merge',{id:arguments[0],into_id:arguments[1]}).then(r=>{mergedToast('«Гори» тепер у «Море».',[r.label]);d(1)},e=>d(String(e)))", "args": [hills, sea]})
    back = w.find("#toast button")
    check("Повернути" in w.js("return arguments[0].innerText", back), "у повідомленні немає «Повернути»")
    mid = w.call("POST", "/execute/async", {"script": count, "args": []})
    check("Гори" not in mid, "мітка Гори лишилась після об'єднання")
    w.click(back)
    w.wait("return /повернуто/.test(document.querySelector('#toast').innerText)", "немає відповіді, що мітки повернуто")
    now = w.call("POST", "/execute/async", {"script": count, "args": []})
    check(now.get("Море") == was["Море"] and now.get("Гори") == was["Гори"], f"мітки не такі, як були: {was} → {now}")


def s49(w):
    """The second panel: in «Папки» the folder tree, in «Мітки» the labels with a search; elsewhere none;
    it hides and shows again, and stays as he left it (R3.4)."""
    home(w)
    w.js("localStorage.setItem('panel2-closed','0')")
    check(w.js("return document.getElementById('panel2').hidden"), "друга панель видна в «Усі файли»")
    w.tab("folders-root")
    w.find("#panel2 .tree-item.folder")
    check(w.js("return document.getElementById('panel2-title').innerText") == "Папки", "заголовок панелі не «Папки»")
    w.tab("labels")
    find = w.find("#panel2 input.panel2-search")
    w.wait("return document.querySelectorAll('#panel2 .tree-item[data-label]').length>=2", "у панелі немає міток")
    w.click(find)
    w.keys("mo")  # Latin on purpose (driver keymap): nothing matches, the list says so
    w.wait("return /немає/.test(document.getElementById('panel2-body').innerText)", "пошук у панелі не фільтрує")
    w.js("const f=document.querySelector('#panel2 input.panel2-search');f.value='Мо';f.dispatchEvent(new Event('input'))")
    rows = w.js("return [...document.querySelectorAll('#panel2 .tree-item[data-label]')].map(r=>r.innerText)")
    check(len(rows) == 1 and rows[0].startswith("Море"), f"пошук «Мо» дав {rows}")
    w.click(w.find("#panel2 .tree-item[data-label]"))
    w.wait("return document.getElementById('view').classList.contains('on') && /Море/.test(document.getElementById('view').innerText)", "клік по мітці в панелі не відкрив її")
    check(not w.js("return document.getElementById('panel2').hidden"), "панель зникла на сторінці мітки")
    w.click(w.find("#panel2-hide"))
    check(w.js("return document.getElementById('panel2').hidden"), "кнопка не сховала панель")
    w.tab("folders-root")
    check(w.js("return document.getElementById('panel2').hidden"), "сховану панель знову видно в «Папки»")
    w.click(w.find("#panel2-show"))
    w.find("#panel2 .tree-item.folder")
    w.tab("search")
    check(w.js("return document.getElementById('panel2').hidden && document.getElementById('panel2-show').hidden"), "панель видно поза «Папки» і «Мітки»")


def s50(w):
    """«Розповіді»: imports as cards by years and months, one line on what a card is, no «подія»; one click opens
    a card with all its files under a header that stays on top (R3.5)."""
    home(w)
    w.tab("story")
    cards = w.wait("return [...document.querySelectorAll('#batch-list .batch-card')]", "немає карток імпортів", 20)
    check(w.js("return !!document.querySelector('#batch-list .year-title') && !!document.querySelector('#batch-list .month-title')"), "картки не згруповано за роками й місяцями")
    text = w.js("return document.getElementById('story').innerText")
    check("подія" not in text.lower() and "події" not in text.lower(), "на сторінці є слово «подія»")
    check("за один раз" in text, "немає рядка про те, що таке картка")
    check(all(w.js("return !!arguments[0].querySelector('.batch-mic')", c) for c in cards), "не на кожній картці є мікрофон")
    # the largest import: its files must all be there, and the page long enough to scroll under the header
    big, n = w.js("""const b=[...batches].sort((x,y)=>y.files-x.files)[0];return [document.querySelector(`.batch-card[data-batch="${b.id}"]`), b.files]""")
    w.click(big)
    w.wait("return !document.getElementById('story-open').hidden", "клік не відкрив картку")
    w.wait("return document.querySelectorAll('#story-strip .hit').length===arguments[0]", f"у відкритій картці не всі {n} файлів", 15, n)
    w.js("document.getElementById('story').scrollTop=2000")
    time.sleep(0.3)
    top = w.js("const h=document.querySelector('#story .story-head').getBoundingClientRect(),t=document.getElementById('story').getBoundingClientRect();return Math.abs(h.top-t.top)")
    check(top < 4, f"шапка відкритої картки не тримається вгорі ({top}px)")
    check(w.js("return !!document.querySelector('#story .story-head #story-mic')"), "у шапці немає кнопки розповіді")
    w.click(w.find("#story-back"))
    w.wait("return !document.getElementById('story-list-view').hidden", "«Усі розповіді» не повернули до карток")


# ---------------------------------------------------------------- adding the same file twice (S31–S35)
CLASH_DIR = tempfile.mkdtemp(prefix="skrynia-clash-")


def add_files(w, *files):
    """Add files as the «+» button does, and wait until adding has finished."""
    w.js("window._added=null;window.__TAURI__.event.listen('import',e=>{if(e.payload.finished||e.payload.error)window._added=e.payload});")
    w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];window.__TAURI__.core.invoke('import_paths',{paths:arguments[0]}).then(()=>d(1),(e)=>d(String(e)))", "args": [list(files)]})
    return w.wait("return window._added", "додавання не закінчилось", 30)


def src_file(folder, name, text):
    d = os.path.join(CLASH_DIR, folder)
    os.makedirs(d, exist_ok=True)
    p = os.path.join(d, name)
    open(p, "w").write(text)
    return p


def top_names(w):
    return w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];window.__TAURI__.core.invoke('folder_list',{dir:''}).then(r=>d(r.files.map(f=>[f.disk_name,f.place_kind||'',!!f.linked])),(e)=>d(String(e)))", "args": []})


def clash_sheet(w):
    w.wait("return !!document.querySelector('dialog.clash-sheet[open]')", "вікно з питанням не з'явилось", 15)
    return w.js("const d=document.querySelector('dialog.clash-sheet[open]');return {title:d.querySelector('h3').textContent,buttons:[...d.querySelectorAll('.sheet-actions button')].map(b=>b.textContent),cards:d.querySelectorAll('.dup-file').length}")


def press(w, text):
    b = w.js("return [...document.querySelectorAll('dialog.clash-sheet[open] .sheet-actions button')].find(b=>b.textContent===arguments[0])||null", text)
    check(b, f"немає кнопки «{text}»")
    w.click(b)
    w.wait("return !document.querySelector('dialog.clash-sheet[open]')", "вікно з питанням не закрилось", 15)
    time.sleep(0.8)


def s31(w):
    """Same name, other content: «Пропустити / Замінити / Зберегти обидва»; «Зберегти обидва» gives (2)."""
    home(w)
    add_files(w, src_file("а", "план.txt", "Перший план\n"))
    r = add_files(w, src_file("б", "план.txt", "Другий, новіший план\n"))
    check(len(r["finished"]["questions"]) == 1, f"питань: {r}")
    sh = clash_sheet(w)
    check(sh["buttons"] == ["Пропустити", "Замінити", "Зберегти обидва"], f"кнопки: {sh['buttons']}")
    check(sh["cards"] == 2, "немає двох карток файлів")
    press(w, "Зберегти обидва")
    names = [n for n, _, _ in top_names(w)]
    check("план.txt" in names and "план (2).txt" in names, f"у папці: {names}")


def s32(w):
    """The very same file in that folder: only «Пропустити / Зберегти обидва»."""
    home(w)
    add_files(w, src_file("в", "план.txt", "Перший план\n"))
    sh = clash_sheet(w)
    check(sh["title"] == "Цей файл уже лежить тут", f"заголовок: {sh['title']}")
    check(sh["buttons"] == ["Пропустити", "Зберегти обидва"], f"кнопки: {sh['buttons']}")
    press(w, "Пропустити")


def s33(w):
    """Content in another folder: «Не додавати / Зберегти копію / Додати посиланням»; a link shows with an arrow."""
    home(w)
    add_files(w, src_file("г", "копія плану.txt", "Перший план\n"))
    sh = clash_sheet(w)
    check(sh["title"] == "Такий самий файл уже є в архіві", f"заголовок: {sh['title']}")
    check(sh["buttons"] == ["Не додавати", "Зберегти копію", "Додати посиланням"], f"кнопки: {sh['buttons']}")
    press(w, "Додати посиланням")
    got = {n: (k, l) for n, k, l in top_names(w)}
    check(got.get("копія плану.txt") == ("link", True), f"посилання: {got}")
    check(got.get("план.txt", ("", False))[1], f"справжній файл без позначки: {got}")
    w.js("openFolder('')")
    w.wait("return document.querySelectorAll('.tab.on .hit .link-mark').length>=2", "у папці немає стрілочок посилання", 15)


def s35(w):
    """Closing the question adds nothing more."""
    home(w)
    before = top_names(w)
    add_files(w, src_file("ґ", "план.txt", "Третій план, зовсім інший\n"))
    clash_sheet(w)
    w.key(KEY["esc"])
    w.wait("return !document.querySelector('dialog.clash-sheet[open]')", "Esc не закрив вікно", 10)
    time.sleep(0.5)
    check(top_names(w) == before, "після Esc у папці щось змінилось")


def toast(w):
    """What the message at the bottom says now."""
    return w.js("return document.getElementById('toast')?.innerText||''")


def css(value):
    """A value for [attribute="…"]: a Windows path has backslashes."""
    return value.replace("\\", "\\\\")


def s36(w):
    """Delete on a file with a link asks «Пропустити цей файл / У кошик разом з посиланнями»; the other goes at once."""
    home(w)
    w.js("openFolder('')")
    sel = ".tab.on .folder-files .hit"
    has = "return [...document.querySelectorAll(arguments[1])].some(h=>h._hit&&h._hit.disk_name===arguments[0])"
    w.wait(has, "у папці немає файлів з S31", 15, "план (2).txt", sel)
    tile = lambda n: w.js("return [...document.querySelectorAll(arguments[1])].find(h=>h._hit&&h._hit.disk_name===arguments[0])||null", n, sel)
    links = lambda: ("копія плану.txt", "link", True) in [tuple(x) for x in top_names(w)]
    check(tile("план.txt") and links(), "немає файлу з посиланням з S31 і S33")
    w.click(tile("план.txt"), mods=[KEY["ctrl"]])
    w.click(tile("план (2).txt"), mods=[KEY["ctrl"]])
    w.key(KEY["delete"])
    sh = clash_sheet(w)
    check(sh["title"] == "У файлу «план.txt» є посилання", f"заголовок: {sh['title']}")
    check(sh["buttons"] == ["Пропустити цей файл", "У кошик разом з посиланнями"], f"кнопки: {sh['buttons']}")
    press(w, "Пропустити цей файл")
    names = lambda: [x[0] for x in top_names(w)]
    end = time.time() + 10
    while "план (2).txt" in names() and time.time() < end:
        time.sleep(0.3)
    check("план (2).txt" not in names(), f"файл без посилань не пішов у кошик: {names()}, повідомлення: {toast(w)}")
    check("план.txt" in names() and links(), f"після «Пропустити» щось зникло: {top_names(w)}")
    w.js("openFolder('')")
    w.wait(has, "папка не показала файл з посиланням", 15, "план.txt", sel)
    w.click(tile("план.txt"), mods=[KEY["ctrl"]])
    w.key(KEY["delete"])
    clash_sheet(w)
    press(w, "У кошик разом з посиланнями")
    check("план.txt" not in names() and "копія плану.txt" not in names(), f"файл або посилання лишились: {names()}")
    undo = w.js("return [...document.querySelectorAll('#toast button')].find(b=>/Повернути/.test(b.textContent))||null")
    check(undo, "немає «Повернути»")
    w.click(undo)
    time.sleep(1)
    check("план.txt" in names() and links(), f"«Повернути» не повернуло файл з посиланням: {top_names(w)}")


def s37(w):
    """A GIF and a PNG of its first frame: the same pixels in two files, so «Схожі», never «Дублікати»."""
    home(w)
    w.tab("dups")
    w.wait("return document.querySelectorAll('#dups .dup-file').length>0", "на сторінці дублікатів немає файлів", 15)
    parts = w.js("""return [...document.querySelectorAll('#dups .dup-part')].map(p=>[p.querySelector('h3').textContent,
        [...p.querySelectorAll('.dupcard')].map(c=>c.innerText)])""")
    where = [(h, t) for h, cards in parts for t in cards if "анімація.gif" in t and "кадр.png" in t]
    check(where, f"GIF і PNG з тією самою картинкою не показано разом: {[h for h, _ in parts]}")
    head, text = where[0]
    check(head.startswith("Схожі"), f"GIF і PNG стоять у «{head}»")
    check("інший формат" in text.lower(), f"картка не каже, що формати різні: {text[:200]}")


def s42(w):
    """A label put on several files at once is his, as one put by hand: the archive's question about that label
    on those files is gone, also when another label has the same name (the user, 2026-12-14)."""
    home(w)
    names = ["місто-00.jpg", "місто-01.jpg", "місто-02.jpg"]
    idx = w.js("const h=[...document.querySelectorAll('#hits .hit')];return arguments[0].map(n=>h.findIndex(x=>x._hit&&x._hit.name===n))", names)
    check(all(i >= 0 for i in idx), f"у тестовому архіві немає {names}")
    hit = lambda i: w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", i)
    chip = "return [...document.querySelectorAll('#ql .labs .label')].filter(x=>x.textContent.includes('Озеро')).map(x=>x.classList.contains('unsure'))"

    def viewer(i):
        w.click(hit(i))
        w.wait("return !document.getElementById('ql').hidden", "клік не відкрив перегляд")
        w.wait(chip.replace("return ", "return (") + ").length>0", "у перегляді немає мітки «Озеро»", 10)
        got = w.js(chip)
        w.key(KEY["esc"])
        w.wait("return document.getElementById('ql').hidden", "Esc не закрив перегляд")
        return got

    check(viewer(idx[0]) == [True], "до початку «Озеро» мало бути питанням архіву")
    w.click(hit(idx[0]), mods=[KEY["ctrl"]])
    for i in idx[1:]:
        w.click(hit(i), mods=[KEY["ctrl"]])
    w.click(w.find("#search .selbar .selbar-pick > button", 5))
    w.wait("return document.activeElement && document.activeElement.matches('#search .selbar input')", "поле мітки не отримало курсор")
    w.keys("Озеро")
    w.key(KEY["enter"])
    w.wait("return !document.getElementById('toast').hidden && document.getElementById('toast').textContent.includes('Озеро')",
           "мітку не поставлено")
    w.key(KEY["esc"])
    for i in idx:
        got = viewer(i)
        check(got == [False], f"після «Додати мітку» на {names[idx.index(i)]} «Озеро» показано як {got} (True = запропонована)")


def s43(w):
    """Paging through photos in the viewer: each step puts one picture on the stage, already decoded; nothing is
    drawn first and then drawn again (docs/decisions.md, «Paging in the viewer: one draw per file»)."""
    home(w)
    at = w.js("""const hs=[...document.querySelectorAll('#hits .hit')].map(c=>c._hit&&c._hit.kind);
        for(let i=0;i+3<hs.length;i++) if(hs[i]==='image'&&hs[i+1]==='image'&&hs[i+2]==='image'&&hs[i+3]==='image') return i; return -1""")
    check(at >= 0, "у тестовому архіві немає чотирьох фото поспіль")
    w.click(w.js("return document.querySelectorAll('#hits .hit')[arguments[0]]", at))
    w.wait("const i=document.querySelector('#ql-stage img.ql-img');return i&&i.complete&&i.naturalWidth>0", "фото не з'явилося в перегляді", 8)
    for step, key in enumerate(["right", "right", "left"]):
        time.sleep(1.2)  # the next pictures are read ahead meanwhile
        w.js("""window.__draws=[];const s=document.getElementById('ql-stage');
            window.__drawsObs&&window.__drawsObs.disconnect();
            window.__drawsObs=new MutationObserver(ms=>ms.forEach(m=>m.addedNodes.forEach(n=>window.__draws.push(
              {cls:n.className||n.nodeName,ready:n.tagName==='IMG'?(n.complete&&n.naturalWidth>0):null}))));
            window.__drawsObs.observe(s,{childList:true});""")
        name = w.js("return document.getElementById('ql-name').textContent")
        w.key(KEY[key])
        w.wait("return document.getElementById('ql-name').textContent!==arguments[0]", "стрілка не перейшла до іншого файлу", 5, name)
        time.sleep(0.8)
        draws = w.js("window.__drawsObs.disconnect();return window.__draws")
        check(len(draws) == 1, f"крок {step + 1}: сцена малювалася {len(draws)} рази: {draws}")
        check(draws[0]["cls"] == "ql-img" and draws[0]["ready"], f"крок {step + 1}: на сцену стало не готове фото: {draws}")
    # held arrow: many steps at once end on the right picture, drawn
    for _ in range(3):
        w.key(KEY["right"])
    w.wait("""const i=document.querySelector('#ql-stage img.ql-img');const f=document.querySelector('#ql-film [aria-current] img');
        return i&&i.complete&&i.naturalWidth>0&&document.getElementById('ql-name').textContent.trim()""", "після швидкого гортання фото не з'явилося", 8)
    w.key(KEY["esc"])


def open_named(w, name):
    """Opens the file of that name from «Усі файли» in the viewer, by one click on its tile."""
    home(w)
    hit = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit&&h._hit.name===arguments[0])||null", name)
    check(hit, f"у тестовому архіві немає {name}")
    w.click(hit)
    w.wait("const i=document.querySelector('#ql-stage img.ql-img');return i&&i.complete&&i.naturalWidth>0&&i.offsetWidth>0", f"{name} не з'явився в перегляді", 8)
    time.sleep(0.4)


SHARP_STATE = """const i=document.querySelector('#ql-stage img.ql-img'),c=document.getElementById('ql-sharp'),s=document.getElementById('ql-stage');
    return {w:i.offsetWidth,h:i.offsetHeight,nw:i.naturalWidth,nh:i.naturalHeight,sw:s.clientWidth,sh:s.clientHeight,
            canvas:!c.hidden,hidden:i.style.opacity==='0',dpr:devicePixelRatio}"""


def s44(w):
    """Sharp enlarging (docs/decisions.md, «Pictures on the screen: small ones stay sharp»): by default a small
    picture opens at its own size; zoomed in, it is drawn on the canvas, enlarged by a whole number with no
    smoothing and then smoothed down, so its pixels stay hard squares at any scale."""
    w.js("setFillSmall(false)")
    open_named(w, "кадр.png")
    st = w.js(SHARP_STATE)
    check(st["w"] == st["nw"] and st["h"] == st["nh"], f"мала картинка відкрилась не у своєму розмірі: {st}")
    check(st["canvas"] == (st["dpr"] > 1), f"полотно для чіткого збільшення не там, де треба: {st}")
    for _ in range(4):
        w.key("+")
    time.sleep(0.4)
    st = w.js(SHARP_STATE)
    check(st["canvas"] and st["hidden"], f"збільшена картинка не малюється чітко: {st}")
    # the drawing itself: two pixels, black and white, at 10.5 screen pixels each. Enlarged 11 times with no
    # smoothing and smoothed down, the edge between them is at most two screen pixels wide, not a smear
    got = w.call("POST", "/execute/async", {"script": """const done=arguments[arguments.length-1];
        const a=document.createElement('canvas');a.width=2;a.height=1;const x=a.getContext('2d');
        x.fillStyle='#000';x.fillRect(0,0,1,1);x.fillStyle='#fff';x.fillRect(1,0,1,1);
        try{const c=document.createElement('canvas');c.width=21;c.height=4;
          const n=drawSharp(c.getContext('2d'),a,0,0,10.5,document.createElement('canvas'));const d=c.getContext('2d').getImageData(0,1,21,1).data;
          const row=[];for(let i=0;i<21;i++)row.push(d[i*4]);done({n,row});}catch(e){done({error:String(e)})}""", "args": []})
    check("error" not in got, f"чітке малювання не вдалося: {got}")
    row = got["row"]
    check(got["n"] == 11, f"крок без згладжування не кратний: {got}")
    soft = [v for v in row if 8 < v < 247]
    check(len(soft) <= 2 and row[0] < 8 and row[-1] > 247, f"межа пікселів розмита: {row}")
    w.key("0")
    w.key(KEY["esc"])


def s45(w):
    """«Розтягувати малі картинки на весь екран» on: a small picture fills the stage and is drawn sharp; off again,
    it opens at its own size."""
    w.js("setFillSmall(true)")
    try:
        open_named(w, "кадр.png")
        st = w.js(SHARP_STATE)
        fits = abs(st["w"] - min(st["sw"], st["sh"])) <= 1 or abs(st["h"] - min(st["sw"], st["sh"])) <= 1
        check(fits and st["w"] > st["nw"], f"мала картинка не розтягнулась на весь екран: {st}")
        check(st["canvas"] and st["hidden"], f"розтягнута картинка не малюється чітко: {st}")
        # a large photo is still only fitted
        w.key(KEY["esc"])
        open_named(w, "вершина.jpg")
        st = w.js(SHARP_STATE)
        check(st["w"] <= st["sw"] and st["h"] <= st["sh"], f"велика картинка не вмістилась: {st}")
        w.key(KEY["esc"])
    finally:
        w.js("setFillSmall(false)")
    w.tab("setup")
    check(w.js("return document.getElementById('fill-small').checked===false"), "перемикач у «Параметрах» не показує вибір")
    w.tab("search")


def s46(w):
    """A small picture in the grid shows as the file itself (not its JPEG preview) and, drawn larger than it is,
    as a copy enlarged by a whole number with no smoothing, which the window then smooths down to the tile."""
    home(w)
    hit = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit&&h._hit.name==='кадр.png')||null")
    check(hit, "у тестовому архіві немає кадр.png")
    thumb = w.js("return arguments[0]._hit.thumb", hit)
    check(thumb and not thumb.endswith(".jpg"), f"мала картинка в сітці показана JPEG-прев'ю: {thumb}")
    w.js("arguments[0].scrollIntoView({block:'center'})", hit)
    w.wait("const i=arguments[0].querySelector('img');return i&&i.src.startsWith('blob:')&&i.complete&&!i.classList.contains('sharpening')",
           "плитка малої картинки не стала чіткою", 8, hit)


def s47(w):
    """A label is found by any of its words, a part or a slip (the user, 2026-12-14: «Crystal Plus Hester» by «Plus»):
    in the search field (the first row still searches the text and stays highlighted), in «Додати мітку…» (a
    label found inside its name is shown but not highlighted: Enter still makes the typed label), in «Ще…»."""
    home(w)
    ids = w.js("return [...document.querySelectorAll('#hits .hit')].slice(0,2).map(h=>h._hit.id)")
    w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];act('mark',{files:arguments[0],name:'Crystal Plus Hester',sign:1}).then(()=>d(1),(e)=>d(String(e)))", "args": [ids]})
    w.call("POST", "/refresh")
    w.wait("return document.querySelectorAll('#hits .hit').length>0", "архів не відкрився після оновлення", 20)
    for typed in ["Plus", "hes crys", "crstl", "Hetser"]:
        w.click(w.find("#ff-input"))
        w.js("const i=document.getElementById('ff-input'); i.value=''; i.dispatchEvent(new Event('input'))")
        w.keys(typed)
        w.wait("return [...document.querySelectorAll('#ff-list .lab-row')].some(x=>x.textContent.includes('Crystal Plus Hester'))",
               f"пошук «{typed}» не показав мітку Crystal Plus Hester", 8)
        check(w.js("return !!document.querySelector('#ff-list .it.search.hl')"), f"після «{typed}» перший рядок «Шукати…» не підсвічений")
    w.key(KEY["esc"])
    w.js("const i=document.getElementById('ff-input'); i.value=''; i.dispatchEvent(new Event('input')); i.blur()")
    # «Додати мітку…» in the selection bar, on a file without the label: one that has it is rightly not offered it, and
    # which files come first depends on the second each was made in
    have = call_async(w, "invoke('filter_run',{query:{filter:{all:[{label:'Crystal Plus Hester'}]},sort:'newest'},limit:200,offset:0}).then(r=>d(r.files.map(f=>f.id)),(e)=>d(String(e)))")
    check(isinstance(have, list) and set(ids) <= set(have), f"мітка не на тих файлах, на які її поставлено: {have}")
    free = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>!arguments[0].includes(h._hit.id))||null", have)
    check(free, "немає файлу без мітки")
    w.click(free, mods=[KEY["ctrl"]])
    w.click(w.find("#search .selbar .selbar-pick > button", 5))
    w.wait("return document.activeElement && document.activeElement.matches('#search .selbar input')", "поле мітки не отримало курсор")
    w.keys("plus")
    w.wait("return [...document.querySelectorAll('#search .selbar .pick-row')].some(x=>x.textContent.includes('Crystal Plus Hester'))",
           "«Додати мітку…» за словом «plus» не показало мітку", 8)
    check(not w.js("return !!document.querySelector('#search .selbar .pick-row.hl')"),
          "мітку, знайдену всередині назви, підсвічено: Enter узяв би її замість набраного")
    w.key(KEY["down"])
    w.wait("return !!document.querySelector('#search .selbar .pick-row.hl')", "↓ не підсвітив знайдену мітку")
    w.key(KEY["esc"])
    # «Ще…»
    w.click(w.find("#more-chip", 5))
    w.wait("return !document.getElementById('more').hidden", "«Ще…» не відкрилось")
    w.js("const i=document.getElementById('more-q'); i.value='plsu'; i.dispatchEvent(new Event('input'))")
    w.wait("return [...document.querySelectorAll('#more-labels *')].some(x=>x.textContent.includes('Crystal Plus Hester'))",
           "«Ще…» за «plsu» не показало мітку", 8)
    w.js("const i=document.getElementById('more-q'); i.value=''; i.dispatchEvent(new Event('input')); closeMore()")
    home(w)



# ---------------------------------------------------------------- several spaces in one window (S57–S62)

SPACE2 = {}


def call_async(w, script, *args):
    return w.call("POST", "/execute/async", {"script": "const d=arguments[arguments.length-1];" + script, "args": list(args)})


def all_names(w):
    return w.js("return [...document.querySelectorAll('#hits .hit')].map(h=>h._hit&&h._hit.name)")


def s57(w):
    """A second space joins the window: its emoji first, the old space asks for its emoji once, the row of spaces
    at the bottom of the sidebar shows «Усі сховища» and both emoji, the new one marked."""
    home(w)
    src = tempfile.mkdtemp(prefix="skrynia-space2-src-")
    for i in range(3):
        open(os.path.join(src, f"робота-{i}.txt"), "w").write(f"Квартальний звіт номер {i}.\n")
    data2 = tempfile.mkdtemp(prefix="skrynia-space2-")
    SPACE2.update(src=src, data=data2)
    ok = call_async(w, "openArchive(arguments[0],{create:true,emoji:'🌻'}).then(d,(e)=>d(String(e)))", data2)
    check(ok is True, f"друге сховище не відкрилось: {ok}")
    w.wait("return !!document.querySelector('dialog.emoji-pick[open]')", "старе сховище не спитало емодзі")
    w.click(w.find('dialog.emoji-pick[open] .emoji-btn[title="🏠"]'))
    w.wait("return !document.querySelector('dialog.emoji-pick[open]')", "вибір емодзі не закрився")
    n = w.wait("return document.querySelectorAll('#space-bar .space-btn').length", "немає рядка сховищ")
    check(n == 3, f"у рядку сховищ {n} кнопок, а не 3")
    check(w.js("return document.querySelector('#space-bar .space-btn.on').dataset.space") == data2, "нове сховище не позначене")
    check(w.js("return !!document.querySelector('#space-bar .space-btn[data-space=\"*\"]')"), "немає «Усі сховища»")
    check(w.js("return spaces.list.find(x=>x.key!==arguments[0]).emoji") == "🏠", "емодзі старого сховища не збереглось", )
    call_async(w, "invoke('import_paths',{paths:[arguments[0]],space:spaces.now}).then(()=>d(1),(e)=>d(String(e)))", src)
    w.tab("search")
    w.wait("return document.querySelectorAll('#hits .hit').length===3", "у новому сховищі не 3 файли", 60)


def s58(w):
    """Moving into the other space (a click, or two fingers over the sidebar): only its files, its emoji in the search
    field, its root marked in «Папки»."""
    home_any(w)
    old = w.js("return spaces.list.find(x=>x.key!==arguments[0]).key", SPACE2["data"])
    w.click(w.find(f'#space-bar .space-btn[data-space="{css(old)}"]'))
    w.wait("return spaces.now===arguments[0]", "клік не перевів у старе сховище", 10, old)
    w.wait("return document.querySelectorAll('#hits .hit').length>3", "сітка не показала файли старого сховища", 20)
    check(not any(n and n.startswith("робота-") for n in all_names(w)), "у старому сховищі видно файли нового")
    check(w.js("return !!document.querySelector('#ff .ff-icon.ff-space img')"), "поле пошуку не показує емодзі сховища")
    w.tab("folders-root")
    w.wait("return !!document.querySelector('#panel2 .tree-item.space-root.here[data-space=\"'+arguments[0]+'\"]')", "у дереві не позначено корінь сховища", 10, css(old))
    # two fingers to the left over the sidebar: the next space (the new one)
    w.js("document.getElementById('tree').dispatchEvent(new WheelEvent('wheel',{deltaX:120,deltaY:0,bubbles:true,cancelable:true}))")
    w.wait("return spaces.now===arguments[0]", "свайп не перевів у наступне сховище", 10, SPACE2["data"])
    w.js("document.getElementById('tree').dispatchEvent(new WheelEvent('wheel',{deltaX:-120,deltaY:0,bubbles:true,cancelable:true}))")
    time.sleep(0.8)
    w.js("document.getElementById('tree').dispatchEvent(new WheelEvent('wheel',{deltaX:-120,deltaY:0,bubbles:true,cancelable:true}))")
    w.wait("return spaces.now===arguments[0]", "свайп назад не перевів у старе сховище", 10, old)


def home_any(w):
    if ql_open(w):
        w.key(KEY["esc"])
    w.js("document.querySelectorAll('dialog[open]').forEach(d=>d.close())")
    w.tab("search")


def s59(w):
    """«Усі сховища»: the files of both spaces, each tile with its space's emoji, the plain magnifier; one label name
    finds the files of both spaces."""
    home_any(w)
    w.click(w.find('#space-bar .space-btn[data-space="*"]'))
    w.wait("return spaces.now==='*'", "не перейшло в «Усі сховища»")
    w.wait("return document.querySelectorAll('#hits .hit').length>3 && [...document.querySelectorAll('#hits .hit')].some(h=>h._hit&&h._hit.name.startsWith('робота-'))",
           "у «Усіх сховищах» немає файлів обох сховищ", 20)
    check(w.js("return [...document.querySelectorAll('#hits .hit')].every(h=>h.querySelector('.space-mark img'))"), "не на кожній плитці є емодзі сховища")
    check(not w.js("return !!document.querySelector('#ff .ff-icon.ff-space')"), "у «Усіх сховищах» не проста лупа")
    # «Море» in the new space too: one word, the files of both
    rid = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit.name==='робота-0.txt')._hit.id")
    call_async(w, "invoke('act',{name:'mark',args:{files:[arguments[0]],name:'Море',sign:1}}).then(()=>d(1),(e)=>d(String(e)))", rid)
    r = call_async(w, "invoke('filter_run',{query:{filter:{all:[{label:'Море'}]},sort:'newest'},limit:100,offset:0}).then(d,(e)=>d(String(e)))")
    names = [f["name"] for f in r["files"]] if isinstance(r, dict) else r
    check(isinstance(r, dict) and "робота-0.txt" in names and any(n.startswith("море-") for n in names), f"«Море» знайшло {names}")


def s60(w):
    """In «Усі сховища» one click opens the viewer; a label added there goes on the file in its own space."""
    home_any(w)
    w.wait("return spaces.now==='*'", "не в «Усіх сховищах»")
    tile = w.js("return [...document.querySelectorAll('#hits .hit')].find(h=>h._hit.name==='робота-1.txt')")
    check(tile, "немає плитки робота-1.txt")
    w.click(tile)
    w.wait("return !document.getElementById('ql').hidden && /робота-1/.test(document.getElementById('ql-name').innerText)", "клік не відкрив файл", 10)
    w.key(KEY["esc"])
    rid = w.js("return arguments[0]._hit.id", tile)
    call_async(w, "invoke('act',{name:'mark',args:{files:[arguments[0]],name:'Звіт',sign:1}}).then(()=>d(1),(e)=>d(String(e)))", rid)
    new = call_async(w, "invoke('filter_run',{query:{filter:{all:[{label:'Звіт'}]}},limit:10,offset:0,space:arguments[0]}).then(r=>d(r.files.map(f=>f.name)),(e)=>d(String(e)))", SPACE2["data"])
    check(new == ["робота-1.txt"], f"мітка «Звіт» у новому сховищі: {new}")
    old = w.js("return spaces.list.find(x=>x.key!==arguments[0]).key", SPACE2["data"])
    there = call_async(w, "invoke('filter_run',{query:{filter:{all:[{label:'Звіт'}]}},limit:10,offset:0,space:arguments[0]}).then(r=>d(r.total),(e)=>d('error'))", old)
    check(there in (0, "error"), f"мітка «Звіт» потрапила в старе сховище: {there}")


def s61(w):
    """«Параметри»: «Усі сховища» off takes its button and its tree row away; a space left out of the search over all
    spaces leaves the all-spaces grid."""
    home_any(w)
    w.tab("setup")
    sw = w.find("#space-rows #all-view")
    w.js("const s=document.getElementById('all-view');s.checked=false;s.dispatchEvent(new Event('change'))")
    w.wait("return !document.querySelector('#space-bar .space-btn[data-space=\"*\"]') && spaces.now!=='*'", "«Усі сховища» не вимкнулись")
    w.js("const s=document.getElementById('all-view');s.checked=true;s.dispatchEvent(new Event('change'))")
    w.wait("return !!document.querySelector('#space-bar .space-btn[data-space=\"*\"]')", "«Усі сховища» не ввімкнулись")
    call_async(w, "invoke('space_hide',{key:arguments[0],hidden:true}).then(r=>{setSpaces(r);d(1)},(e)=>d(String(e)))", SPACE2["data"])
    w.click(w.find('#space-bar .space-btn[data-space="*"]'))
    w.tab("search")
    w.wait("return spaces.now==='*' && document.querySelectorAll('#hits .hit').length>0 && ![...document.querySelectorAll('#hits .hit')].some(h=>h._hit.name.startsWith('робота-'))",
           "приховане сховище лишилось у «Усіх сховищах»", 20)
    call_async(w, "invoke('space_hide',{key:arguments[0],hidden:false}).then(r=>{setSpaces(r);d(1)},(e)=>d(String(e)))", SPACE2["data"])


def s63(w):
    """«Усі сховища»: the pages of one space show the space he was in last and say so at the top; «Усі файли» does not."""
    home_any(w)
    w.click(w.find('#space-bar .space-btn[data-space="*"]'))
    w.wait("return spaces.now==='*'", "не перейшло в «Усі сховища»")
    check(w.js("return document.getElementById('space-note').hidden"), "у «Усіх файлах» є рядок про одне сховище")
    last = w.js("return spaceByKey(spaces.last).name")
    for tab in ["findings", "people", "dictate", "story", "trash"]:
        w.tab(tab)
        w.wait("return !document.getElementById('space-note').hidden && document.getElementById('space-note').innerText.includes(arguments[0]) && !!document.querySelector('#space-note img')",
               f"на «{tab}» немає рядка про сховище «{last}»", 10, last)
    w.tab("search")
    check(w.js("return document.getElementById('space-note').hidden"), "рядок лишився в «Усіх файлах»")


def s62(w):
    """«Прибрати з вікна»: the space leaves the window, its folder stays; with one space the row is gone and the field
    shows the plain magnifier."""
    home_any(w)
    w.tab("setup")
    rows = w.js("return [...document.querySelectorAll('#space-rows .space-row')].length")
    check(rows == 2, f"у «Сховищах» {rows} рядків")
    btn = w.js("return [...document.querySelectorAll('#space-rows .space-row')].find(r=>r.innerText.includes(arguments[0])).querySelector('button.quiet')",
               os.path.basename(SPACE2["data"]))
    w.click(btn)
    w.wait("return spaces.list.length===1 && document.getElementById('space-bar').hidden", "сховище не прибралось")
    check(os.path.isdir(SPACE2["data"]) and os.listdir(SPACE2["data"]), "тека сховища зникла з диска")
    check(not w.js("return !!document.querySelector('#ff .ff-icon.ff-space')"), "з одним сховищем не проста лупа")
    w.tab("search")
    w.wait("return document.querySelectorAll('#hits .hit').length>3", "сітка порожня після прибирання")


def one_way(path):
    """A path written one way, to compare: Windows takes both slashes and does not mind case."""
    return os.path.normcase(os.path.normpath(path))


def space_store(folder):
    return os.path.join(HOME["dir"], "spaces", json.load(open(f"{folder}/.skrynia/space.json"))["id"])


def s64(w):
    """The archive of the older layout has moved to the device: only his files and the service folder are left in its
    folder, the pictures still show, and the labels are all there."""
    home_any(w)
    base = ARCHIVE["dir"]
    store = space_store(base)
    end = time.time() + 20
    while time.time() < end and (os.path.exists(f"{base}/кеш") or os.path.exists(f"{base}/моделі")):
        time.sleep(0.3)
    left = sorted(os.listdir(base))
    check(all(n in (".skrynia", "Оригінали", "Нотатки", "Диктування", "Розповіді") for n in left), f"у теці сховища лишилось: {left}")
    check(os.path.isfile(f"{store}/skrynia.sqlite"), "бази немає на пристрої")
    check(os.path.isdir(f"{store}/кеш/прев'ю"), "прев'ю немає на пристрої")
    shown = w.wait("const p=[...document.querySelectorAll('#hits .hit img')].filter(i=>{const r=i.getBoundingClientRect();return r.bottom>0&&r.top<innerHeight});return p.length&&p.every(i=>i.complete&&i.naturalWidth>0)&&p.length", "прев'ю не показались", 20)
    check(shown > 3, f"картинок на сторінці {shown}")
    check(any(re.search(r"(/|%2F|%5C)spaces(/|%2F|%5C)", x) for x in w.js("return [...document.querySelectorAll('#hits .hit img')].map(i=>i.src)")),
          "жодна картинка не береться з пристрою")


def s65(w):
    """A model put on the device once is installed for every space, also a new one; nothing of it goes into a folder."""
    home_any(w)
    tools = f"{HOME['dir']}/інструменти"
    os.makedirs(tools, exist_ok=True)
    ffmpeg = f"{tools}/ffmpeg" + (".exe" if os.name == "nt" else "")
    shutil.copy(shutil.which("true"), ffmpeg)
    for s in w.js("return spaces.list.map(x=>x.key)"):
        f = call_async(w, "invoke('features',{space:arguments[0]}).then(d,(e)=>d(String(e)))", s)
        video = next(x for x in f if x["key"] == "video")
        check(video["state"] == "installed", f"у «{os.path.basename(s)}» «Відео й звук»: {video['state']}")
        check(not os.path.exists(f"{s}/інструменти"), "інструменти з'явились у теці сховища")
    os.remove(ffmpeg)


def journal_whole(folder):
    """Whether a journal kept in the space's folder has everything he entered (docs/journal.md)."""
    import glob
    return any('"on":"journal"' in open(f, encoding="utf-8").read() for f in glob.glob(f"{folder}/.skrynia/journal/*/own/*.jsonl"))


def s66(w):
    """The space's folder, copied elsewhere, opens as a space of its own with his labels; the first one keeps its own."""
    home_any(w)
    base = ARCHIVE["dir"]
    end = time.time() + 60
    while time.time() < end and not journal_whole(base):
        time.sleep(0.5)
    time.sleep(1)
    copy = tempfile.mkdtemp(prefix="skrynia-copy-") + "/Копія"
    shutil.copytree(base, copy)
    sea = "invoke('filter_run',{query:{filter:{all:[{label:'Море'}]}},limit:100,offset:0,space:arguments[0]}).then(r=>d(r.total),(e)=>d(String(e)))"
    before = call_async(w, sea, base)
    ok = call_async(w, "openArchive(arguments[0],{trust:true}).then(d,(e)=>d(String(e)))", copy)
    check(ok is True, f"копія не відкрилась: {ok}")
    w.js("document.querySelectorAll('dialog[open]').forEach(d=>d.querySelector('button.quiet')?.click())")
    check(space_store(copy) != space_store(base), "копія ділить базу з оригіналом")
    now = call_async(w, sea, copy)
    check(isinstance(now, int) and now > 0, f"у копії мітка «Море»: {now}")
    check(call_async(w, sea, base) == before, "мітки першого сховища змінились")
    where = call_async(w, "invoke('filter_run',{query:{filter:{all:[{label:'Море'}]}},limit:5,offset:0,space:arguments[0]}).then(async r=>d([(await invoke('file',{id:r.files[0].id,space:arguments[0]})).path]),(e)=>d(String(e)))", copy)
    check(any(p and one_way(p).startswith(one_way(copy)) for p in where), f"копія показує не свої файли: {where}")
    call_async(w, "invoke('space_remove',{key:arguments[0]}).then(r=>{setSpaces(r);d(1)},(e)=>d(String(e)))", copy)
    call_async(w, "spaceEntered().then(()=>d(1),(e)=>d(String(e)))")


def s67(w):
    """What he does with files in the folder itself, Скриня notices: a renamed file keeps its labels, a new one shows,
    one that is gone leaves the pages, and «Журнал змін» says so."""
    home_any(w)
    base = ARCHIVE["dir"]
    end = time.time() + 60
    while time.time() < end and not journal_whole(base):
        time.sleep(0.5)
    copy = tempfile.mkdtemp(prefix="skrynia-outside-") + "/Своя"
    shutil.copytree(base, copy)
    opened = "openArchive(arguments[0],{trust:true}).then(d,(e)=>d(String(e)))"
    ask = "invoke('filter_run',{query:{filter:{all:%s}},limit:200,offset:0,space:arguments[0]}).then(async r=>d(await Promise.all(r.files.map(async f=>(await invoke('file',{id:f.id,space:arguments[0]})).path))),(e)=>d(String(e)))"
    sea, everything = ask % "[{label:'Море'}]", ask % "[]"
    check(call_async(w, opened, copy) is True, "тека не відкрилась")
    w.js("document.querySelectorAll('dialog[open]').forEach(d=>d.querySelector('button.quiet')?.click())")
    paths = lambda ask, folder: [one_way(p) for p in call_async(w, ask, folder)]  # noqa: E731
    his = paths(sea, copy)
    check(isinstance(his, list) and len(his) > 0, f"файли з міткою «Море»: {his}")
    # let the first look at the folder pass, then close the space
    end = time.time() + 40
    while time.time() < end and not journal_whole(copy):
        time.sleep(0.5)
    time.sleep(12)
    call_async(w, "invoke('space_remove',{key:arguments[0]}).then(r=>{setSpaces(r);d(1)},(e)=>d(String(e)))", copy)
    was, folder = his[0], os.path.dirname(his[0])
    ext = os.path.splitext(was)[1]
    now = one_way(f"{folder}/перейменовано руками{ext}")
    os.rename(was, now)
    rest = [p.replace(one_way(base), one_way(copy)) for p in paths(everything, base)]
    lost = next(p for p in rest if p not in his)
    os.chmod(lost, 0o666)  # Скриня keeps his files from being changed; Windows would not delete such a file
    os.remove(lost)
    new = one_way(f"{copy}/Оригінали/покладено руками.txt")
    open(new, "w", encoding="utf-8").write("покладено в теку руками")
    os.utime(new, (time.time() - 60, time.time() - 60))
    check(call_async(w, opened, copy) is True, "тека не відкрилась удруге")
    end, seen = time.time() + 40, []
    while time.time() < end and not (now in seen and new in seen and lost not in seen):
        time.sleep(0.5)
        seen = paths(everything, copy)
    check(now in seen and was not in seen, "перейменований файл не під новою назвою")
    check(new in seen, "нового файлу не видно")
    check(lost not in seen, "видалений файл ще видно")
    check(now in paths(sea, copy), "мітка не лишилась на перейменованому файлі")
    said = json.dumps(call_async(w, "invoke('page',{name:'journal',args:{},space:arguments[0]}).then(d,(e)=>d(String(e)))", copy), ensure_ascii=False)
    for word in ("перенесено в теці", "нове в теці", "зникло з теки"):
        check(word in said, f"«Журнал змін» не каже «{word}»")
    call_async(w, "invoke('space_remove',{key:arguments[0]}).then(r=>{setSpaces(r);d(1)},(e)=>d(String(e)))", copy)
    call_async(w, "spaceEntered().then(()=>d(1),(e)=>d(String(e)))")


def bin_place(name):
    """Where a file lies on the disk while it is in the bin."""
    return f"{ARCHIVE['dir']}/Оригінали/.trash/{name}"


def in_bin(w, name):
    """A new file, added and put in the bin; its id."""
    got = add_files(w, src_file("кошик", name, f"Файл для кошика: {name}\n"))
    check((got.get("finished") or {}).get("new") == 1, f"файл «{name}» не додався: {got}")
    # asked past what the window keeps: it was not told of the new file yet
    fid = call_async(w, "coreRouted('folder_list',{dir:''}).then(r=>d((r.files.find(f=>f.disk_name===arguments[0])||{}).id||''),(e)=>d(String(e)))", name)
    check(fid and " " not in fid, f"файлу «{name}» немає в папці: {fid}")
    call_async(w, "act('trash',{files:[arguments[0]],how:'button'}).then(()=>d(1),(e)=>d(String(e)))", fid)
    check(os.path.isfile(bin_place(name)), f"«{name}» не в кошику")
    return fid


def lay_there(w, fid, days):
    """The file has been in the bin for so many days more (nobody can wait for them here)."""
    import contextlib, sqlite3
    # a look at the bin, so that the file is counted: the largest size is no question, and erases nothing here
    for gb in (256, 0):
        call_async(w, "act('emptying',{days:Number(arguments[0]),gb:arguments[1]}).then(()=>d(1),(e)=>d(String(e)))", emptying(w)["days"], gb)
    with contextlib.closing(sqlite3.connect(f"{space_store(ARCHIVE['dir'])}/skrynia.sqlite", timeout=30)) as con, con:
        n = con.execute("UPDATE bin_stays SET begun=begun-? WHERE file_id=?", (days * 86400, fid)).rowcount
    check(n == 1, "файл у кошику не порахований")


def emptying(w):
    return call_async(w, "pageNow('emptying').then(d,(e)=>d(String(e)))")


def choose(w, box, value):
    w.js("const s=document.getElementById(arguments[0]);s.value=arguments[1];s.dispatchEvent(new Event('change'))", box, value)


def bin_tiles(w):
    return w.js("return [...document.querySelectorAll('#trash .hit')].map(h=>[h._hit.name,h.innerText])")


def s68(w):
    """«Параметри» → «Кошик»: 30 days and no limit at first, all of his choices, how much lies there; the page «Кошик»
    says when files go, and leads to the setting."""
    home_any(w)
    in_bin(w, "старе.txt")
    w.tab("setup")
    days = w.wait("const s=document.getElementById('bin-days');return s.options.length&&[s.selectedOptions[0].textContent,[...s.options].map(o=>o.textContent)]", "немає вибору часу")
    check(days == ["30 діб", ["Ніколи", "1 день", "3 дні", "7 днів", "14 днів", "21 день", "30 діб", "60 діб", "90 діб", "333 доби"]], f"час: {days}")
    size = w.js("const s=document.getElementById('bin-gb');return [s.selectedOptions[0].textContent,[...s.options].map(o=>o.textContent)]")
    check(size == ["Без ліміту", ["Без ліміту", "4 ГБ", "16 ГБ", "32 ГБ", "256 ГБ"]], f"розмір: {size}")
    holds = w.js("return document.getElementById('bin-holds').textContent")
    check(re.search(r"Зараз у ньому [1-9]", holds), f"не сказано, скільки лежить у кошику: {holds}")
    w.tab("trash")
    w.wait("return document.querySelectorAll('#trash .hit').length>0", "у кошику немає файлу")
    said = w.js("return document.getElementById('trash').innerText")
    check("Файли зникають звідси назавжди через 30 діб." in said, f"сторінка «Кошик» каже: {said[:300]}")
    tile = [t for n, t in bin_tiles(w) if n == "старе.txt"]
    check(tile and "ще 30 діб" in tile[0], f"на плитці не сказано, скільки лишилось: {tile}")
    w.click(w.js("return [...document.querySelectorAll('#trash a')].find(a=>a.textContent==='Змінити')||null"))
    w.wait("const h=document.getElementById('bin-head');const r=h.getBoundingClientRect();return h.offsetParent&&r.top>=0&&r.bottom<=innerHeight", "«Змінити» не веде до налаштування")


def s69(w):
    """A shorter time asks before it erases anything; «Скасувати» leaves everything, «Стерти» erases what is older."""
    home_any(w)
    old = in_bin(w, "десятиденне.txt")
    lay_there(w, old, 10)
    in_bin(w, "свіже.txt")
    w.tab("setup")
    ready = "const s=document.getElementById('bin-days');return !document.querySelector('dialog[open]')&&s.value===arguments[0]"
    button = "return [...document.querySelectorAll('dialog[open] button')].find(b=>b.textContent===arguments[0])||null"
    w.wait(ready, "у «Параметрах» не 30 діб", 10, "30")
    choose(w, "bin-days", "3")
    w.wait("return document.querySelector('dialog[open]')?.innerText.includes('Стерти 1 файл з кошика?')", "немає питання про 1 файл")
    w.click(w.js(button, "Скасувати"))
    w.wait(ready, "після «Скасувати» вибір змінився", 10, "30")
    check(emptying(w)["days"] == 30, "після «Скасувати» вибір збережено")
    check(os.path.isfile(bin_place("десятиденне.txt")) and os.path.isfile(bin_place("свіже.txt")), "після «Скасувати» файл зник")
    choose(w, "bin-days", "3")
    w.click(w.wait(button, "немає «Стерти»", 10, "Стерти"))
    w.wait(ready, "вибір «3 дні» не зберігся", 15, "3")
    check(not os.path.exists(bin_place("десятиденне.txt")), "файл не стерто з диска")
    check(os.path.isfile(bin_place("свіже.txt")), "стерто файл, який щойно видалили")
    w.tab("trash")
    w.wait("return [...document.querySelectorAll('#trash .hit')].some(h=>h._hit.name==='свіже.txt'&&h.innerText.includes('ще 3 доби'))", "на плитці немає «ще 3 доби»")
    check("десятиденне.txt" not in [n for n, _ in bin_tiles(w)], "стертий файл лишився на сторінці")
    said = json.dumps(call_async(w, "page('journal').then(d,(e)=>d(String(e)))"), ensure_ascii=False)
    check("кошик очищено" in said and "десятиденне.txt" in said, "«Журнал змін» не каже про очищення")
    call_async(w, "act('emptying',{days:30,gb:0}).then(()=>d(1),(e)=>d(String(e)))")


def s70(w):
    """A file erased while the page «Кошик» is open: «Відновити» says so, and the file leaves the page."""
    home_any(w)
    fid = in_bin(w, "запізно.txt")
    lay_there(w, fid, 5)
    w.tab("trash")
    tile = "return [...document.querySelectorAll('#trash .hit')].find(h=>h._hit.name==='запізно.txt')||null"
    w.wait(tile, "у кошику немає файлу")
    r = call_async(w, "act('emptying',{days:3,gb:0,sure:true}).then(d,(e)=>d(String(e)))")
    check(r["erased"]["files"] >= 1 and not os.path.exists(bin_place("запізно.txt")), f"файл не стерто: {r}")
    w.click(w.js(tile), mods=[KEY["ctrl"]])
    w.click(w.wait("return [...document.querySelectorAll('#trash button')].find(b=>b.textContent==='Відновити'&&b.offsetParent)||null", "немає «Відновити»"))
    w.wait("return document.getElementById('toast').innerText.includes('Цього файлу вже немає')", "не сказано, що файл стерто")
    w.wait("return ![...document.querySelectorAll('#trash .hit')].some(h=>h._hit.name==='запізно.txt')", "стертий файл лишився на сторінці")
    call_async(w, "act('emptying',{days:30,gb:0}).then(()=>d(1),(e)=>d(String(e)))")


def s71(w):
    """«Розповіді»: words added to a story's file in another program are shown with its text; a text that comes while a
    story is being edited does not take away what he typed."""
    home_any(w)
    w.tab("story")
    w.click(w.wait("return document.querySelector('#batch-list .batch-card')", "немає карток імпортів", 20))
    w.wait("return !document.getElementById('story-open').hidden", "клік не відкрив картку")
    # the files of the card push the field down when they come
    w.wait("return document.querySelectorAll('#story-strip .hit').length===batches.find(b=>b.id===story.batch).files", "у картці не всі файли", 15)
    if w.js("return !document.querySelector('#story-tell details').open"):
        w.click(w.find("#story-tell summary"))  # «Або написати текстом»
    w.click(w.find("#story-typed"))
    w.keys("pohid na goverlu")
    w.click(w.find("#story-save-typed"))
    said = "return (document.querySelector('#story-note .story-text')||{}).textContent"
    w.wait(f"{said}==='Pohid na goverlu.'", "розповідь не збереглась")
    note = w.js("return story.name")
    path = os.path.join(ARCHIVE["dir"], "Розповіді", f"{note}.md")
    # what the background work says when a story's text is ready
    ready = "window.__TAURI__.event.emit('work',{...lastWork,step:'story',idle:false}).then(()=>d(1),(e)=>d(String(e)))"

    with open(path, "a", encoding="utf-8", newline="\n") as f:
        f.write("\nце було в Карпатах\n")
    check(call_async(w, ready) == 1, "подія не надіслалась")
    w.wait(f"{said}.includes('це було в Карпатах')", "дописаного в іншій програмі не видно")

    w.click(w.js("return [...document.querySelectorAll('#story-note button')].find(b=>b.textContent==='Редагувати')||null"))
    w.click(w.find("#story-note textarea"))
    w.js("const a=document.querySelector('#story-note textarea');a.setSelectionRange(a.value.length,a.value.length)")
    w.keys("udvoh")
    check(call_async(w, ready) == 1, "подія не надіслалась")
    time.sleep(1.5)
    typed = w.js("return (document.querySelector('#story-note textarea')||{}).value")
    check(typed and typed.endswith("udvoh"), f"надруковане зникло: {typed!r}")
    # another program saves the file while he is still editing it
    with open(path, "a", encoding="utf-8", newline="\n") as f:
        f.write("\nі ще рядок з Блокнота\n")
    w.click(w.js("return [...document.querySelectorAll('#story-note button')].find(b=>b.textContent==='Зберегти')||null"))
    w.wait(f"{said}?.includes('udvoh')", "правка не збереглась")
    check("і ще рядок з Блокнота" in w.js(said), "у вікні немає того, що записала інша програма")
    with open(path, encoding="utf-8") as f:
        kept = f.read()
    check("Pohid na goverlu." in kept and "це було в Карпатах" in kept and "udvoh" in kept and "і ще рядок з Блокнота" in kept, f"у файлі: {kept!r}")
    w.click(w.find("#story-back"))


def s72(w):
    """«Нотатки»: a note open in the window keeps what another program writes into its file, and leaving a note that he
    did not change leaves the file alone."""
    home_any(w)
    w.tab("dictate")
    call_async(w, "newTextNote().then(()=>d(1),(e)=>d(String(e)))")
    w.click(w.find("#phrases .seg"))
    w.keys("moloko")
    path = w.wait("return savedTxt", "нотатка не збереглась")
    w.wait("return shown==='moloko'", "нотатка не дозбереглась")

    def held():
        with open(path, encoding="utf-8", newline="") as f:
            return f.read()

    def until(what, why):
        for _ in range(40):
            if held() == what:
                return
            time.sleep(0.25)
        check(False, f"{why}: {held()!r}")

    until("moloko", "у файлі не те")
    with open(path, "a", encoding="utf-8", newline="") as f:
        f.write("\r\nсіль\r\n")
    w.keys(" i hlib")
    until("moloko i hlib\r\nсіль\r\n", "після набору у файлі")
    w.keys(" ta syr")
    until("moloko i hlib ta syr\r\nсіль\r\n", "після другого набору у файлі")

    # opened again it shows both; left with nothing changed, the file stays as the other program saved it
    open_it = "invoke('page',{name:'notes'}).then(r=>openOwnNote(r.files.find(h=>h.note_path===%s))).then(()=>d(1),(e)=>d(String(e)))"
    check(call_async(w, open_it % json.dumps(path)) == 1, "нотатка не відкрилась")
    check("сіль" in w.js("return $('phrases').textContent"), "у вікні немає того, що записала інша програма")
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write("зовсім інше\r\n")
    call_async(w, "newTextNote().then(()=>d(1),(e)=>d(String(e)))")
    time.sleep(1.5)
    check(held() == "зовсім інше\r\n", f"нотатку змінено без нього: {held()!r}")
    os.remove(path)


HOME, ARCHIVE = {}, {}

SCENARIOS = {"S64": s64, "S43": s43, "S44": s44, "S45": s45, "S46": s46, "S42": s42, "S1": s1, "S2": s2, "S3": s3, "S5": s5, "S6": s6, "S8": s8, "S9": s9, "S10": s10, "S11": s11,
             "S13": s13, "S14": s14, "S15": s15, "S16": s16, "S17": s17, "S20": s20, "S21": s21, "S23": s23, "S25": s25,
             "S26": s26, "S19": s19, "S29": s29, "S30": s30, "S27": s27, "S28": s28,
             "S31": s31, "S32": s32, "S33": s33, "S35": s35, "S36": s36, "S37": s37, "S39": s39, "S40": s40, "S47": s47,
             "S48": s48, "S49": s49, "S50": s50,
             "S57": s57, "S58": s58, "S59": s59, "S60": s60, "S61": s61, "S63": s63, "S65": s65, "S62": s62, "S66": s66, "S67": s67,
             "S68": s68, "S69": s69, "S70": s70, "S71": s71, "S72": s72}
BY_EYE = ["S4 (рамка мишею)", "S7 (коліщатко й масштаб)", "S12 (× у панелі вибраних)", "S18 (зберегти зріз)",
          "S21 (бічні кнопки миші й жести)", "S22 (стовпчик років)", "S24 (відновлення з кошика)", "S34 («Замінити» → Кошик: перевірено тестом ядра)",
          "S41 (сторінка мітки лишається на місці)"]


def write_junit(path, results):
    """The results in the form the test statistics read (rust/tools/test_stats.py)."""
    import xml.etree.ElementTree as ET
    root = ET.Element("testsuites")
    suite = ET.SubElement(root, "testsuite", name="window")
    for name, seconds, why in results:
        case = ET.SubElement(suite, "testcase", name=name, time=f"{seconds:.3f}")
        if why is not None:
            ET.SubElement(case, "failure", message=why)
    ET.ElementTree(root).write(path, encoding="utf-8")


def main():
    app, archive = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    only = sys.argv[3:] or list(SCENARIOS)
    ARCHIVE["dir"] = archive
    shots = os.environ.get("SHOTS")
    procs = []
    windows = os.name == "nt"
    # the real name of the folder for temporary files: Windows may give it in the short form (RUNNER~1)
    tempfile.tempdir = os.path.realpath(tempfile.gettempdir())
    if not windows and not os.environ.get("DISPLAY"):
        procs.append(subprocess.Popen(["Xvfb", ":98", "-screen", "0", "1280x820x24"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        os.environ["DISPLAY"] = ":98"
        time.sleep(1)
    conf = tempfile.mkdtemp(prefix="skrynia-ui-")
    driver = ["tauri-driver", "--port", str(PORT)]
    if windows:
        # Windows gives a program no other settings folder, so there only a machine made for the check will do
        if os.environ.get("GITHUB_ACTIONS") != "true":
            sys.exit("On Windows the scenarios use the real settings folder of Скриня: run them only in the check on GitHub.")
        config, HOME["dir"] = os.path.join(os.environ["APPDATA"], "ua.skrynia.app"), os.path.join(os.environ["LOCALAPPDATA"], "ua.skrynia.app")
        driver = [os.path.join(os.environ["EDGEWEBDRIVER"], "msedgedriver.exe"), f"--port={PORT}"]
    else:
        config = f"{conf}/ua.skrynia.app"
        # the device's own data folder: the archive's database, previews and models move there on opening
        HOME["dir"] = f"{conf}/data/ua.skrynia.app"
    os.makedirs(config, exist_ok=True)
    json.dump({"data": archive, "work_ok": [archive], "recent": [archive]}, open(f"{config}/settings.json", "w", encoding="utf-8"))
    env = dict(os.environ, XDG_CONFIG_HOME=conf, XDG_DATA_HOME=f"{conf}/data", WEBKIT_DISABLE_COMPOSITING_MODE="1")
    loud = None if os.environ.get("UI_DEBUG") else subprocess.DEVNULL
    procs.append(subprocess.Popen(driver, env=env, stdout=loud, stderr=loud))
    time.sleep(1.5)
    failed = 0
    results = []  # (scenario, seconds, what went wrong)
    w = None
    try:
        w = Window(app)
        w.wait("return document.querySelectorAll('#hits .hit').length>0", "архів не відкрився", 40)
        setup(w)
        if os.environ.get("PICTURES"):
            pictures(w, os.environ["PICTURES"])
            only = []
        for name in only:
            began = time.time()
            try:
                SCENARIOS[name](w)
                print(f"PASS {name}", flush=True)
                results.append((name, time.time() - began, None))
            except Exception as e:
                failed += 1
                why = str(e) if isinstance(e, Fail) else traceback.format_exc(limit=2).strip().splitlines()[-1]
                print(f"FAIL {name}: {why}", flush=True)
                results.append((name, time.time() - began, why))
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
        if os.environ.get("JUNIT"):
            write_junit(os.environ["JUNIT"], results)
    print(f"{len(only) - failed} of {len(only)} passed")
    sys.exit(failed)


if __name__ == "__main__":
    main()
