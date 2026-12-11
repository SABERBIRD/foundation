"""Перевірка ядра на тестовій звалці: python -m unittest tests.test_core
(потрібні пакети для make_fixture: Pillow, python-docx, openpyxl, odfpy, reportlab, pypdf)."""

import json
import tempfile
import unittest
from pathlib import Path

from skrynia import config, db, dups, importer, names, process
from tests import legacy_event_fixture
from tests.make_fixture import main as make_fixture


class Core(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = Path(tempfile.mkdtemp())
        make_fixture(cls.tmp / "звалка")
        cls.cfg = config.load(str(cls.tmp / "дані"))
        cls.con = db.open_db(cls.cfg)
        cls.stats = importer.import_folder(cls.con, cls.cfg, str(cls.tmp / "звалка"), lambda *_: None)
        process.run_queue(cls.con, cls.cfg, lambda *_: None)
        dups.refresh(cls.con)
        legacy_event_fixture.regroup(cls.con)

    def q(self, sql, *a):
        return self.con.execute(sql, a).fetchall()

    def file_by(self, part):
        return self.q("SELECT f.* FROM files f JOIN origins o ON o.file_id=f.id WHERE o.rel LIKE ?", f"%{part}%")[0]

    def labels_of(self, fid, facet):
        return {r[0] for r in self.q("""SELECT l.name FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                       JOIN legacy_labels p ON p.id=l.parent_id WHERE fl.file_id=? AND p.name=?""", fid, facet)}

    def test_exact_copy_stored_once(self):
        self.assertEqual(self.stats["copies"], 1)
        f = self.file_by("IMG_2036 (1)")
        self.assertEqual(len(self.q("SELECT 1 FROM origins WHERE file_id=?", f["id"])), 2)

    def test_originals_by_date(self):
        f = self.file_by("IMG_2034")
        rel = self.q("SELECT rel_path FROM locations WHERE file_id=?", f["id"])[0][0]
        self.assertTrue(rel.startswith("2019/08/2019-08-10_140000_"))

    def test_events(self):
        ev = {r["name"]: json.loads(r["extra"])["size"] for r in self.q("SELECT * FROM legacy_labels WHERE type='event'")}
        self.assertEqual(ev.get("Весілля Тані 2019 · 10 серпня 2019"), 8)  # Includes the smaller WhatsApp version.
        self.assertEqual(ev.get("з флешки · 3 липня 2021"), 11)      # дві камери + відео
        self.assertIn("Slide_…", ev)                                  # серія без надійних дат
        self.assertFalse(any("Screenshot" in n for n in ev))

    def test_series_across_years_is_not_event(self):
        f = self.file_by("Аватар 0001")
        self.assertFalse(self.q("""SELECT 1 FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                   WHERE fl.file_id=? AND l.type='event'""", f["id"]))
        self.assertIn("Аватар #", self.labels_of(f["id"], "Серія назви"))

    def test_sub_events(self):
        ev = self.q("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=0 AND name LIKE 'фотосесія%'")
        self.assertEqual(len(ev), 1)
        kids = self.q("SELECT id, extra FROM legacy_labels WHERE type='event' AND parent_id=?", ev[0][0])
        self.assertEqual(sorted(json.loads(k[1])["size"] for k in kids), [6, 6, 6])

    def test_zz_sub_event_named_by_label(self):
        """Твоя мітка на одній частині фотосесії → частина називається нею; інші фото з цією
        міткою (поза зйомкою) у під-подію не потрапляють."""
        ev = self.q("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=0 AND name LIKE 'фотосесія%'")[0][0]
        kid = self.q("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=? ORDER BY json_extract(extra,'$.start')", ev)[0][0]
        part = [r[0] for r in self.q("SELECT file_id FROM legacy_file_labels WHERE label_id=?", kid)]
        outside = self.file_by("IMG_2035")["id"]
        tag = db.label_id(self.con, "tag", "Сумка Вуді")
        for fid in part + [outside]:
            db.assign(self.con, fid, tag, "user", confidence=0.9)
        legacy_event_fixture.regroup(self.con)
        self.assertEqual(self.q("SELECT name FROM legacy_labels WHERE id=?", kid)[0][0], "Сумка Вуді")
        self.assertEqual(sorted(r[0] for r in self.q("SELECT file_id FROM legacy_file_labels WHERE label_id=?", kid)), sorted(part))

    def test_accent_color(self):
        f = self.file_by("сумка з акцентом")
        self.assertIn("помаранчевий", self.labels_of(f["id"], "Колір"))

    def test_dups(self):
        # Copies and versions remain available for review.
        groups = self.q("SELECT id FROM legacy_labels WHERE type='similar'")
        self.assertEqual(len(groups), 2)
        wa = self.file_by("WA0001")
        self.assertIsNone(wa["trashed_at"])
        self.assertNotIn("dedupe", json.loads(wa["extra"]))
        self.assertFalse(self.file_by("IMG_2035")["trashed_at"])
        self.assertFalse(self.file_by("фото_рахунку")["trashed_at"])       # вкладення листа не чіпається
        # Similarity alone cannot transfer folder evidence.
        self.assertNotIn("WhatsApp Images", self.labels_of(self.file_by("IMG_2035")["id"], "Папка"))

    def test_documents(self):
        pol = self.file_by("поліс.pdf")
        self.assertIn("AA1234BC", self.labels_of(pol["id"], "Номер авто"))
        odt = self.file_by("протокол.odt")
        self.assertIn("AA1234BC", self.labels_of(odt["id"], "Номер авто"))   # кирилиця → латиниця
        docx = self.file_by("Договір оренди")
        self.assertIn("+380501234567", self.labels_of(docx["id"], "Телефон"))
        self.assertEqual(docx["taken_at"][:10], "2024-02-01")
        rtf = db.get_result(self.con, self.file_by("лист.rtf")["id"], "text")
        self.assertIn("Привіт світ", rtf["text"])
        att = self.file_by("#фото_рахунку.jpg")
        self.assertEqual(att["kind"], "image")

    def test_unparsed_and_uncertain(self):
        for part in ("макет.psd", "лекало сумки.cdr", "IMG_7001.heic", "невідоме.bin"):
            f = self.file_by(part)
            self.assertEqual(f["parse_state"], "no_reader")
            self.assertIn("лекало" if "лекало" in part else part.split(".")[0].split(" ")[0],
                          self.q("SELECT name FROM search WHERE file_id=?", f["id"])[0][0])
        vid = self.file_by("VID_20210703")
        self.assertEqual(vid["date_source"], "video")
        unsure = self.file_by("IMG_20200101_120000")
        self.assertTrue(self.q("""SELECT 1 FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                  WHERE fl.file_id=? AND l.name=?""", unsure["id"], db.UNCERTAIN))

    def test_zz_user_date(self):
        """Дати в EXIF і в назві різні — береш ту, що з назви; сумнів зникає, дата — «твоя»."""
        from skrynia import web
        f = self.file_by("IMG_20200101_120000")
        web.App(self.cfg).set_date(self.con, {"f": [f["id"]], "use": ["filename"]})
        process.parse_file(self.con, self.cfg, f["id"])
        f = self.q("SELECT * FROM files WHERE id=?", f["id"])[0]
        self.assertEqual((f["taken_at"][:10], f["date_source"]), ("2020-01-01", "user"))
        self.assertFalse(self.q("""SELECT 1 FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                   WHERE fl.file_id=? AND l.name=?""", f["id"], db.UNCERTAIN))

    def test_zz_drop_label(self):
        """× на мітці: з цього файлу прибрано, система більше її сюди не ставить; «Повернути» — як було."""
        from skrynia import web
        app = web.App(self.cfg)
        f = self.file_by("IMG_2036.jpg")["id"]
        ev = self.q("""SELECT fl.label_id FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                       WHERE fl.file_id=? AND l.type='event' AND l.parent_id=0 AND fl.sign=1""", f)[0][0]
        lid, was = app.drop(self.con, {"f": [f], "label_id": [str(ev)]})
        self.assertEqual((lid, was), (ev, 0))
        legacy_event_fixture.regroup(self.con)
        in_event = lambda: bool(self.q("SELECT 1 FROM legacy_file_labels WHERE file_id=? AND label_id=? AND sign=1", f, ev))  # noqa: E731
        self.assertFalse(in_event())
        app.undrop(self.con, {"f": [f], "label_id": [str(ev)], "was": ["0"]})
        legacy_event_fixture.regroup(self.con)
        self.assertTrue(in_event())

    def test_secrets(self):
        f = self.file_by("доступи.txt")
        self.assertEqual(f["sensitive"], 1)
        weak = self.file_by("нагадування.txt")
        self.assertEqual(weak["sensitive"], 1)                    # «схоже» — теж чутливе, але з «?»
        self.assertTrue(self.q("""SELECT 1 FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                  WHERE fl.file_id=? AND l.name=? AND fl.model='secrets'""", weak["id"], db.UNCERTAIN))
        self.assertEqual(self.file_by("Договір оренди")["sensitive"], 0)

    def test_names(self):
        self.assertEqual(names.series("IMG_2034"), ("IMG_#", 2034))
        self.assertEqual(names.series("картинка 10"), ("картинка #", 10))
        self.assertIsNone(names.series("витрати 2024"))
        self.assertIsNone(names.series("IMG_20240715_143022"))
        self.assertEqual(names.parse_filename_date("Screenshot_2023-04-15-18-30-00")[0].hour, 18)



class Rotated(unittest.TestCase):
    """Ті самі пікселі, але інший EXIF-поворот — не копія, а версія (повернута)."""

    def test_rotated_is_version_not_copy(self):
        from PIL import Image
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка"
        src.mkdir()
        img = Image.new("RGB", (64, 40))
        for x in range(64):
            for y in range(40):
                img.putpixel((x, y), ((x * 4) % 256, (y * 6) % 256, (x * y) % 256))
        img.save(src / "IMG_09.jpg", quality=95)
        img.save(src / "Copy_09.jpg", quality=95, comment=b"other bytes")
        ex = Image.Exif()
        ex[0x0112] = 6                                   # повернути на 90°
        img.save(src / "Dragon_121.jpg", quality=95, exif=ex)
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(src), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        dups.refresh(con)
        def group(name, type_):
            return {r[0] for r in con.execute("""SELECT o.rel FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                       JOIN origins o ON o.file_id=fl.file_id WHERE l.type=? AND fl.file_id IN
                       (SELECT file_id FROM legacy_file_labels WHERE label_id=fl.label_id)""", (type_,))}
        group_ = {c.rsplit("/", 1)[-1] for c in group(None, "similar")}
        self.assertEqual(group_, {"IMG_09.jpg", "Copy_09.jpg", "Dragon_121.jpg"})    # один список
        trashed = {r[0].rsplit("/", 1)[-1] for r in con.execute(
            "SELECT o.rel FROM files f JOIN origins o ON o.file_id=f.id WHERE f.trashed_at IS NOT NULL")}
        self.assertFalse(trashed)
        self.assertNotIn("Dragon_121.jpg", trashed)



class NeighbourFrames(unittest.TestCase):
    """DSC_0277 і DSC_0278 (кадри з різницею в секунду) — не версії одне одного;
    обрізана копія DSC_0277 (той самий час з EXIF) — версія свого оригіналу."""

    def test_frames_vs_versions(self):
        from PIL import Image
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка"
        (src / "Originals").mkdir(parents=True)

        def scene(shift):
            img = Image.new("RGB", (300, 200))
            for x in range(300):
                for y in range(200):
                    img.putpixel((x, y), (((x + shift) // 20 * 40) % 256, (y // 25 * 50) % 256, 90))
            return img

        def save(img, path, sec):
            ex = Image.Exif()
            ex[0x010F], ex[0x0110] = "NIKON CORPORATION", "NIKON D7200"
            ex.get_ifd(0x8769)[36867] = f"2020:08:10 17:11:{sec:02d}"
            img.save(path, quality=92, exif=ex)

        for name, shift, sec in (("DSC_0277", 0, 8), ("DSC_0278", 1, 9)):
            img = scene(shift)
            save(img, src / "Originals" / f"{name}.JPG", sec)
            save(img.crop((15, 10, 280, 187)), src / f"{name}.JPG", sec)     # обрізана для показу
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(src), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        dups.refresh(con)
        groups = {}
        for lid, rel in con.execute("""SELECT fl.label_id, o.rel FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
                                       JOIN origins o ON o.file_id=fl.file_id WHERE l.type='similar'"""):
            groups.setdefault(lid, set()).add(rel.split("/", 1)[1])
        self.assertEqual(sorted(map(sorted, groups.values())),
                         [["DSC_0277.JPG", "Originals/DSC_0277.JPG"], ["DSC_0278.JPG", "Originals/DSC_0278.JPG"]])
        # Cropped and full-size versions both stay active.
        left = {r[0].split("/", 1)[1] for r in con.execute(
            "SELECT o.rel FROM files f JOIN origins o ON o.file_id=f.id WHERE f.trashed_at IS NULL")}
        self.assertEqual(left, set.union(*groups.values()))



class BurstOfFour(unittest.TestCase):
    """Four related frames remain active until a specific file is chosen for trash."""

    def setUp(self):
        import os
        os.environ["SKRYNIA_FAKE_CLIP"] = "1"

    def tearDown(self):
        import os
        os.environ.pop("SKRYNIA_FAKE_CLIP", None)

    def test_four_in_one_list(self):
        from PIL import Image
        from skrynia import clip
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка"
        (src / "Originals").mkdir(parents=True)

        def scene(shift):
            img = Image.new("RGB", (300, 200))
            for x in range(300):
                for y in range(200):
                    img.putpixel((x, y), (((x + shift) // 20 * 40) % 256, (y // 25 * 50) % 256, 90))
            return img

        def save(img, path, sec):
            ex = Image.Exif()
            ex[0x010F], ex[0x0110] = "NIKON CORPORATION", "NIKON D7200"
            ex.get_ifd(0x8769)[36867] = f"2020:08:10 17:11:{sec:02d}"
            img.save(path, quality=92, exif=ex)

        for name, shift, sec in (("DSC_0277", 0, 8), ("DSC_0278", 1, 9)):
            img = scene(shift)
            save(img, src / "Originals" / f"{name}.JPG", sec)
            save(img.crop((15, 10, 280, 187)), src / f"{name}.JPG", sec)
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(src), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        self.assertTrue(clip.vectors(con))
        dups.refresh(con)
        rel = lambda fid: con.execute("SELECT rel FROM origins WHERE file_id=?", (fid,)).fetchone()[0].split("/", 1)[1]  # noqa: E731
        groups = con.execute("SELECT id FROM legacy_labels WHERE type='similar'").fetchall()
        self.assertEqual(len(groups), 1)
        g = groups[0][0]
        self.assertEqual(con.execute("SELECT COUNT(*) FROM legacy_file_labels WHERE label_id=?", (g,)).fetchone()[0], 4)
        left = sorted(rel(r[0]) for r in con.execute("SELECT id FROM files WHERE trashed_at IS NULL"))
        self.assertEqual(len(left), 4)
        asked = {r[0] for r in con.execute("SELECT file_id FROM legacy_file_labels WHERE model='dups'")}
        self.assertEqual(sorted(rel(x) for x in asked), left)
        from skrynia.web import App
        app = App(cfg)
        review = app.service(con, {}, db.UNCERTAIN)
        self.assertIn("У кошик лише цей кадр", review)
        self.assertNotIn("/keep_one", review)
        target = sorted(asked)[0]
        app.trash(con, {"f": [target]})
        dups.refresh(con)
        self.assertEqual([r[0] for r in con.execute("SELECT id FROM files WHERE trashed_at IS NOT NULL")], [target])
        app.trash(con, {"f": [target]}, restore=True)
        dups.refresh(con)
        dups.keep_all(con, g)
        dups.refresh(con)
        self.assertFalse(con.execute("SELECT 1 FROM files WHERE trashed_at IS NOT NULL").fetchone())
        self.assertFalse(con.execute("SELECT 1 FROM legacy_file_labels WHERE model='dups'").fetchone())

        # Model pre-upgrade automatic and user-directed trash records in the same group.
        explicit = sorted(asked)[1]
        for fid, reason in ((target, "менший кадр (265×177)"), (explicit, "ти обрав інший кадр")):
            con.execute("UPDATE files SET trashed_at=?,extra=json_set(extra,'$.dedupe',json(?)) WHERE id=?",
                        (db.now(), db.dumps({"чому": reason}), fid))
        con.commit()
        historical = app.trash_page(con, {"source": ["auto"]})
        self.assertIn(f'href="/file/{target}"', historical)
        self.assertNotIn(f'href="/file/{explicit}"', historical)
        app.trash(con, {"f": [target]}, restore=True)
        dups.refresh(con)
        self.assertEqual([r[0] for r in con.execute("SELECT id FROM files WHERE trashed_at IS NOT NULL")], [explicit])



class OneShootManyProducts(unittest.TestCase):
    """Випадок користувача: одна зйомка, кожен виріб — 2 кадри (спереду й ззаду), між виробами пауза,
    кожен виріб — своя папка. Має бути ОДНА подія з під-подією на кожен виріб, а не 4 події по 2 кадри."""

    def test_products_become_sub_events(self):
        import os
        import random
        from datetime import datetime as dt
        from PIL import Image, ImageDraw
        tmp = Path(tempfile.mkdtemp())
        shoot = tmp / "звалка" / "Фотосесія 2022"
        t0 = dt(2022, 8, 2, 12, 0).timestamp()
        rnd = random.Random(5)
        for k, prod in enumerate(("Окуляри чорні", "Окуляри зелені", "Чохол", "Сумка")):
            d = shoot / prod
            d.mkdir(parents=True)
            for j in range(2):
                img = Image.new("RGB", (320, 240), (rnd.randrange(256), rnd.randrange(256), rnd.randrange(256)))
                dr = ImageDraw.Draw(img)
                for _ in range(12):
                    x, y = rnd.randrange(320), rnd.randrange(240)
                    dr.ellipse((x, y, x + 40, y + 30), fill=(rnd.randrange(256), rnd.randrange(256), rnd.randrange(256)))
                p = d / f"Slide_{j + 1}.jpg"
                img.save(p)
                ts = t0 + k * 600 + j * 60                   # вироби — через 10 хв, кадри — через хвилину
                os.utime(p, (ts, ts))
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(tmp / "звалка"), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        dups.refresh(con)
        legacy_event_fixture.regroup(con)
        tops = con.execute("SELECT id, name FROM legacy_labels WHERE type='event' AND parent_id=0").fetchall()
        self.assertEqual(len(tops), 1, [t[1] for t in tops])
        subs = con.execute("SELECT id FROM legacy_labels WHERE type='event' AND parent_id=?", (tops[0][0],)).fetchall()
        self.assertEqual(len(subs), 4)
        sizes = sorted(con.execute("SELECT COUNT(*) FROM legacy_file_labels WHERE label_id=?", (s_[0],)).fetchone()[0] for s_ in subs)
        self.assertEqual(sizes, [2, 2, 2, 2])
        names = {r[0] for r in con.execute("SELECT name FROM legacy_labels WHERE type='event' AND parent_id=?", (tops[0][0],))}
        self.assertEqual(names, {"Окуляри чорні", "Окуляри зелені", "Чохол", "Сумка"})
        self.assertTrue(tops[0][1].startswith("Фотосесія 2022"))



class ProjectFolder(unittest.TestCase):
    """Папка-проєкт зберігається цілком: мітка проєкту, без подій і дублікатів; node_modules/bin — не імпортуються."""

    def test_project(self):
        from PIL import Image
        tmp = Path(tempfile.mkdtemp())
        proj = tmp / "звалка" / "Bagling"
        for d in ("src", "assets", "node_modules/left-pad", "bin/Debug"):
            (proj / d).mkdir(parents=True)
        (proj / "package.json").write_text('{"name": "bagling"}')
        (proj / "src" / "app.js").write_text("console.log('hi')")
        (proj / "node_modules" / "left-pad" / "index.js").write_text("module.exports = 1")
        (proj / "bin" / "Debug" / "app.exe").write_bytes(b"MZ" + b"0" * 100)
        img = Image.new("RGB", (64, 64), (200, 30, 30))
        img.save(proj / "assets" / "icon.png")
        img.save(proj / "assets" / "icon_copy.png", optimize=True)
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        st = importer.import_folder(con, cfg, str(tmp / "звалка"), lambda *_: None)
        self.assertEqual(st["projects"], {"звалка/Bagling": "Bagling"})
        rels = {r[0] for r in con.execute("SELECT rel FROM origins")}
        self.assertFalse(any("node_modules" in r or "/bin/" in r for r in rels))
        process.run_queue(con, cfg, lambda *_: None)
        process.finish(con, lambda *_: None)
        lab = con.execute("SELECT id, extra FROM legacy_labels WHERE name='Bagling' AND type='collection'").fetchone()
        self.assertEqual(json.loads(lab[1])["kind"], "проєкт")
        n_files = con.execute("SELECT COUNT(*) FROM files").fetchone()[0]
        self.assertEqual(con.execute("SELECT COUNT(DISTINCT file_id) FROM legacy_file_labels WHERE label_id=?", (lab[0],)).fetchone()[0],
                         n_files)
        self.assertFalse(con.execute("SELECT 1 FROM legacy_labels WHERE type IN ('event','similar')").fetchone())
        self.assertFalse(con.execute("SELECT 1 FROM files WHERE trashed_at IS NOT NULL").fetchone())



class PersonalProject(unittest.TestCase):
    """Папка «Ремонт квартири» (фото + документи в підпапках) — один проєкт (без моделі — правило, з «?»);
    «Фото» з папками за роками — сховище, не проєкт; «ні, просто папка» — мітка зникає й більше не ставиться."""

    def test_structure(self):
        from PIL import Image
        from skrynia import structure
        tmp = Path(tempfile.mkdtemp())
        root = tmp / "Диск"
        rem = root / "Ремонт квартири"
        for sub in ("Фото кухні", "Фото ванної"):
            (rem / sub).mkdir(parents=True)
            for i in range(3):
                Image.new("RGB", (40, 40), (i * 60, 80, 120 if "кух" in sub else 200)).save(rem / sub / f"{i}.jpg")
        (rem / "Кошторис").mkdir()
        for i in range(3):
            (rem / "Кошторис" / f"рахунок {i}.txt").write_text(f"Плитка {i}: 1200 грн")
        for y in (2015, 2017, 2019, 2021, 2023):
            (root / "Фото" / str(y)).mkdir(parents=True)
            for i in range(2):
                Image.new("RGB", (40, 40), (y % 255, i * 90, 10)).save(root / "Фото" / str(y) / f"{i}.jpg")
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(root), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        process.finish(con, lambda *_: None)
        projs = con.execute("""SELECT id, name, extra FROM legacy_labels WHERE type='collection'
                               AND json_extract(extra,'$.personal')""").fetchall()
        self.assertEqual([p_[1] for p_ in projs], ["Ремонт квартири"])
        lid = projs[0][0]
        self.assertFalse(json.loads(projs[0][2])["sure"])
        self.assertEqual(con.execute("SELECT COUNT(DISTINCT file_id) FROM legacy_file_labels WHERE label_id=?", (lid,)).fetchone()[0], 9)
        structure.not_project(con, lid)
        con.execute("UPDATE batches SET stats=json_remove(stats, '$.structure')")
        structure.check_batches(con, lambda *_: None)                   # повторна перевірка — не повертає
        self.assertFalse(con.execute("""SELECT 1 FROM legacy_labels WHERE type='collection'
                                        AND json_extract(extra,'$.personal')""").fetchone())



class WebsiteSetsOneDay(unittest.TestCase):
    """The user's real case: product sets for the website saved on one day (dates only from file mtime,
    hours apart), each set in its own folder right under the import root, same background.
    Expected: one event with a sub-event per set; the event page explains neighbours."""

    def test_sets(self):
        import os
        from datetime import datetime as dt
        from PIL import Image, ImageDraw
        os.environ["SKRYNIA_FAKE_CLIP"] = "1"
        try:
            tmp = Path(tempfile.mkdtemp())
            root = tmp / "byLEUS"
            t0 = dt(2022, 8, 2, 8, 0).timestamp()
            for k, name in enumerate(("Сумка чорна", "Кишеня", "Окуляри", "Гаманець")):
                d = root / name
                d.mkdir(parents=True)
                for j in range(2):
                    img = Image.new("RGB", (300, 200), (90, 95, 100))           # the same grey wooden background
                    dr = ImageDraw.Draw(img)                                     # front / back of the product
                    for q in range(6):                                           # wood texture, differs per frame
                        dr.line((0, 20 + q * 30 + j * 7, 300, 25 + q * 30 + k * 3), fill=(70 + q * 5, 75, 80), width=3)
                    if j == 0:
                        dr.rectangle((60, 40, 200, 160), fill=(20 + k * 30, 20, 20))
                    else:
                        dr.ellipse((140, 30, 260, 170), fill=(20 + k * 30, 25, 25))
                        dr.line((0, 190, 300, 120), fill=(200, 200, 200), width=6)
                    p = d / f"Slide_{j + 1}.jpg"
                    img.save(p)
                    ts = t0 + k * 5 * 3600 + j * 30                               # sets 5 hours apart (8:00 … 23:00)
                    os.utime(p, (ts, ts))
            cfg = config.load(str(tmp / "дані"))
            con = db.open_db(cfg)
            importer.import_folder(con, cfg, str(root), lambda *_: None)
            process.run_queue(con, cfg, lambda *_: None)
            legacy_event_fixture.regroup(con)          # (no dups.refresh: the fake colour CLIP calls every grey frame a version)
            tops = con.execute("SELECT id, name FROM legacy_labels WHERE type='event' AND parent_id=0").fetchall()
            self.assertEqual(len(tops), 1, [t[1] for t in tops])
            self.assertEqual(con.execute("SELECT COUNT(DISTINCT file_id) FROM legacy_file_labels WHERE label_id=?",
                                         (tops[0][0],)).fetchone()[0], 8)
            self.assertGreaterEqual(con.execute("SELECT COUNT(*) FROM legacy_labels WHERE type='event' AND parent_id=?",
                                                (tops[0][0],)).fetchone()[0], 2)
        finally:
            os.environ.pop("SKRYNIA_FAKE_CLIP", None)


if __name__ == "__main__":
    unittest.main()
