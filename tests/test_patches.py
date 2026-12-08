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
        # shoots come from the evidence graph: 10 days, 3–6 frames each, minutes apart → 10 shoots
        self.assertEqual(len(res["sets"]), 10, [(s_["day"], s_["n"]) for s_ in res["sets"]])
        # things: the fake colour vectors only check the pipeline; quality is judged on real photos
        self.assertGreaterEqual(len(res["things"]), 4)
        self.assertEqual(res["version"], 4)
        self.assertTrue(res["gray"])
        self.assertTrue(res["trace"])
        # the page renders, every group has its own page, the file card links to them
        from skrynia import web
        app = web.App(cfg)
        html = app.experiment(con, {})
        self.assertIn("Фони, що повторюються", html)
        self.assertIn('href="/experiment?shoot=1"', html)
        self.assertIn("Як рахувалось", html)
        for key in ("bg", "thing", "shoot"):
            self.assertIn("усі групи експерименту", app.experiment(con, {key: ["1"]}))
        fid = res["ids"][0]
        self.assertIn("/experiment?", app.file(con, {}, fid))
        # a second run reuses the cached per-frame work
        res2 = patches.analyze(cfg, con)
        self.assertEqual(res2["trace"][0]["cached"], len(shots))


    def test_alternation_merges_on_the_graph(self):
        """Front and back of one bag alternate in a shoot → one thing; two bags shot one after another
        stay two things; a single step from one cluster to another is not alternation."""
        import numpy as np
        t0 = 1_626_430_000
        times = [t0 + 30 * k for k in range(12)]
        P = np.full((12, 12), 0.99, "float32")
        shoot = np.zeros(12, int)
        alt = np.array([1, 2, 1, 2, 1, 2, 3, 3, 3, 4, 4, 4])         # 1/2 alternate, 3 then 4
        out = patches.merge_by_graph(alt, shoot, P, times, "alternate")
        self.assertEqual(out[0], out[1])
        self.assertNotEqual(out[6], out[9])
        self.assertNotEqual(out[0], out[6])

    def test_evidence_graph_shoots(self):
        """Shoots from the evidence graph: the same picture (dHash) joins a weak-dated copy to its shoot;
        two sets copied a second apart into different folders stay two shoots; two reliable shoots of the
        same studio a month apart stay two."""
        import numpy as np
        rng = np.random.default_rng(0)
        n = 40
        base = rng.normal(size=(4, 32))
        look = np.repeat(base, 10, axis=0) + 0.2 * rng.normal(size=(n, 32))
        look[20:30] = look[0:10] + 0.01 * rng.normal(size=(10, 32))      # 20..29: copies of shoot 0
        look[30:40] = look[10:20] + 0.3 * rng.normal(size=(10, 32))      # same studio as shoot 1, a month later
        t0 = 1.6e9
        t = [t0 + 20 * k for k in range(10)] + [t0 + 5 * 86400 + 20 * k for k in range(10)] \
            + [None] * 10 + [t0 + 35 * 86400 + 20 * k for k in range(10)]
        tw = [None] * 20 + [t0 + 200 * 86400 + k for k in range(10)] + [None] * 10
        dh = [f"{int(x):016x}" for x in rng.integers(0, 2**62, 20)] + [None] * 20
        dh[20:30] = dh[0:10]
        F = {"ids": [str(k) for k in range(n)], "CLS": look.astype("float32"), "t": t, "tw": tw, "gps": [None] * n,
             "folder": ["a"] * 10 + ["b"] * 10 + ["copy"] * 10 + ["c"] * 10, "dhash": dh}
        P = patches.evidence(F)
        lab = patches.shoots_from(P)
        self.assertEqual(len(set(lab[0:10].tolist()) | set(lab[20:30].tolist())), 1)   # copy joined its shoot
        self.assertNotEqual(lab[10], lab[30])                                          # a month apart
        self.assertNotEqual(lab[0], lab[10])

    def test_merge_indistinct_no_snowball(self):
        """A chain of slightly shifted clusters must not roll into one."""
        import numpy as np
        rng = np.random.default_rng(1)
        X, lab = [], []
        d = rng.normal(size=16)
        for k in range(12):                       # each next cluster a bit further along one direction
            c = rng.normal(size=16) * 0.3 + d * k * 0.35
            X.append(c + 0.15 * rng.normal(size=(10, 16)))
            lab += [k] * 10
        X = patches._unit_rows(np.concatenate(X))
        out = patches.merge_indistinct(X, np.array(lab))
        self.assertGreaterEqual(len(set(out.tolist())), 6)


if __name__ == "__main__":
    unittest.main()


class NoChains(unittest.TestCase):
    """Grouping helpers must not join A and Z through a chain A~B~…~Z (first real v4 run: one "shoot" of
    1205 saved pictures, one "thing" of exactly the size cap)."""

    def test_split_chains_cuts_a_path_but_keeps_a_dense_group(self):
        import numpy as np
        n = 16
        P = np.full((n, n), 0.05)
        for i in range(9):                          # a chain 0-1-…-9: neighbours sure, ends unrelated
            P[i, i + 1] = P[i + 1, i] = 0.9
        P[10:, 10:] = 0.8                           # a real group 10…15: every pair likely together
        np.fill_diagonal(P, 1.0)
        lab = np.array([0] * 10 + [1] * 6)
        out, cut = patches.split_chains(P, lab)
        self.assertEqual(cut, 1)
        self.assertEqual(len(set(out[10:])), 1)                    # the dense group is untouched
        self.assertGreater(len(set(out[:10].tolist())), 1)         # the chain is cut

    def test_strict_groups_needs_every_pair(self):
        import numpy as np
        D = np.array([[0, .5, 2], [.5, 0, .5], [2, .5, 0]], float)   # A~B, B~C, but A and C far apart
        g = patches.strict_groups(D, 1.0)
        self.assertNotEqual(g[0], g[2])
