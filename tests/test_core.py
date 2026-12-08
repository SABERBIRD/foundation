"""Перевірка ядра на тестовій звалці: python -m unittest tests.test_core
(потрібні пакети для make_fixture: Pillow, python-docx, openpyxl, odfpy, reportlab, pypdf)."""

import json
import tempfile
import unittest
from pathlib import Path

from skrynia import config, db, dups, events, importer, names, process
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
        events.regroup(cls.con)

    def q(self, sql, *a):
        return self.con.execute(sql, a).fetchall()

    def file_by(self, part):
        return self.q("SELECT f.* FROM files f JOIN origins o ON o.file_id=f.id WHERE o.rel LIKE ?", f"%{part}%")[0]

    def labels_of(self, fid, facet):
        return {r[0] for r in self.q("""SELECT l.name FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                       JOIN labels p ON p.id=l.parent_id WHERE fl.file_id=? AND p.name=?""", fid, facet)}

    def test_exact_copy_stored_once(self):
        self.assertEqual(self.stats["copies"], 1)
        f = self.file_by("IMG_2036 (1)")
        self.assertEqual(len(self.q("SELECT 1 FROM origins WHERE file_id=?", f["id"])), 2)

    def test_originals_by_date(self):
        f = self.file_by("IMG_2034")
        rel = self.q("SELECT rel_path FROM locations WHERE file_id=?", f["id"])[0][0]
        self.assertTrue(rel.startswith("2019/08/2019-08-10_140000_"))

    def test_events(self):
        ev = {r["name"]: json.loads(r["extra"])["size"] for r in self.q("SELECT * FROM labels WHERE type='event'")}
        self.assertEqual(ev.get("Весілля Тані 2019 · 10 серпня 2019"), 8)  # 6 + 2 версії IMG_2035
        self.assertEqual(ev.get("з флешки · 3 липня 2021"), 11)      # дві камери + відео
        self.assertIn("Slide_…", ev)                                  # серія без надійних дат
        self.assertFalse(any("Screenshot" in n for n in ev))

    def test_series_across_years_is_not_event(self):
        f = self.file_by("Аватар 0001")
        self.assertFalse(self.q("""SELECT 1 FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                   WHERE fl.file_id=? AND l.type='event'""", f["id"]))
        self.assertIn("Аватар #", self.labels_of(f["id"], "Серія назви"))

    def test_sub_events(self):
        ev = self.q("SELECT id FROM labels WHERE type='event' AND parent_id=0 AND name LIKE 'фотосесія%'")
        self.assertEqual(len(ev), 1)
        kids = self.q("SELECT id, extra FROM labels WHERE type='event' AND parent_id=?", ev[0][0])
        self.assertEqual(sorted(json.loads(k[1])["size"] for k in kids), [6, 6, 6])

    def test_accent_color(self):
        f = self.file_by("сумка з акцентом")
        self.assertIn("помаранчевий", self.labels_of(f["id"], "Колір"))

    def test_dups(self):
        self.assertEqual(len(self.q("SELECT 1 FROM labels WHERE type='copies'")), 1)
        sim = self.q("SELECT id FROM labels WHERE type='similar'")
        self.assertEqual(len(sim), 1)
        self.assertEqual(len(self.q("SELECT 1 FROM file_labels WHERE label_id=?", sim[0][0])), 3)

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
        self.assertTrue(self.q("""SELECT 1 FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                  WHERE fl.file_id=? AND l.name=?""", unsure["id"], db.UNCERTAIN))

    def test_secrets(self):
        f = self.file_by("доступи.txt")
        self.assertEqual(f["sensitive"], 1)
        weak = self.file_by("нагадування.txt")
        self.assertEqual(weak["sensitive"], 1)                    # «схоже» — теж чутливе, але з «?»
        self.assertTrue(self.q("""SELECT 1 FROM file_labels fl JOIN labels l ON l.id=fl.label_id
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
            return {r[0] for r in con.execute("""SELECT o.rel FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                       JOIN origins o ON o.file_id=fl.file_id WHERE l.type=? AND fl.file_id IN
                       (SELECT file_id FROM file_labels WHERE label_id=fl.label_id)""", (type_,))}
        copies = group(None, "copies")
        self.assertEqual({c.rsplit("/", 1)[-1] for c in copies}, {"IMG_09.jpg", "Copy_09.jpg"})
        similar = {c.rsplit("/", 1)[-1] for c in group(None, "similar")}
        self.assertIn("Dragon_121.jpg", similar)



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
        for lid, rel in con.execute("""SELECT fl.label_id, o.rel FROM file_labels fl JOIN labels l ON l.id=fl.label_id
                                       JOIN origins o ON o.file_id=fl.file_id WHERE l.type='similar'"""):
            groups.setdefault(lid, set()).add(rel.split("/", 1)[1])
        self.assertEqual(sorted(map(sorted, groups.values())),
                         [["DSC_0277.JPG", "Originals/DSC_0277.JPG"], ["DSC_0278.JPG", "Originals/DSC_0278.JPG"]])


if __name__ == "__main__":
    unittest.main()
