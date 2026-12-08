"""Fusion of graphs (docs/fusion-graph.md) on a small synthetic archive with a known answer."""

import unittest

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

    def test_unknown_is_no_vote(self):
        from skrynia.facts import Facts
        a = Facts(id="a", ext="jpg", folders=["x"], paths=["x/1.jpg"], names=["1.jpg"], seqs=[])
        b = Facts(id="b", ext="jpg", folders=["x"], paths=["x/2.jpg"], names=["2.jpg"], seqs=[])
        self.assertIsNone(G.Time().level(a, b))       # no dates → time says nothing
        self.assertIsNone(G.Place().level(a, b))      # no GPS → nothing
        self.assertEqual(G.Location().level(a, b), 1)


if __name__ == "__main__":
    unittest.main()
