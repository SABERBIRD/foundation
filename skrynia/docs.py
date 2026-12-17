"""Читачі документів: текст + вбудовані метадані. Стандартна бібліотека Python,
для PDF — pypdf (необов'язково: без нього PDF чекає в «Вміст не розібрано»).

Кожен читач має назву й версію; новий формат = ще один читач у READERS.
"""

import email
import email.policy
import re
import zipfile
from datetime import datetime
from email.utils import parsedate_to_datetime
from html.parser import HTMLParser
from xml.etree import ElementTree as ET

MAX_TEXT = 300_000


# ---------------------------------------------------------------- допоміжне

def decode_bytes(raw: bytes) -> str:
    if raw.startswith(b"\xef\xbb\xbf"):
        return raw[3:].decode("utf-8", "replace")
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")):
        return raw.decode("utf-16", "replace")
    try:
        return raw.decode("utf-8")
    except UnicodeDecodeError:
        pass
    if raw[:200].count(b"\x00") > 20:
        try:
            return raw.decode("utf-16-le")
        except UnicodeDecodeError:
            pass
    return raw.decode("cp1251", "replace")


def _iso(s):
    """Різні формати дат документів → ISO (місцевий час без зони) або None."""
    if not s:
        return None
    if isinstance(s, datetime):
        d = s
    else:
        s = str(s).strip()
        m = re.match(r"D:(\d{4})(\d{2})?(\d{2})?(\d{2})?(\d{2})?(\d{2})?", s)       # PDF
        if m:
            parts = [int(p) if p else (1 if i < 3 else 0) for i, p in enumerate(m.groups())]
            try:
                d = datetime(*parts)
            except ValueError:
                return None
        else:
            try:
                d = datetime.fromisoformat(s.replace("Z", "+00:00"))
            except ValueError:
                return None
    if d.tzinfo is not None:
        d = d.astimezone().replace(tzinfo=None)
    if d.year < 1980 or d.year > 2100:
        return None
    return d.replace(microsecond=0).isoformat()


JUNK_META = {"anonymous", "untitled", "unknown", "user", "admin", "administrator", "author", "owner",
             "користувач", "пользователь", "без назви", "без названия", "document", "документ", "noname", "-"}


def clean_meta(meta: dict) -> dict:
    """Прибрати порожні й шаблонні значення («anonymous», «untitled»…)."""
    return {k: v for k, v in meta.items()
            if v not in (None, "") and not (isinstance(v, str) and v.strip().lower() in JUNK_META)}


def detect_lang(text: str) -> str | None:
    sample = text[:20000].lower()
    cyr = len(re.findall(r"[а-яіїєґё]", sample))
    lat = len(re.findall(r"[a-z]", sample))
    if cyr + lat < 30:
        return None
    if cyr > lat:
        uk = len(re.findall(r"[іїєґ]", sample))
        ru = len(re.findall(r"[ыэъё]", sample))
        if uk >= ru and uk > 0:
            return "uk"
        if ru > uk:
            return "ru"
        return "cyr"
    return "en"


def _local(tag: str) -> str:
    return tag.rsplit("}", 1)[-1]


# ---------------------------------------------------------------- прості тексти

def read_text(path):
    with open(path, "rb") as f:
        raw = f.read(MAX_TEXT * 2)
    return {"text": decode_bytes(raw)[:MAX_TEXT], "meta": {}}


