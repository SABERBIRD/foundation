"""Fusion of graphs (docs/fusion-graph.md) on a small synthetic archive with a known answer."""

import unittest

import numpy as np

from skrynia import fusion, graphs as G
from tests import bench_fusion as B


class Fusion(unittest.TestCase):
    def test_learns_and_groups_without_marks(self):
        F, truth = B.make(60)
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, L = fusion.learn(F, pairs, by_rule=by_rule)
        gs = fusion.groups(F, pairs, model.score(L), model)
        prec, rec = B.pair_scores(gs, truth)
        self.assertGreater(prec, 0.95)
        self.assertGreater(rec, 0.6)
        # the dump folder of unrelated saved pictures does not become one event
        self.assertLess(max(len(g) for g in gs), 60)

    def test_no_vote_is_absolute(self):
        F, _ = B.make(40)
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, _ = fusion.learn(F, pairs, by_rule=by_rule)
        import math
        bound = math.log((1 - fusion.EPS) / fusion.EPS) + 1e-6
        for w in model.weights():
            self.assertTrue(all(abs(x) <= bound for x in w))

    def test_explain_matches_grouping(self):
        """The page aid «чому окремо» rebuilds the model from its stored table and reports the very
        average P the grouping compares with 0.5."""
        F, _ = B.make(40)
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, L = fusion.learn(F, pairs, by_rule=by_rule)
        gs = [g for g in fusion.groups(F, pairs, model.score(L), model) if len(g) > 2]
        m2 = fusion.Model.from_table(model.table(), model.prior,
                                     params={g.name: g.params() for g in model.graphs})
        inside = fusion.explain(F, gs[0], None, m2)
        apart = fusion.explain(F, gs[0], gs[1], m2)
        self.assertGreaterEqual(inside["p_avg"], 0.5)
        self.assertLess(apart["p_avg"], 0.5)
        self.assertEqual(len(inside["graphs"]), len(model.graphs))

    def test_orientation_as_shown(self):
        """A phone frame stored lying with EXIF "rotate 90°" is vertical (user, 2026-12-08)."""
        import tempfile, os
        from PIL import Image
        from skrynia import images
        im = Image.new("RGB", (400, 300), (200, 30, 30))
        ex = im.getexif()
        ex[0x0112] = 6
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "a.jpg")
            im.save(p, exif=ex)
            info = images.analyze(p)
        self.assertEqual((info["width"], info["height"]), (300, 400))

    def test_unknown_camera_is_not_other_camera(self):
        """A shoot exported without a camera in EXIF is not "different cameras" (user's archive, 2026-12-08)."""
        from skrynia.facts import Facts
        a = Facts(id="a", t=100.0, t_src="exif", camera=None)
        b = Facts(id="b", t=130.0, t_src="exif", camera="Canon")
        c = Facts(id="c", t=130.0, t_src="exif", camera="Nikon")
        lv = G.Time().levels
        self.assertTrue(lv[G.Time().level(a, b)].startswith("камера невідома"))
        self.assertTrue(lv[G.Time().level(b, c)].startswith("різні камери"))

    def test_look_is_calibrated_on_random_pairs(self):
        F, truth = B.make(40)
        g = G.Look()
        g.prepare(F)
        self.assertIsNotNone(g.edges)
        self.assertEqual(g.edges, sorted(g.edges, reverse=True))
        # the same event looks alike far more often than random files
        same = [(i, j) for i in range(200) for j in range(i + 1, 200) if truth[i] == truth[j]
                and F[i].look is not None and F[j].look is not None]
        top = sum(1 for i, j in same if g.level(F[i], F[j]) <= 1) / len(same)
        self.assertGreater(top, 0.5)

    def test_rhythm_learns_the_pause_between_outings(self):
        """Pauses inside outings (seconds–minutes) and between them (days): the boundary falls between."""
        import random
        rnd = random.Random(1)
        ts, t = [], 0.0
        for _ in range(60):
            t += rnd.uniform(1, 10) * 86400
            for _ in range(rnd.randint(5, 30)):
                t += rnd.uniform(5, 600)
                ts.append(t)
        gap = fusion.rhythm(ts)
        self.assertGreater(gap, 15 * 60)
        self.assertLess(gap, 86400)

    def test_outings_join_parts_without_splitting_them(self):
        F, truth = B.make(60)
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, L = fusion.learn(F, pairs, by_rule=by_rule)
        gs = fusion.groups(F, pairs, model.score(L), model)
        outs, _ = fusion.sessions(F, gs)
        self.assertEqual(sorted(p for ps in outs for p in ps), list(range(len(gs))))   # every part once
        sess = [[i for p in ps for i in gs[p]] for ps in outs]
        prec, rec = B.pair_scores(sess, truth)
        self.assertGreater(prec, 0.95)
        self.assertGreaterEqual(rec, B.pair_scores(gs, truth)[1])

    def test_farther_never_votes_more_together(self):
        """User, 2026-12-08: "same camera, over a week" was learned +0.9 and glued months together."""
        v = fusion._non_increasing(np.array([2.4, 2.5, 1.9, 1.9, 1.8, 3.3, 1.1]), np.ones(7))
        self.assertTrue(all(v[i] >= v[i + 1] for i in range(len(v) - 1)))
        F, _ = B.make(40)
        by_rule = G.candidates(F, by_rule=True)
        pairs = sorted(set().union(*by_rule.values()))
        model, _ = fusion.learn(F, pairs, by_rule=by_rule)
        for c, g in enumerate(model.graphs):
            w = model.weights()[c]
            for run in g.monotone:
                r = list(run)
                self.assertTrue(all(w[r[i]] >= w[r[i + 1]] - 1e-6 for i in range(len(r) - 1)), g.name)

    def test_unknown_is_no_vote(self):
        from skrynia.facts import Facts
        a = Facts(id="a", ext="jpg", folders=["x"], paths=["x/1.jpg"], names=["1.jpg"], seqs=[])
        b = Facts(id="b", ext="jpg", folders=["x"], paths=["x/2.jpg"], names=["2.jpg"], seqs=[])
        self.assertIsNone(G.Time().level(a, b))       # no dates → time says nothing
        self.assertIsNone(G.Place().level(a, b))      # no GPS → nothing
        self.assertEqual(G.Location().level(a, b), 1)


