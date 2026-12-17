"""Тестова «папка-звалка»: фото з EXIF, серії, копії, документи всіх форматів ядра, непідтримувані файли.

    python tests/make_fixture.py /tmp/звалка
Потрібні Pillow, python-docx, openpyxl, odfpy, reportlab (лише для створення тестових файлів).
"""

import io
import os
import random
import shutil
import struct
import sys
import zipfile
from datetime import datetime, timedelta
from email.message import EmailMessage
from pathlib import Path

from PIL import Image, ImageDraw


def exif_bytes(dt=None, camera=None, gps=None):
    ex = Image.Exif()
    if camera:
        ex[271], ex[272] = camera.split(" ", 1)
    if dt:
        ex[306] = dt.strftime("%Y:%m:%d %H:%M:%S")
        ex.get_ifd(0x8769)[36867] = dt.strftime("%Y:%m:%d %H:%M:%S")
    if gps:
        def dms(x):
            x = abs(x)
            d = int(x); m = int((x - d) * 60); s = round(((x - d) * 60 - m) * 60, 2)
            return (d, m, s)
        g = ex.get_ifd(0x8825)
        g[1], g[2], g[3], g[4] = "N", dms(gps[0]), "E", dms(gps[1])
    return ex.tobytes()


def photo(path, seed, dt=None, camera=None, gps=None, size=(800, 600), base=None):
    rnd = random.Random(seed)
    img = base.copy() if base else Image.new("RGB", size, tuple(rnd.randrange(256) for _ in range(3)))
    d = ImageDraw.Draw(img)
    for _ in range(12):
        x, y = rnd.randrange(size[0]), rnd.randrange(size[1])
        d.ellipse([x, y, x + rnd.randrange(30, 200), y + rnd.randrange(30, 200)],
                  fill=tuple(rnd.randrange(256) for _ in range(3)))
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path, "JPEG", quality=90, exif=exif_bytes(dt, camera, gps))
    return img


def mp4(path, created: datetime, seconds=12.0):
    secs = int((created - datetime(1904, 1, 1)).total_seconds())
    mvhd_body = bytes([0, 0, 0, 0]) + struct.pack(">IIII", secs, secs, 1000, int(seconds * 1000)) + b"\0" * 80
    mvhd = struct.pack(">I4s", 8 + len(mvhd_body), b"mvhd") + mvhd_body
    moov = struct.pack(">I4s", 8 + len(mvhd), b"moov") + mvhd
    ftyp = struct.pack(">I4s", 20, b"ftyp") + b"isom" + b"\0\0\0\1" + b"isom"
    mdat = struct.pack(">I4s", 8 + 1000, b"mdat") + os.urandom(1000)
    path.write_bytes(ftyp + mdat + moov)


