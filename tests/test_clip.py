"""CLIP-конвеєр без torch (SKRYNIA_FAKE_CLIP=1).
python -m unittest tests.test_clip"""

import os
import tempfile
import unittest
from pathlib import Path

from skrynia import clip, config, db, importer, process  # noqa: E402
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

if __name__ == "__main__":
    unittest.main()