class _HTMLText(HTMLParser):
    BLOCK = {"p", "div", "br", "li", "tr", "h1", "h2", "h3", "h4", "h5", "h6", "table", "section", "article"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.out, self.skip, self.in_title, self.title = [], 0, False, ""

    def handle_starttag(self, tag, attrs):
        if tag in ("script", "style", "noscript"):
            self.skip += 1
        elif tag == "title":
            self.in_title = True
        elif tag in self.BLOCK:
            self.out.append("\n")

    def handle_endtag(self, tag):
        if tag in ("script", "style", "noscript") and self.skip:
            self.skip -= 1
        elif tag == "title":
            self.in_title = False
        elif tag in ("td", "th"):
            self.out.append("\t")

    def handle_data(self, data):
        if self.in_title:
            self.title += data
        elif not self.skip:
            self.out.append(data)


def html_to_text(src: str):
    p = _HTMLText()
    try:
        p.feed(src)
        p.close()
    except Exception:
        pass
    text = re.sub(r"[ \t\r\f\v]+", " ", "".join(p.out))
    text = re.sub(r"\n\s*\n+", "\n\n", text).strip()
    return text, p.title.strip()


def read_html(path):
    with open(path, "rb") as f:
        raw = f.read(MAX_TEXT * 4)
    m = re.search(rb"charset=[\"']?([\w-]+)", raw[:4000], re.I)
    src = None
    if m:
        try:
            src = raw.decode(m.group(1).decode("ascii"), "replace")
        except LookupError:
            pass
    text, title = html_to_text(src or decode_bytes(raw))
    return {"text": text[:MAX_TEXT], "meta": {"title": title} if title else {}}


# ---------------------------------------------------------------- RTF

_RTF_SKIP = {"fonttbl", "colortbl", "stylesheet", "info", "pict", "object", "header", "footer",
             "headerl", "headerr", "footerl", "footerr", "listtable", "listoverridetable", "revtbl",
             "rsidtbl", "generator", "xmlnstbl", "themedata", "colorschememapping", "latentstyles",
             "datastore", "filetbl", "fldinst", "mmathPr", "pgdsctbl"}
_RTF_TOKEN = re.compile(r"\\([a-zA-Z]+)(-?\d+)? ?|\\'([0-9a-fA-F]{2})|\\(.)|([{}])|([^\\{}]+)", re.S)


def rtf_to_text(src: str) -> str:
    codepage = "cp1252"
    m = re.search(r"\\ansicpg(\d+)", src[:2000])
    if m:
        codepage = "cp" + m.group(1)
    out, stack = [], []
    skip, uc, pending_skip = False, 1, 0
    hexbuf = bytearray()

    def flush_hex():
        if hexbuf:
            if not skip:
                try:
                    out.append(bytes(hexbuf).decode(codepage, "replace"))
                except LookupError:
                    out.append(bytes(hexbuf).decode("cp1252", "replace"))
            hexbuf.clear()

    for word, arg, hx, ch, brace, text in _RTF_TOKEN.findall(src):
        if hx:
            if pending_skip:
                pending_skip -= 1
                continue
            hexbuf.append(int(hx, 16))
            continue
        flush_hex()
        if brace == "{":
            stack.append((skip, uc))
        elif brace == "}":
            if stack:
                skip, uc = stack.pop()
        elif ch:
            if ch == "*":
                skip = True
            elif ch in "\\{}" and not skip:
                out.append(ch)
            elif ch == "~" and not skip:
                out.append(" ")
            elif ch == "\n" and not skip:
                out.append("\n")
        elif word:
            if word in _RTF_SKIP:
                skip = True
            elif word == "uc" and arg:
                uc = int(arg)
            elif word == "u" and arg:
                if not skip:
                    n = int(arg)
                    out.append(chr(n + 65536 if n < 0 else n))
                pending_skip = uc
            elif skip:
                continue
            elif word in ("par", "line", "row", "sect", "page"):
                out.append("\n")
            elif word in ("tab", "cell"):
                out.append("\t")
        elif text:
            if pending_skip:
                drop = min(pending_skip, len(text))
                text = text[drop:]
                pending_skip -= drop
            if not skip:
                out.append(text.replace("\r", "").replace("\n", ""))
    flush_hex()
    return re.sub(r"\n\s*\n+", "\n\n", "".join(out)).strip()


def read_rtf(path):
    with open(path, "rb") as f:
        src = f.read(MAX_TEXT * 8).decode("latin-1")
    return {"text": rtf_to_text(src)[:MAX_TEXT], "meta": {}}


# ---------------------------------------------------------------- Office Open XML / OpenDocument

def _ooxml_meta(z: zipfile.ZipFile) -> dict:
    meta = {}
    try:
        root = ET.fromstring(z.read("docProps/core.xml"))
        for el in root:
            n, v = _local(el.tag), (el.text or "").strip()
            if not v:
                continue
            if n == "title":
                meta["title"] = v
            elif n == "creator":
                meta["author"] = v
            elif n == "lastModifiedBy":
                meta["modified_by"] = v
            elif n == "created":
                meta["created"] = _iso(v)
            elif n == "modified":
                meta["modified"] = _iso(v)
    except (KeyError, ET.ParseError):
        pass
    try:
        root = ET.fromstring(z.read("docProps/app.xml"))
        for el in root:
            n, v = _local(el.tag), (el.text or "").strip()
            if n == "Application" and v:
                meta["app"] = v
            elif n == "Pages" and v.isdigit():
                meta["pages"] = int(v)
    except (KeyError, ET.ParseError):
        pass
    return {k: v for k, v in meta.items() if v}


def read_docx(path):
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read("word/document.xml"))
        paras = []
        for p in root.iter():
            if _local(p.tag) != "p":
                continue
            parts = []
            for el in p.iter():
                n = _local(el.tag)
                if n == "t" and el.text:
                    parts.append(el.text)
                elif n == "tab":
                    parts.append("\t")
                elif n in ("br", "cr"):
                    parts.append("\n")
            paras.append("".join(parts))
        meta = _ooxml_meta(z)
    text = re.sub(r"\n{3,}", "\n\n", "\n".join(paras)).strip()
    return {"text": text[:MAX_TEXT], "meta": meta}


