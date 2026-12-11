"""«Забути цю папку» (user, 2026-12-08): only the placements go; files keep their other places; a file that
lay only there goes to the bin; the journal undoes it exactly."""

import tempfile
import unittest
from pathlib import Path

from skrynia import config, db, folders, importer, process


def _write(p: Path, text: str):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding="utf-8")


class ForgetFolder(unittest.TestCase):
    def setUp(self):
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка"
        _write(src / "справжня" / "a.txt", "файл А")
        _write(src / "справжня" / "b.txt", "файл Б")
        _write(src / "тест" / "копія" / "a.txt", "файл А")          # the same content: a second place of A
        _write(src / "тест" / "c.txt", "лише в тесті")
        self.cfg = config.load(str(tmp / "дані"))
        self.con = db.open_db(self.cfg)
        importer.import_folder(self.con, self.cfg, str(src), lambda *_: None)
        process.run_queue(self.con, self.cfg, lambda *_: None)

    def rels(self):
        return {r[0].split("/", 1)[1] for r in self.con.execute("SELECT rel FROM origins")}

    def test_forget_and_undo(self):
        con = self.con
        self.assertEqual([n for n, _ in folders.children(con, "")], ["звалка"])
        s = folders.summary(con, "звалка/тест")
        self.assertEqual((s["files"], s["keep"], len(s["only_here"])), (2, 1, 1))
        jid = folders.forget(con, "звалка/тест")
        self.assertEqual(self.rels(), {"справжня/a.txt", "справжня/b.txt"})
        trashed = {r[0] for r in con.execute("SELECT id FROM files WHERE trashed_at IS NOT NULL")}
        self.assertEqual(len(trashed), 1)                         # c.txt, which lay only in the test folder
        # «звалка/тестова» must not be caught by the prefix «звалка/тест»
        self.assertEqual(folders.summary(con, "звалка/тес")["placements"], 0)
        import json
        row = con.execute("SELECT data FROM journal WHERE id=?", (jid,)).fetchone()
        with con:
            folders.unforget(con, json.loads(row[0]))
        self.assertEqual(self.rels(), {"справжня/a.txt", "справжня/b.txt", "тест/копія/a.txt", "тест/c.txt"})
        self.assertFalse(con.execute("SELECT 1 FROM files WHERE trashed_at IS NOT NULL").fetchone())


if __name__ == "__main__":
    unittest.main()


class LabelNamedLikeFolder(unittest.TestCase):
    """User, 2026-12-08: his label «Таня» on a few files of folder «Таня» vanished into the system's event
    «Таня · <date>» (same name without the date) and became the event's name. The label must stay his."""

    def test_label_survives(self):
        from PIL import Image
        from skrynia import web
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка" / "Таня"
        src.mkdir(parents=True)
        for i in range(8):
            im = Image.new("RGB", (64, 48), (30 * i, 100, 100))
            ex = im.getexif()
            ex[0x0110] = "Phone"
            ex.get_ifd(0x8769)[0x9003] = f"2021:05:01 10:{i:02d}:00"
            im.save(src / f"IMG_{i}.jpg", exif=ex)
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(tmp / "звалка"), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        fids = [r[0] for r in con.execute("SELECT id FROM files")]
        web.App(cfg).mark(con, {"f": fids[:3], "label": ["Таня"]})
        process.finish(con, lambda *_: None)
        tag = con.execute("SELECT id FROM label_details WHERE type='tag' AND name='Таня'").fetchone()
        self.assertIsNotNone(tag)
        self.assertFalse(con.execute("SELECT 1 FROM label_details WHERE type='event' AND name='Таня'").fetchone())
