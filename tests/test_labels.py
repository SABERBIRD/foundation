"""Об'єднання міток, «подія чи мітка», пошук за словами з назви. python -m unittest tests.test_labels"""

import tempfile
import unittest
from pathlib import Path

from skrynia import config, db, importer, labelops, process
from tests.make_fixture import main as make_fixture


class Labels(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        make_fixture(self.tmp / "звалка")
        self.cfg = config.load(str(self.tmp / "дані"))
        self.con = db.open_db(self.cfg)
        importer.import_folder(self.con, self.cfg, str(self.tmp / "звалка"), lambda *_: None)
        process.run_queue(self.con, self.cfg, lambda *_: None)
        process.finish(self.con, lambda *_: None)

    def files(self, like):
        return [r[0] for r in self.con.execute("SELECT DISTINCT file_id FROM origins WHERE rel LIKE ?", (f"%{like}%",))]

    def tag(self, name, fids):
        lid = db.label_id(self.con, "tag", name)
        for f in fids:
            db.assign(self.con, f, lid, "user", confidence=0.9)
        self.con.commit()
        return lid

    def test_combine(self):
        self.assertEqual(labelops.combine("Мій кіт", "Вася"), "Мій кіт Вася")
        self.assertEqual(labelops.combine("Енн/Вуді", "Енн|Вуді"), "Енн/Вуді")
        self.assertEqual(labelops.combine("Ювілей", "Ювілей 50 років"), "Ювілей 50 років")

    def test_merge_one_label_no_leftovers(self):
        a = self.tag("Мій кіт", self.files("Аватар 0001") + self.files("Аватар 0002"))
        b = self.tag("Вася", self.files("Аватар 0003"))
        keep, _ = labelops.merge(self.con, b, a)
        self.con.commit()
        names = [r[0] for r in self.con.execute("SELECT name FROM labels WHERE type='tag'")]
        self.assertEqual(names, ["Мій кіт Вася"])
        self.assertEqual(len(labelops._files(self.con, keep)), 3)
        for fid in labelops._files(self.con, keep):
            process.reindex_labels(self.con, fid)
        hits = self.con.execute("SELECT COUNT(*) FROM search WHERE search MATCH '\"кіт\"*'").fetchone()[0]
        self.assertEqual(hits, 3)

    def test_event_tag_switch(self):
        ev = self.con.execute("SELECT id FROM labels WHERE type='event' AND name LIKE 'фотосесія%'").fetchone()[0]
        n = len(labelops._files(self.con, ev))
        t = labelops.to_tag(self.con, ev)
        self.assertEqual(len(labelops._files(self.con, t)), n)
        e2 = labelops.to_event(self.con, t)
        self.assertEqual(len(labelops._files(self.con, e2)), n)
        self.assertIsNone(self.con.execute("SELECT 1 FROM labels WHERE id=?", (t,)).fetchone())

    def test_user_event_name_wins_but_person_stays_tag(self):
        wed = self.files("Весілля Тані 2019")
        self.tag("Тетяна", wed)                       # людина — лишається міткою
        self.tag("Весілля Тетяни", wed)               # подієве слово — стає назвою події
        labelops.auto_tidy(self.con)
        tags = [r[0] for r in self.con.execute("SELECT name FROM labels WHERE type='tag'")]
        events = [r[0] for r in self.con.execute("SELECT name FROM labels WHERE type='event' AND parent_id=0")]
        self.assertIn("Тетяна", tags)
        self.assertIn("Весілля Тетяни", events)
        self.assertNotIn("Весілля Тетяни", tags)


if __name__ == "__main__":
    unittest.main()
