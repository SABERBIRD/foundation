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
        self.assertEqual(patches.requeue(con), len(shots))
        r = process.run_queue(con, cfg, lambda *_: None, kinds=process.PATCH_KINDS)
        self.assertEqual(r.get("patches"), len(shots))
        res = patches.analyze(cfg, con)
        # the grey studio is used on 8 days — found as ONE place, not split per shoot
        studio_places = [p for p in res["places"] if p["days"] >= 6]
        self.assertEqual(len(studio_places), 1, [(p["n"], p["days"]) for p in res["places"]])
        # the red bag appears in the studio and (small) in the city — a thing on ≥ 2 places
        self.assertTrue(any(t["places"] >= 2 for t in res["things"]), [(t["n"], t["places"]) for t in res["things"]])
        # six products → six things; the red bag is found in the studio AND as a small spot in the city (3 days)
        self.assertEqual(len(res["things"]), 6)
        self.assertTrue(any(t["n"] == 9 and t["days"] == 3 for t in res["things"]))
        self.assertTrue(res["sets"])
        # the page renders
        from skrynia import web
        html = web.App(cfg).experiment(con, {})
        self.assertIn("Місця й фони", html)


if __name__ == "__main__":
    unittest.main()
