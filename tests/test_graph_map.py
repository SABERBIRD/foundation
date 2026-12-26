"""Graph map regression checks for scores, layout and archive file visibility."""

import tempfile
import unittest
from contextlib import closing
from pathlib import Path

import numpy as np

from skrynia import db, graph_map, web
from skrynia.config import Config


class GraphMap(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        cfg = Config(Path(directory.name))
        self.app = web.App(cfg)
        self.con = self.enterContext(closing(db.open_db(cfg)))
        self.ids = [f"{i:064x}" for i in range(5)]
        now = db.now()
        with self.con:
            for i, fid in enumerate(self.ids):
                gps = ([50.0, 30.0], [50.00018, 30.0], [53, 33], None, [50, 30])[i]
                taken = ("2026-05-01T10:00:00", "2026-05-01T10:04:00", "2026-12-01T10:00:00")[min(i, 2)]
                self.con.execute("""
                    INSERT INTO files(id,size,kind,ext,taken_at,date_source,added_at,extra,sensitive)
                    VALUES(?,1,'image','.jpg',?,'exif',?,?,?)
                    """, (fid, taken, now, db.dumps({"gps": gps}), i == 4))
            db.save_result(self.con, self.ids[3], "text", "test", {"text": "An archive preview."})

    def request(self, **query):
        return self.app.graph_map_data(self.con, {k: [v] for k, v in query.items()})

    def test_fixed_and_active_layouts_reuse_points(self):
        first = self.request()
        self.assertEqual(len(first["points"]), 4)
        self.assertNotIn(self.ids[4], [f["id"] for f in first["nodes"]])
        fixed = self.request(view="raw:GPS", layout="all", token=first["token"], positions="all")
        self.assertNotIn("points", fixed)
        self.assertNotIn("nodes", fixed)
        active = self.request(view="raw:GPS", layout="active", token=first["token"], positions="all")
        manual = self.request(view="thing", layout="raw:GPS", token=first["token"], positions="all")
        self.assertEqual(active["layout"], "raw:GPS")
        self.assertEqual(active["points"], manual["points"])
        formats = self.request(view="raw:формат", layout="active", token=first["token"], positions="all")
        self.assertNotEqual(formats["points"], first["points"])

    def test_focus_scores_all_visible_files_and_explains_exact_measurements(self):
        token = self.request()["token"]
        focus = self.request(action="focus", view="raw:GPS", token=token, anchor=self.ids[0])
        self.assertEqual(focus["scores"], [None, 99, -99, None])
        detail = self.request(action="pair", token=token, anchor=self.ids[0], target=self.ids[1])
        self.assertIn("20 м", next(r["level"] for r in detail["signals"] if r["graph"] == "GPS"))
        self.assertIn("4.0 хв", next(r["level"] for r in detail["signals"] if r["graph"] == "час"))
        self.assertEqual(set(detail["questions"]), {"outing", "thing"})

    def test_preview_and_cached_map_respect_current_visibility(self):
        token = self.request()["token"]
        self.assertEqual(self.request(action="preview", file=self.ids[3])["excerpt"], "An archive preview.")
        with self.assertRaises(ValueError):
            self.request(action="preview", file=self.ids[4])
        with self.con:
            self.con.execute("UPDATE files SET sensitive=1 WHERE id=?", (self.ids[0],))
        self.assertTrue(self.request(action="focus", token=token, anchor=self.ids[0])["changed"])

    def test_summary_counts_each_family_once_and_keeps_unknown(self):
        value = graph_map.combine_families({
            "GPS": [np.array([1, np.nan])] * 3,
            "час": [np.array([-1, np.nan])]
        })
        self.assertEqual(graph_map.visual_votes(value), [0, None])


if __name__ == "__main__":
    unittest.main()