def read_xlsx(path, max_rows: int = 3000):
    with zipfile.ZipFile(path) as z:
        shared = []
        if "xl/sharedStrings.xml" in z.namelist():
            for si in ET.fromstring(z.read("xl/sharedStrings.xml")):
                shared.append("".join(t.text or "" for t in si.iter() if _local(t.tag) == "t"))
        names = []
        try:
            wb = ET.fromstring(z.read("xl/workbook.xml"))
            names = [el.get("name") for el in wb.iter() if _local(el.tag) == "sheet"]
        except (KeyError, ET.ParseError):
            pass
        sheets = sorted((n for n in z.namelist() if re.match(r"xl/worksheets/sheet\d+\.xml$", n)),
                        key=lambda n: int(re.search(r"(\d+)\.xml$", n).group(1)))
        out = []
        for i, sh in enumerate(sheets):
            out.append(f"## {names[i] if i < len(names) else sh}")
            rows = 0
            for row in ET.fromstring(z.read(sh)).iter():
                if _local(row.tag) != "row":
                    continue
                cells = []
                for c in row:
                    if _local(c.tag) != "c":
                        continue
                    t = c.get("t")
                    v = next((x.text for x in c if _local(x.tag) == "v"), None)
                    if t == "s" and v is not None and v.isdigit() and int(v) < len(shared):
                        cells.append(shared[int(v)])
                    elif t == "inlineStr":
                        cells.append("".join(x.text or "" for x in c.iter() if _local(x.tag) == "t"))
                    elif v is not None:
                        cells.append(v)
                if any(cells):
                    out.append("\t".join(cells))
                rows += 1
                if rows >= max_rows:
                    out.append("…")
                    break
        meta = _ooxml_meta(z)
        meta["sheets"] = len(sheets)
    return {"text": "\n".join(out)[:MAX_TEXT], "meta": meta}


def read_pptx(path):
    with zipfile.ZipFile(path) as z:
        slides = sorted((n for n in z.namelist() if re.match(r"ppt/slides/slide\d+\.xml$", n)),
                        key=lambda n: int(re.search(r"(\d+)\.xml$", n).group(1)))
        out = []
        for s in slides:
            root = ET.fromstring(z.read(s))
            out.append(" ".join(t.text for t in root.iter() if _local(t.tag) == "t" and t.text))
        meta = _ooxml_meta(z)
        meta["pages"] = len(slides)
    return {"text": "\n".join(out)[:MAX_TEXT], "meta": meta}


def _odf_meta(z) -> dict:
    meta = {}
    try:
        root = ET.fromstring(z.read("meta.xml"))
    except (KeyError, ET.ParseError):
        return meta
    for el in root.iter():
        n, v = _local(el.tag), (el.text or "").strip()
        if n == "title" and v:
            meta["title"] = v
        elif n == "initial-creator" and v:
            meta["author"] = v
        elif n == "creator" and v:
            meta.setdefault("author", v)
        elif n == "creation-date" and v:
            meta["created"] = _iso(v)
        elif n == "date" and v:
            meta["modified"] = _iso(v)
        elif n == "generator" and v:
            meta["app"] = v
        elif n == "document-statistic":
            for k, val in el.attrib.items():
                if _local(k) == "page-count" and val.isdigit():
                    meta["pages"] = int(val)
    return {k: v for k, v in meta.items() if v}