def main(root):
    root = Path(root)
    if root.exists():
        shutil.rmtree(root)
    kh = (49.9935, 36.2304)
    wed = root / "Весілля Тані 2019"
    t0 = datetime(2019, 8, 10, 14, 0)
    imgs = []
    for i in range(6):
        imgs.append(photo(wed / f"IMG_{2034 + i}.jpg", i, t0 + timedelta(minutes=17 * i), "Canon EOS 600D", kh))
    shutil.copy2(wed / "IMG_2036.jpg", wed / "IMG_2036 (1).jpg")                       # точна копія
    small = imgs[1].resize((400, 300))
    (root / "WhatsApp Images").mkdir(parents=True)
    small.save(root / "WhatsApp Images" / "IMG-20190811-WA0001.jpg", "JPEG", quality=45)  # стиснута копія
    # та сама картинка PNG з різними метаданими
    (root / "малюнки").mkdir()
    pic = Image.new("RGB", (300, 300), (20, 160, 40))
    ImageDraw.Draw(pic).rectangle([50, 50, 250, 250], fill=(240, 240, 240))
    from PIL import PngImagePlugin
    meta = PngImagePlugin.PngInfo(); meta.add_text("Author", "Leus")
    pic.save(root / "малюнки" / "логотип.png")
    pic.save(root / "малюнки" / "логотип_з_автором.png", pnginfo=meta)

    # поїздка: дві камери впереміш, інший GPS
    trip = root / "звалка" / "з флешки"
    t1 = datetime(2021, 7, 3, 9, 0)
    for i in range(5):
        photo(trip / f"DSC0{100 + i}.JPG", 100 + i, t1 + timedelta(minutes=25 * i), "Sony ILCE-6000", (48.36, 24.4))
        photo(trip / f"IMG_{20210703 if False else 500 + i}.jpg", 200 + i, t1 + timedelta(minutes=25 * i + 7),
              "Xiaomi Redmi Note 8", (48.361, 24.41))
    # конфлікт дат: EXIF 2018, у назві 2020
    photo(root / "звалка" / "IMG_20200101_120000.jpg", 300, datetime(2018, 5, 5, 10, 0))
    # скріни в різні дні — не подія
    for i, d in enumerate(["2023-03-01-10-00-00", "2023-04-15-18-30-00", "2023-06-20-09-10-00"]):
        img = Image.new("RGB", (360, 640), (250, 250, 250)); ImageDraw.Draw(img).text((10, 10), d, fill=(0, 0, 0))
        img.save(root / "звалка" / f"Screenshot_{d}.png")
    # серія слайдів без дат (дата зміни = дата копіювання)
    slides = root / "звалка" / "різне"
    slides.mkdir(parents=True)
    for i in range(1, 8):
        img = Image.new("RGB", (640, 480), (120 + i * 10, 60, 30)); ImageDraw.Draw(img).text((20, 20), f"Slide {i}")
        img.save(slides / f"Slide_{i}.png")
    for i in range(5):
        img = Image.new("RGB", (200, 200), (i * 40, 200, 255 - i * 40))
        img.save(slides / f"картинка {i * 7 + 3}.png")

    # документи
    docs = root / "документи"
    docs.mkdir()
    import docx
    d = docx.Document()
    d.core_properties.author = "Олена Леус"
    d.core_properties.title = "Договір оренди"
    d.core_properties.created = datetime(2024, 2, 1, 10, 0)
    d.add_paragraph("Договір оренди квартири № 15/2024 у Харкові.")
    d.add_paragraph("Орендодавець: тел. +38 (050) 123-45-67, e-mail olena@example.com")
    d.add_paragraph("IBAN UA21 3223 1300 0002 6007 2335 6600 1. Сума 12 500,00 грн щомісяця.")
    d.save(docs / "Договір оренди.docx")
    import openpyxl
    wb = openpyxl.Workbook(); ws = wb.active; ws.title = "Витрати"
    ws.append(["Дата", "Що", "Сума"]); ws.append(["01.02.2024", "Оренда", 12500]); ws.append(["05.02.2024", "Світло", 830.5])
    wb.properties.creator = "Олена Леус"
    wb.save(docs / "витрати 2024.xlsx")
    from odf.opendocument import OpenDocumentText
    from odf.text import P
    odt = OpenDocumentText(); odt.text.addElement(P(text="Протокол зборів ОСББ. Авто АА1234ВС на стоянці."))
    odt.save(str(docs / "протокол.odt"))
    from reportlab.pdfbase import pdfmetrics
    from reportlab.pdfbase.ttfonts import TTFont
    from reportlab.pdfgen import canvas
    font = "Helvetica"
    for cand in ["/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"]:
        if os.path.exists(cand):
            pdfmetrics.registerFont(TTFont("DejaVu", cand)); font = "DejaVu"
    c = canvas.Canvas(str(docs / "поліс.pdf")); c.setTitle("Поліс ОСЦПВ"); c.setAuthor("Страхова")
    c.setFont(font, 12); c.drawString(50, 800, "Поліс № 2024-555777 на авто AA1234BC. Тел. 0501234567")
    c.drawString(50, 780, "Дійсний з 01.03.2024 до 28.02.2025. Страхова сума 160 000,00 грн."); c.save()
    c = canvas.Canvas(str(docs / "скан.pdf")); c.drawImage(
        __import__("reportlab.lib.utils", fromlist=["ImageReader"]).ImageReader(imgs[0]), 50, 400, 300, 225); c.save()
    (docs / "нотатка.txt").write_bytes("Записка: зателефонувати 067 765 43 21 щодо ремонту.".encode("cp1251"))
    (docs / "доступи.txt").write_text("GitHub: ghp_" + "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8" + "\nпошта ок",
                                      encoding="utf-8")
    (docs / "нагадування.txt").write_text("Не забути змінити пароль від роутера", encoding="utf-8")
    (docs / "план.md").write_text("# План\n\n- купити шкіру\n- лекала для сумки byLEUS\n", encoding="utf-8")
    (docs / "сторінка.html").write_text("<html><head><meta charset='utf-8'><title>Рецепт</title><style>x{}</style></head>"
                                       "<body><h1>Борщ</h1><p>Буряк, капуста.</p><script>var a=1</script></body></html>",
                                       encoding="utf-8")
    (docs / "клієнти.csv").write_text("ім'я;телефон\nПетро;+380671112233\n", encoding="utf-8")
    (docs / "лист.rtf").write_text(r"{\rtf1\ansi\ansicpg1251{\fonttbl{\f0 Arial;}}\f0 \'cf\'f0\'e8\'e2\'b3\'f2 "
                                   r"\u1089?\u1074?\u1110?\u1090?!\par Second line\par}", encoding="latin-1")
    msg = EmailMessage(); msg["Subject"] = "Рахунок за березень"; msg["From"] = "bank@example.com"
    msg["To"] = "me@example.com"; msg["Date"] = "Fri, 15 Mar 2024 10:00:00 +0200"
    msg.set_content("Добрий день! Рахунок у вкладенні. Сума 1 200,00 грн.")
    buf = io.BytesIO(); small.save(buf, "JPEG"); msg.add_attachment(buf.getvalue(), maintype="image",
                                                                    subtype="jpeg", filename="фото_рахунку.jpg")
    (docs / "рахунок.eml").write_bytes(bytes(msg))

    # непідтримувані формати
    other = root / "інше"
    other.mkdir()
    mp4(other / "VID_20210703_101500.mp4", datetime(2021, 7, 3, 7, 15))
    mp4(other / "відео з телефона.mp4", datetime(2022, 12, 31, 20, 0))
    (other / "макет.psd").write_bytes(b"8BPS" + os.urandom(200))
    (other / "лекало сумки.cdr").write_bytes(b"RIFF\0\0\0\0CDR9" + os.urandom(200))
    (other / "IMG_7001.heic").write_bytes(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic" + os.urandom(300))
    with zipfile.ZipFile(other / "архів.zip", "w") as z:
        z.writestr("a.txt", "привіт")
    (other / "невідоме.bin").write_bytes(bytes(range(256)) * 4)

    # аватарки: серія назв, але кожна свого року (дата зміни) — не подія
    av = root / "аватарки"
    av.mkdir()
    for i in range(1, 6):
        photo(av / f"Аватар 000{i}.jpg", 700 + i, size=(256, 256))
        ts = datetime(2010 + 3 * i, 5, 1, 12, 0).timestamp()
        os.utime(av / f"Аватар 000{i}.jpg", (ts, ts))
    # фотосесія: 3 сумки по 6 кадрів, хвилина між кадрами, 15 хв між сумками → під-події
    shoot = root / "фотосесія"
    t2 = datetime(2022, 6, 8, 12, 0)
    for bag in range(3):
        for k in range(6):
            photo(shoot / f"Group_{bag * 6 + k + 1}.jpg", 400 + bag * 10 + k,
                  t2 + timedelta(minutes=bag * 20 + k), "Nikon D750")
    # чорна сумка з помаранчевим акцентом (≈ 8% кадру)
    acc = Image.new("RGB", (400, 400), (15, 15, 15))
    ImageDraw.Draw(acc).rectangle([150, 150, 265, 265], fill=(245, 150, 20))
    acc.save(root / "малюнки" / "сумка з акцентом.png")

    # «дата копіювання»: усі файли в «звалка/різне» змінені в одну мить
    stamp = datetime(2025, 1, 20, 18, 0).timestamp()
    for p in slides.iterdir():
        os.utime(p, (stamp, stamp + random.random() * 30))
    print(f"Готово: {sum(1 for _ in root.rglob('*') if _.is_file())} файлів у {root}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "/tmp/звалка")
