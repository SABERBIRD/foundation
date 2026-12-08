"""Experiment step 1 (docs/self-organizing.md): patch maps → places, things, sets.
Runs without torch: SKRYNIA_FAKE_DINO=1 makes patch vectors from patch colours. python -m unittest tests.test_patches"""

import os
import random
import tempfile
import unittest
from datetime import datetime
from pathlib import Path

from skrynia import config, db, importer, patches, process


def scene(bg, product, pos, size, rnd):
    """A photo: a background (two studios or a city street) and a product of some colour anywhere, any size."""
    from PIL import Image, ImageDraw
    img = Image.new("RGB", (320, 240), bg[0])
    d = ImageDraw.Draw(img)
    for k in range(0, 240, 20):                      # texture of the background (planks / paving)
        d.rectangle((0, k, 320, k + 8), fill=bg[1])
    x, y = pos
    d.ellipse((x, y, x + size, y + int(size * 0.8)), fill=product)
    for _ in range(3):                               # a bit of noise so frames are not identical
        a, b = rnd.randrange(320), rnd.randrange(240)
        d.point((a, b), fill=(rnd.randrange(256),) * 3)
    return img


class Experiment(unittest.TestCase):
    def setUp(self):
        os.environ["SKRYNIA_FAKE_DINO"] = "1"

    def tearDown(self):
        os.environ.pop("SKRYNIA_FAKE_DINO", None)

    def test_places_things_sets(self):
        rnd = random.Random(3)
        tmp = Path(tempfile.mkdtemp())
        src = tmp / "звалка"
        src.mkdir()
        studio = ((120, 120, 120), (90, 90, 90))     # grey wooden background
        white = ((235, 235, 235), (215, 215, 215))
        city = ((60, 70, 80), (40, 45, 50))
        red, brown, green = (200, 20, 20), (110, 60, 20), (20, 150, 60)
        shots = []
        # the studio is used on many days (as in reality); each product only on a few
        blue, black, yellow = (30, 60, 200), (15, 15, 15), (230, 200, 30)
        for day, bgd, prods in ((1, studio, (red,)), (3, studio, (brown,)), (5, studio, (green,)),
                                (9, studio, (red,)), (12, studio, (blue,)), (14, studio, (black,)),
                                (18, studio, (yellow,)), (20, white, (brown, green)), (25, city, (red,)),
                                (28, studio, (blue,))):
            for prod in prods:
                for j in range(3):
                    size = 40 if bgd is city else rnd.choice((90, 120, 150))   # small on a person in the city
                    pos = (rnd.randrange(0, 320 - size), rnd.randrange(0, 240 - size))
                    shots.append((day, bgd, prod, size, pos))
        for i, (day, bgd, prod, size, pos) in enumerate(shots):
            p = src / f"IMG_{i:03d}.jpg"
            scene(bgd, prod, pos, size, rnd).save(p, quality=95)
            ts = datetime(2022, 6, day, 12, i % 60).timestamp()
            os.utime(p, (ts, ts))
        cfg = config.load(str(tmp / "дані"))
        con = db.open_db(cfg)
        importer.import_folder(con, cfg, str(src), lambda *_: None)
        process.run_queue(con, cfg, lambda *_: None)
        self.assertEqual(patches.requeue(con), 2 * len(shots))           # colour + black-and-white maps
        r = process.run_queue(con, cfg, lambda *_: None, kinds=process.PATCH_KINDS)
        self.assertEqual(r.get("patches"), 2 * len(shots))
        res = patches.analyze(cfg, con)
        # the grey studio is used on 8 days — ONE background, not split per shoot (the catch-all/split fix)
        studio = [p for p in res["places"] if p["days"] >= 6]
        self.assertEqual(len(studio), 1, [(p["n"], p["days"]) for p in res["places"]])
        self.assertGreaterEqual(studio[0]["n"], 20)
        # a set is a shoot day (10 days with ≥ 2 photos), not day × background
        self.assertEqual(len(res["sets"]), 10)
        # things: the fake colour vectors only check the pipeline; quality is judged on real photos
        self.assertGreaterEqual(len(res["things"]), 4)
        self.assertEqual(res["version"], 3)
        self.assertTrue(res["gray"])
        # the page renders
        from skrynia import web
        html = web.App(cfg).experiment(con, {})
        self.assertIn("Фони, що повторюються", html)


    def test_link_by_shoot(self):
        """Front and back of one bag alternate within a minute on one day → one thing; two models that both
        live on many days are not glued just because they were shot side by side once."""
        import numpy as np
        days = ["2021-07-16"] * 6 + ["2021-08-01", "2021-09-01"]
        t0 = 1_626_430_000
        times = [t0, t0 + 40, t0 + 80, t0 + 120, t0 + 160, t0 + 200, t0 + 9e6, t0 + 9.5e6]
        labels = np.array([1, 2, 1, 2, 1, 2, 3, 3])                       # 1 = front, 2 = back
        out = patches._link_by_shoot(labels, days, times, None, max_gap=180)
        self.assertEqual(len(set(out[:6].tolist())), 1)
        self.assertEqual(out[6], 3)
        gps = [(50.0, 36.23)] * 3 + [(50.001, 36.231)] * 3 + [None, None]   # two angles, 100 m apart
        places = np.array([5, 5, 5, 6, 6, 6, -1, -1])
        times_none = [None] * 8
        out2 = patches._link_by_shoot(places, days, times_none, gps, max_gap=600)
        self.assertEqual(len(set(out2[:6].tolist())), 1)


    def test_weak_time_is_a_hypothesis(self):
        """A weak time (file mtime) links two things only if the background agrees."""
        import numpy as np
        days = ["2022-08-02"] * 6
        t0 = 1_659_430_000
        weak = [t0 + 30 * k for k in range(6)]
        things = np.array([1, 2, 1, 2, 1, 2])
        same_bg = np.array([7, 7, 7, 7, 7, 7])
        out = patches._link_by_shoot(things, days, [None] * 6, None, 180, weak=weak,
                                     agree=lambda a, b: same_bg[a] == same_bg[b])
        self.assertEqual(len(set(out.tolist())), 1)
        other_bg = np.array([7, 8, 7, 8, 7, 8])
        out2 = patches._link_by_shoot(things, days, [None] * 6, None, 180, weak=weak,
                                      agree=lambda a, b: other_bg[a] == other_bg[b])
        self.assertEqual(len(set(out2.tolist())), 2)


if __name__ == "__main__":
    unittest.main()