def read_odf(path):
    with zipfile.ZipFile(path) as z:
        root = ET.fromstring(z.read("content.xml"))
        out = []
        for el in root.iter():
            n = _local(el.tag)
            if n == "table-row":
                cells = ["".join(c.itertext()).strip() for c in el if _local(c.tag) == "table-cell"]
                if any(cells):
                    out.append("\t".join(cells))
                el.clear()
            elif n in ("p", "h"):
                # абзаци всередині таблиць уже взято рядком таблиці
                out.append("".join(el.itertext()))
        meta = _odf_meta(z)
    return {"text": re.sub(r"\n{3,}", "\n\n", "\n".join(out)).strip()[:MAX_TEXT], "meta": meta}


# ---------------------------------------------------------------- PDF

def have_pypdf() -> bool:
    try:
        import pypdf  # noqa: F401
        return True
    except ImportError:
        return False


def read_pdf(path):
    import logging
    import pypdf
    logging.getLogger("pypdf").setLevel(logging.ERROR)
    r = pypdf.PdfReader(str(path))
    if r.is_encrypted:
        try:
            r.decrypt("")
        except Exception:
            return {"text": "", "meta": {"encrypted": True}, "flags": ["зашифрований"]}
    meta = {"pages": len(r.pages)}
    try:
        info = r.metadata or {}
        for key, name in (("/Title", "title"), ("/Author", "author"), ("/Creator", "app"),
                          ("/Producer", "producer")):
            v = info.get(key)
            if v and str(v).strip():
                meta[name] = str(v).strip()
        for key, name in (("/CreationDate", "created"), ("/ModDate", "modified")):
            v = _iso(info.get(key))
            if v:
                meta[name] = v
    except Exception:
        pass
    parts, total = [], 0
    for page in r.pages[:300]:
        try:
            t = page.extract_text() or ""
        except Exception:
            t = ""
        parts.append(t)
        total += len(t)
        if total > MAX_TEXT:
            break
    text = "\n\n".join(parts).strip()[:MAX_TEXT]
    flags = []
    if len(re.sub(r"\s", "", text)) < 20 * max(1, min(len(r.pages), 3)):
        flags.append("скан без тексту")
    return {"text": text, "meta": meta, "flags": flags}


# ---------------------------------------------------------------- EML

def read_eml(path):
    with open(path, "rb") as f:
        msg = email.message_from_binary_file(f, policy=email.policy.default)
    meta = {}
    for h, name in (("subject", "title"), ("from", "from"), ("to", "to"), ("cc", "cc")):
        v = msg.get(h)
        if v:
            meta[name] = str(v)[:500]
    try:
        d = parsedate_to_datetime(msg.get("date")) if msg.get("date") else None
        if d:
            meta["created"] = _iso(d)
    except (TypeError, ValueError):
        pass
    body = ""
    part = msg.get_body(preferencelist=("plain", "html"))
    if part is not None:
        try:
            content = part.get_content()
        except Exception:
            content = decode_bytes(part.get_payload(decode=True) or b"")
        body = html_to_text(content)[0] if part.get_content_type() == "text/html" else content
    attachments = []
    for att in msg.iter_attachments():
        name = att.get_filename() or "вкладення"
        data = att.get_payload(decode=True)
        if data:
            attachments.append((name, data))
    head = "\n".join(f"{ua}: {meta[k]}" for k, ua in (("title", "Тема"), ("from", "Від"), ("to", "Кому"),
                                                     ("cc", "Копія")) if meta.get(k))
    return {"text": (head + "\n\n" + body)[:MAX_TEXT], "meta": meta, "attachments": attachments}


# ---------------------------------------------------------------- реєстр

READERS = {
    # тип: (назва читача, версія, функція, перевірка наявності)
    "text": ("text", 1, read_text, None),
    "html": ("html", 1, read_html, None),
    "rtf": ("rtf", 1, read_rtf, None),
    "docx": ("docx", 1, read_docx, None),
    "xlsx": ("xlsx", 1, read_xlsx, None),
    "pptx": ("pptx", 1, read_pptx, None),
    "odt": ("odf", 1, read_odf, None),
    "ods": ("odf", 1, read_odf, None),
    "odp": ("odf", 1, read_odf, None),
    "pdf": ("pypdf", 1, read_pdf, have_pypdf),
    "eml": ("eml", 1, read_eml, None),
}


def reader_for(sniffed: str):
    r = READERS.get(sniffed)
    if not r:
        return None
    if r[3] is not None and not r[3]():
        return None
    return r
