"""CLIP-конвеєр без torch (SKRYNIA_FAKE_CLIP=1) і перевірка ручних міток на штучних векторах.
python -m unittest tests.test_clip"""

import os
import tempfile
import unittest
from pathlib import Path

import numpy as np  # noqa: E402

from skrynia import checks, clip, config, db, importer, process  # noqa: E402
from tests.make_fixture import main as make_fixture  # noqa: E402


class Clip(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        os.environ["SKRYNIA_FAKE_CLIP"] = "1"
        cls.tmp = Path(tempfile.mkdtemp())
        make_fixture(cls.tmp / "звалка")
        cls.cfg = config.load(str(cls.tmp / "дані"))
        cls.con = db.open_db(cls.cfg)
        importer.import_folder(cls.con, cls.cfg, str(cls.tmp / "звалка"), lambda *_: None)
        cls.done = process.run_queue(cls.con, cls.cfg, lambda *_: None)
        process.finish(cls.con, lambda *_: None)

    @classmethod
    def tearDownClass(cls):
        os.environ.pop("SKRYNIA_FAKE_CLIP", None)

    def ids(self, like):
        return [r[0] for r in self.con.execute(
            "SELECT DISTINCT o.file_id FROM origins o WHERE o.rel LIKE ? ORDER BY o.rel", (f"%{like}%",))]

    def test_embeddings_and_search(self):
        n_img = self.con.execute("SELECT COUNT(*) FROM files WHERE kind='image' AND parse_state='ok'").fetchone()[0]
        n_emb = self.con.execute("SELECT COUNT(*) FROM embeddings").fetchone()[0]
        self.assertEqual(n_emb, n_img)
        self.assertGreater(self.done["clip"], 0)
        self.assertTrue(clip.can_search(self.con))
        strong, weak = clip.search_text(self.con, "сумка")
        self.assertTrue(strong or weak)        # фейкові вектори тексту випадкові — сильних може й не бути
        fid = self.ids("IMG_2034")[0]
        sim = clip.similar(self.con, fid)
        self.assertTrue(sim and sim[0][0] != fid)

    def test_user_mark_checks(self):
        """8 позначених схожих + 1 позначений чужий + 1 непозначений схожий."""
        rng = np.random.default_rng(1)
        base = rng.normal(size=192)
        files = [r[0] for r in self.con.execute("SELECT id FROM files WHERE kind='image' ORDER BY id LIMIT 10")]
        lid = db.label_id(self.con, "tag", "мій виріб")
        for i, f in enumerate(files):
            v = base + rng.normal(scale=0.15, size=192) if i != 8 else rng.normal(size=192)
            clip.save(self.con, f, clip._norm(v))
            if i < 9:
                db.assign(self.con, f, lid, "user", confidence=0.9)
        self.con.commit()
        st = checks.user_marks(self.con)
        self.assertGreaterEqual(st["outliers"], 1)
        unsure = {r[0]: r[1] for r in self.con.execute(
            """SELECT fl.file_id, fl.model FROM legacy_file_labels fl JOIN legacy_labels l ON l.id=fl.label_id
               WHERE l.name=? AND fl.model LIKE ?""", (db.UNCERTAIN, f"%:{lid}"))}
        self.assertEqual(unsure.get(files[8]), f"user:{lid}")       # чужий серед позначених
        self.assertEqual(unsure.get(files[9]), f"suggest:{lid}")    # забутий схожий


    def test_spread_and_undo(self):
        """Мітка на ≥ 80% зйомки, решта виглядає так само → ставиться сама; «Повернути» з журналу
        прибирає її й запам'ятовує «тут не треба»."""
        from skrynia import web
        ev = self.con.execute("""SELECT id FROM legacy_labels WHERE type='event' AND parent_id=0
                                 AND name LIKE 'фотосесія%'""").fetchone()[0]
        members = [r[0] for r in self.con.execute(
            "SELECT DISTINCT file_id FROM legacy_file_labels WHERE label_id=? AND sign=1 ORDER BY file_id", (ev,))]
        rng = np.random.default_rng(7)
        base = rng.normal(size=192)
        lid = db.label_id(self.con, "tag", "Сумка Вуді")
        for i, f in enumerate(members):
            clip.save(self.con, f, clip._norm(base + rng.normal(scale=0.1, size=192)))
            if i >= 2:                                       # двох забув позначити
                db.assign(self.con, f, lid, "user", confidence=0.9)
        self.con.commit()
        st = checks.user_marks(self.con)
        self.assertEqual(st.get("spread"), 2)
        got = {r[0] for r in self.con.execute("SELECT file_id FROM legacy_file_labels WHERE label_id=? AND model='spread'", (lid,))}
        self.assertEqual(got, set(members[:2]))
        jid = self.con.execute("SELECT id FROM journal WHERE action='spread' ORDER BY id DESC").fetchone()[0]
        web.App(self.cfg).undo(self.con, {"id": [str(jid)]})
        self.assertFalse(self.con.execute("SELECT 1 FROM legacy_file_labels WHERE label_id=? AND model='spread'", (lid,)).fetchone())
        checks.user_marks(self.con)                          # і більше не повертається
        self.assertFalse(self.con.execute("""SELECT 1 FROM legacy_file_labels WHERE label_id=? AND sign=1
                                             AND file_id IN (?, ?)""", (lid, *members[:2])).fetchone())


if __name__ == "__main__":
    unittest.main()
