"""The Python side of the parse comparison (rust/crates/skrynia-parse/tests/python_reference.rs).

    python rust/tools/parse_reference.py build <folder>   # two equal archives, imported, not yet parsed
    python rust/tools/parse_reference.py parse <data>     # run the Python parse queue on one of them
    python rust/tools/parse_reference.py dump <data>      # everything parsing wrote, as JSON

`build` writes a folder of files of every kind a reader opens (photos with and without EXIF, GPS and a
clashing date in the name, PNG with transparency, an animated GIF, a broken JPEG, texts in cp1251 and
UTF-16, HTML, RTF, Word, Excel, PowerPoint and OpenDocument files, e-mails with attachments, an MP4, code,
a file nobody reads, secrets), imports it with the Python importer into `<folder>/python`, sets the user's
own date and "not sensitive" on two files, and copies that archive to `<folder>/rust`. PDF is left out: the
Rust core reads PDF with another library than pypdf, so its text layout differs (docs/rust-core.md).

Needs Pillow and the repository's `skrynia` package; nothing else is installed or downloaded.
"""

import io
import json
import os
import shutil
import sqlite3
import struct
import sys
import zipfile
from contextlib import closing
from email.message import EmailMessage
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))

from PIL import Image  # noqa: E402

from skrynia import db, importer, process  # noqa: E402
from skrynia.config import Config  # noqa: E402

DAY = 86400
T0 = 1_600_000_000  # 2020-09-13