if __name__ == "__main__":
    unittest.main()


class Outings(unittest.TestCase):
    def test_large_components_get_average_link_checks(self):
        class Scene:
            def level(self, a, b):
                return int(a // 12 != b // 12)

        class Model:
            graphs = (Scene(),)

            def score(self, levels):
                return np.where(levels[:, 0] == 0, .98, .02)

        files = list(range(96))
        chain = [(a, a + 1) for a in files[:-1]]
        groups = fusion.groups(files, chain, [.9] * len(chain), Model(), max_full=20)
        self.assertEqual(sorted(i for g in groups for i in g), files)
        self.assertTrue(all(len({i // 12 for i in group}) == 1 for group in groups), groups)

    def test_import_preserves_an_untouched_group(self):
        from skrynia.facts import Facts

        def file(name, seconds):
            return Facts(id=name, t=seconds, t_src="exif", camera="phone", paths=[], names=[])

        F = [file("a", 0), file("b", 30), file("c", 45),
             file("x", 30 * G.DAY), file("y", 30 * G.DAY + 30)]
        hashes = {f.id: fusion._fact_hash(f) for f in F}
        old = {"groups": [["a", "b"], ["x", "y"]],
               "fact_hashes": {k: v for k, v in hashes.items() if k != "c"}}
        graph = G.Time()
        u = np.ones(len(graph.levels))
        m = u.copy()
        m[0] = 10
        model = fusion.Model([graph], [m], [u], .4, 0, 0)
        trace = []
        groups = fusion.revisit_outings(F, old, model, hashes, trace)
        self.assertEqual({frozenset(F[i].id for i in g) for g in groups},
                         {frozenset("abc"), frozenset("xy")})
        self.assertEqual(trace[0]["files"], 3)
        self.assertEqual(trace[0]["groups"], 1)

    def test_matching_maximises_shared_files_across_competing_groups(self):
        from skrynia.events import _match_groups

        old = {10: set("abcdexyz"), 20: set("abcq")}
        self.assertEqual(_match_groups([set("abcdef"), set("xyz")], old), {0: 20, 1: 10})