def picture(w, h, seed=0):
    im = Image.new("RGB", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = ((x * 7 + seed * 40) % 256, (y * 5 + seed * 90) % 256, ((x * y) // 7 + seed) % 256)
    return im


def exif(date=None, camera=None, gps=None, orientation=None, subsec=None):
    ex = Image.Exif()
    if camera:
        ex[271], ex[272] = camera
    if orientation:
        ex[0x0112] = orientation
    if date:
        ex[306] = date
        sub = ex.get_ifd(0x8769)
        sub[36867] = date
        if subsec:
            sub[37521] = subsec
    if gps:
        g = ex.get_ifd(0x8825)
        g[1], g[2], g[3], g[4] = "N", (gps[0], gps[1], gps[2]), "E", (gps[3], gps[4], gps[5])
    return ex.tobytes()


def zipped(entries):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for name, text in entries.items():
            z.writestr(name, text)
    return buf.getvalue()


CORE = ('<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties '
        'xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
        'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
        'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>{title}</dc:title>'
        '<dc:creator>{author}</dc:creator><cp:lastModifiedBy>Олена</cp:lastModifiedBy>'
        '<dcterms:created xsi:type="dcterms:W3CDTF">2021-05-06T07:08:09Z</dcterms:created>'
        '<dcterms:modified xsi:type="dcterms:W3CDTF">2022-01-02T03:04:05Z</dcterms:modified></cp:coreProperties>')
APP = ('<?xml version="1.0"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
       '<Application>{app}</Application><Pages>{pages}</Pages></Properties>')
W = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
S = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
R = 'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
P = 'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"'
A = 'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"'
OFFICE = 'xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"'
TEXT = 'xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"'
TABLE = 'xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"'
META = ('xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/"')


def docx():
    body = (f'<w:document {W}><w:body><w:p><w:r><w:t>Акт виконаних робіт № АК-2024/15</w:t></w:r></w:p>'
            '<w:p><w:r><w:t xml:space="preserve">Замовник: ТОВ «Ромашка», ЄДРПОУ </w:t></w:r><w:r><w:t>12345678</w:t>'
            '</w:r><w:r><w:tab/><w:t>тел. 067 123-45-67</w:t></w:r><w:r><w:br/><w:t>Сума: 1 250,50 грн</w:t></w:r></w:p>'
            '<w:tbl><w:tr><w:tc><w:p><w:r><w:t>клітинка</w:t></w:r></w:p></w:tc></w:tr></w:tbl>'
            '<w:p/><w:p/><w:p/><w:p><w:r><w:t>Кінець.</w:t></w:r></w:p></w:body></w:document>')
    return zipped({"[Content_Types].xml": "<Types/>", "word/document.xml": body,
                   "docProps/core.xml": CORE.format(title="Акт за березень", author="Іван Петренко"),
                   "docProps/app.xml": APP.format(app="Microsoft Office Word", pages=2)})


def xlsx():
    shared = f'<sst {S}><si><t>Назва</t></si><si><t>Хліб</t></si><si><r><t>багато</t></r><r><t> частин</t></r></si></sst>'
    book = (f'<workbook {S} {R}><sheets><sheet name="Витрати" sheetId="1" r:id="rId1"/>'
            '<sheet name="Друге" sheetId="2" r:id="rId2"/></sheets></workbook>')
    s1 = (f'<worksheet {S}><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>2</v></c></row>'
          '<row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2"><v>12.5</v></c><c r="C2" t="inlineStr"><is><t>в рядку</t></is></c></row>'
          '</sheetData></worksheet>')
    s2 = f'<worksheet {S}><sheetData><row r="3"><c r="B3"><v>7</v></c></row></sheetData></worksheet>'
    return zipped({"xl/sharedStrings.xml": shared, "xl/workbook.xml": book, "xl/worksheets/sheet1.xml": s1,
                   "xl/worksheets/sheet2.xml": s2,
                   "docProps/core.xml": CORE.format(title="", author="Бухгалтер"),
                   "docProps/app.xml": APP.format(app="Microsoft Excel", pages="")})


def pptx():
    slide = (f'<p:sld {P} {A}><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Слайд {{n}}</a:t></a:r></a:p>'
             '<a:p><a:r><a:t>пункт</a:t></a:r><a:r><a:t> ще</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>')
    return zipped({"ppt/presentation.xml": f"<p:presentation {P}/>", "ppt/slides/slide2.xml": slide.replace("{n}", "два"), "ppt/slides/slide1.xml": slide.replace("{n}", "один"),
                   "ppt/slides/slide10.xml": slide.replace("{n}", "десять"),
                   "docProps/core.xml": CORE.format(title="Презентація", author="Доповідач"),
                   "docProps/app.xml": APP.format(app="Microsoft PowerPoint", pages="")})


def odt():
    content = (f'<office:document-content {OFFICE} {TEXT} {TABLE}><office:body><office:text>'
               '<text:h>Заголовок</text:h><text:p>Перший <text:span>абзац</text:span> тексту.</text:p>'
               '<table:table><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell>'
               '<table:table-cell><text:p>B</text:p></table:table-cell></table:table-row></table:table>'
               '<text:p>Пошта: olena@example.org</text:p></office:text></office:body></office:document-content>')
    meta = (f'<office:document-meta {OFFICE} {META}><office:meta><dc:title>Нотатки</dc:title>'
            '<meta:initial-creator>Олена</meta:initial-creator><dc:creator>Олена К.</dc:creator>'
            '<meta:creation-date>2019-02-03T04:05:06</meta:creation-date><meta:generator>LibreOffice/7.0</meta:generator>'
            '<meta:document-statistic meta:page-count="1"/></office:meta></office:document-meta>')
    return zipped({"mimetype": "application/vnd.oasis.opendocument.text", "content.xml": content, "meta.xml": meta})


def mp4(created, scale=600, duration=600 * 75 + 33):
    mvhd = b"\x00\x00\x00\x00" + struct.pack(">IIII", created + 2082844800, created + 2082844800, scale, duration) + b"\x00" * 80
    moov = struct.pack(">I", 8 + 8 + len(mvhd)) + b"moov" + struct.pack(">I", 8 + len(mvhd)) + b"mvhd" + mvhd
    ftyp = struct.pack(">I", 20) + b"ftypisom" + b"\x00\x00\x02\x00" + b"isom"
    return ftyp + moov + struct.pack(">I", 16) + b"mdat" + b"\x00" * 8


def letter():
    m = EmailMessage()
    m["Subject"] = "Рахунок за квітень"
    m["From"] = "Іван Петренко <ivan@example.com>"
    m["To"] = 'a@b.ua, "Smith, John" <john@x.com>'
    m["Date"] = "Tue, 05 Mar 2024 10:20:30 +0200"
    m.set_content("Добрий день.\nРахунок у вкладенні, IBAN UA21 3223 1300 0002 6007 2335 6600 1.\n")
    m.add_alternative("<p>HTML <b>версія</b></p>", subtype="html")
    m.add_attachment(picture(40, 30, 9).tobytes()[:500], maintype="application", subtype="octet-stream",
                     filename="дані.bin")
    m.add_attachment("вкладений текст з токеном token\n", filename="нотатка.txt")
    buf = io.BytesIO()
    picture(64, 48, 3).save(buf, "PNG")
    m.add_attachment(buf.getvalue(), maintype="image", subtype="png", filename="фото.png")
    return bytes(m)


def html_letter():
    m = EmailMessage()
    m["Subject"] = "лише HTML"
    m["From"] = "x@y.z"
    m["Date"] = "Wed, 06 Mar 2024 01:02:03 -0000"
    m.set_content("<div>Привіт<p>світ</p></div>", subtype="html", charset="koi8-u")
    return bytes(m)


def write_tree(src: Path):
    files = {}

    def put(rel, data, mtime):
        files[rel] = (data, mtime)

    def jpeg(im, **kw):
        buf = io.BytesIO()
        im.save(buf, "JPEG", **kw)
        return buf.getvalue()

    trip = "Відпустка 2023/DCIM"
    for i in range(3):
        put(f"{trip}/IMG_{i + 1:04d}.jpg", jpeg(picture(160, 120, i), quality=88,
            exif=exif("2023:07:1%d 10:11:12" % i, ("Canon", "Canon EOS 5D"), (50, 27, 1.5, 30, 31, 2.25), None, "042")),
            T0 + 100 * DAY + i * 3600)
    put(f"{trip}/IMG_20200101_120000.jpg", jpeg(picture(120, 160, 5), exif=exif("2021:03:04 05:06:07", ("Apple", "iPhone 12"),
        None, 6)), T0 + 3 * DAY)
    put("Відпустка 2023/plain.jpg", jpeg(picture(90, 90, 6)), T0 + 7 * DAY)
    put("Відпустка 2023/broken.jpg", b"\xff\xd8\xff\xe0" + b"\x00" * 40, T0 + 8 * DAY)
    rgba = picture(120, 80, 7).convert("RGBA")
    rgba.putalpha(Image.linear_gradient("L").resize((120, 80)))
    buf = io.BytesIO()
    rgba.save(buf, "PNG")
    put("Різне/знімок 2022-05-06 12.13.14.png", buf.getvalue(), T0 + 9 * DAY)
    frames = [picture(60, 40, 8).convert("P", palette=Image.ADAPTIVE), picture(60, 40, 9).convert("P", palette=Image.ADAPTIVE)]
    buf = io.BytesIO()
    frames[0].save(buf, "GIF", save_all=True, append_images=frames[1:])
    put("Різне/anim.gif", buf.getvalue(), T0 + 10 * DAY)
    for name, im, fmt, kw in (
            ("grey.jpg", picture(70, 50, 11).convert("L"), "JPEG", {}),
            ("cmyk.jpg", picture(70, 50, 12).convert("CMYK"), "JPEG", {}),
            ("progressive.jpg", picture(70, 50, 13), "JPEG", {"progressive": True}),
            ("p16.png", picture(70, 50, 14).convert("P", palette=Image.ADAPTIVE, colors=16), "PNG", {"bits": 4}),
            ("deep.png", Image.frombytes("I;16", (40, 30), bytes(range(256)) * 9 + bytes(96)), "PNG", {}),
            ("la.png", picture(70, 50, 16).convert("LA"), "PNG", {}),
            ("one.png", picture(70, 50, 17).convert("1"), "PNG", {}),
            ("pic.bmp", picture(70, 50, 18), "BMP", {}),
            ("pic.tiff", picture(70, 50, 19), "TIFF", {}),
            ("pic.webp", picture(70, 50, 20), "WEBP", {"lossless": True}),
            ("lossy.webp", picture(70, 50, 21), "WEBP", {"quality": 80})):
        buf = io.BytesIO()
        im.save(buf, fmt, **kw)
        put(f"Різне/види/{name}", buf.getvalue(), T0 + 12 * DAY)
    orange = io.BytesIO()
    Image.new("RGB", (300, 200), (250, 120, 10)).save(orange, "PNG")
    put("Різне/orange.png", orange.getvalue(), T0 + 11 * DAY)

    docs = "Документи"
    put(f"{docs}/лист.txt", ("Привіт! Мій номер 067 123-45-67, пошта Ivan@Example.COM, logo@2x.png.\n"
                             "Авто АА1234ВВ, договір № АБ-12345/7 від 03.04.2021.\n").encode("cp1251"), T0 + 20 * DAY)
    put(f"{docs}/utf16.txt", "﻿Юнікод у UTF-16\r\nрядок 2".encode("utf-16-le"), T0 + 21 * DAY)
    put(f"{docs}/паролі.txt", b"wifi\npassword: hunter2222\n", T0 + 22 * DAY)
    put(f"{docs}/api.txt", b"Here the api key goes: see docs\n", T0 + 23 * DAY)
    put(f"{docs}/page.html", ('<html><head><meta charset="windows-1251"><title>Звіт &amp; план</title><style>p{}</style>'
                              '</head><body><h1>Заголовок</h1><p>Абзац&nbsp;один &copy; 2024<br>далі</p><table><tr><td>A<td>B'
                              '</table><p>Дзвоніть +380 50 111 22 33</p></body></html>').encode("cp1251"), T0 + 24 * DAY)
    put(f"{docs}/doc.rtf", rb"{\rtf1\ansi\ansicpg1251{\fonttbl{\f0 Arial;}}{\info{\title T}}\f0 \'cf\'f0\'e8\'e2\'b3\'f2 \u1111? world\par next\par}",
        T0 + 25 * DAY)
    put(f"{docs}/акт.docx", docx(), T0 + 26 * DAY)
    put(f"{docs}/витрати.xlsx", xlsx(), T0 + 27 * DAY)
    put(f"{docs}/слайди.pptx", pptx(), T0 + 28 * DAY)
    put(f"{docs}/нотатки.odt", odt(), T0 + 29 * DAY)
    put(f"{docs}/settings.json", b'{"phone": "067 123 45 67", "mail": "a@b.com"}', T0 + 30 * DAY)
    put(f"{docs}/дані.xyz", b"\x00\x01binary", T0 + 31 * DAY)
    put("Пошта/рахунок.eml", letter(), T0 + 40 * DAY)
    put("Пошта/html.eml", html_letter(), T0 + 41 * DAY)
    put("Відео/VID_20190405_101112.mp4", mp4(1_554_000_000), T0 + 50 * DAY)
    put("Відео/clip.mov", mp4(1_000_000_000).replace(b"isom", b"qt  ", 1), T0 + 51 * DAY)
    # a folder copied in one go: the file times say nothing
    for i in range(11):
        put(f"Копія/note {i + 1}.txt", f"нотатка {i + 1}\n".encode(), T0 + 60 * DAY + i)
    # a project folder: kept whole, gets the project label
    put("Код/proj/.git/HEAD", b"ref: refs/heads/main\n", T0 + 70 * DAY)
    put("Код/proj/README.txt", b"Project readme\n", T0 + 70 * DAY)
    put("Код/proj/main.py", b"print('hi')\n", T0 + 70 * DAY)

    for rel, (data, mtime) in files.items():
        p = src / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
        os.utime(p, (mtime, mtime))


def build(folder):
    folder = Path(folder)
    src = folder / "Архів"
    write_tree(src)
    py = folder / "python"
    cfg = Config(py)
    cfg.previews.mkdir(parents=True, exist_ok=True)
    with closing(db.open_db(cfg)) as con:
        importer.import_folder(con, cfg, str(src), lambda *_: None)
        con.row_factory = sqlite3.Row
        # the user's own date and "not sensitive" decision, which parsing must keep
        for rel, key, value in (("plain.jpg", "date_user", "2018-08-08T08:08:08"), ("паролі.txt", "sensitive_user", False)):
            fid = con.execute("SELECT file_id FROM origins WHERE rel LIKE ?", (f"%/{rel}",)).fetchone()[0]
            extra = json.loads(con.execute("SELECT extra FROM files WHERE id=?", (fid,)).fetchone()[0] or "{}")
            extra[key] = value
            con.execute("UPDATE files SET extra=? WHERE id=?", (db.dumps(extra), fid))
        con.commit()
    rust = folder / "rust"
    shutil.copytree(py, rust)
    with closing(sqlite3.connect(rust / "skrynia.sqlite")) as con:
        con.execute("UPDATE volumes SET path=? WHERE path=?", (str((rust / "Оригінали").resolve()),
                                                               str(cfg.default_volume.resolve())))
        con.commit()
    return {"python": str(py), "rust": str(rust)}


def parse(data):
    cfg = Config(Path(data))
    with closing(db.open_db(cfg)) as con:
        done = process.run_queue(con, cfg, progress=lambda *_: None, kinds=("parse",))
    return done


def srt(rows):
    return sorted(rows, key=lambda r: json.dumps(r, ensure_ascii=False, sort_keys=True))


def dump(data):
    data = Path(data)
    con = sqlite3.connect(data / "skrynia.sqlite")
    con.row_factory = sqlite3.Row
    out = {}
    out["files"] = [
        {**{k: r[k] for k in ("id", "kind", "sniffed", "taken_at", "date_source", "parse_state", "reader",
                              "reader_version", "sensitive", "width", "height", "pixel_hash", "dhash")},
         "extra": json.loads(r["extra"] or "{}"),
         "preview": (data / "кеш" / "прев'ю" / r["id"][:2] / f"{r['id']}.jpg").exists()}
        for r in con.execute("SELECT * FROM files ORDER BY id")]
    out["origins"] = [dict(r) for r in con.execute(
        "SELECT file_id, rel, path LIKE '%#%' AS inner, mtime, parent_file_id FROM origins ORDER BY file_id, rel")]
    out["labels"] = srt(
        [r["role"], r["parent"] or "", r["name"], r["level"], r["service"], r["sensitive"], json.loads(r["properties"] or "{}")]
        for r in con.execute("""SELECT l.role, p.name AS parent, l.name, l.level, l.service, l.sensitive, l.properties
                                FROM labels l LEFT JOIN labels p ON p.id=l.context_parent"""))
    names_by_id = dict(con.execute("SELECT id, name FROM labels").fetchall())

    def props(text):
        v = json.loads(text) if text else None
        if isinstance(v, dict) and "мітка" in v:
            v["мітка"] = names_by_id.get(v["мітка"], v["мітка"])  # label ids are random; compare by name
        return v
    out["memberships"] = srt(
        [r["file_id"], r["parent"] or "", r["name"], r["source"], r["provenance"], r["model"], round(r["value"], 9),
         round(r["confidence"], 9), props(r["properties"]), r["confirmations"], r["solid"]]
        for r in con.execute("""SELECT fl.file_id, p.name AS parent, l.name, fl.source, fl.provenance, fl.model, fl.value,
                                fl.confidence, fl.properties, fl.confirmations, fl.solid
                                FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                LEFT JOIN labels p ON p.id=l.context_parent"""))
    out["results"] = [[r["file_id"], r["step"], r["model"], r["version"], r["status"], json.loads(r["data"])]
                      for r in con.execute("SELECT * FROM results ORDER BY file_id, step, model")]
    out["search"] = [dict(r) for r in con.execute("SELECT file_id, name, path, body, labels FROM search ORDER BY file_id")]
    out["search"] = [{**s, "labels": sorted(s["labels"].split(" "))} for s in out["search"]]
    out["tasks"] = [list(r) for r in con.execute(
        "SELECT kind, file_id, state, attempts, error IS NOT NULL FROM tasks ORDER BY kind, file_id")]
    con.close()
    return out


COMMANDS = {"build": build, "parse": parse, "dump": dump}

if __name__ == "__main__":
    print(json.dumps(COMMANDS[sys.argv[1]](*sys.argv[2:]), ensure_ascii=False, default=str))
