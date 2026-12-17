"""Regression checks for the same-thing question and its review entry point."""

import tempfile
import unittest
from pathlib import Path

import numpy as np

from skrynia import db, fusion, graphs, web
from skrynia.config import Config
from skrynia.facts import Facts
from tests import bench_things


class Things(unittest.TestCase):
    def test_two_variants_match_across_months_without_duplicate_frames(self):
        records, truth, variants = bench_things.make()
        groups, model, pairs = fusion.SAME_THING.analyse(records)
        self.assertEqual(bench_things.scenario_scores(groups, truth, variants), (1.0, 1.0, 10))
        for item in (0, 1):
            self.assertIn(set(range(item * 10, item * 10 + 10)), [set(group) for group in groups])
        self.assertTrue(any(b - a == 5 for a, b in pairs if b < 10))
        self.assertTrue(any(isinstance(g, graphs.Time) for g in model.graphs))

    def test_one_narrowest_label_even_with_two_endorsed_parents(self):
        primary = frozenset({"brand", "bag", "red"})
        records = [Facts(user_labels=primary), Facts(user_labels=primary)]
        records += [Facts(user_labels=frozenset({"brand"})) for _ in range(9)]
        records += [Facts(user_labels=frozenset()) for _ in range(50)]
        graph = graphs.SharedLabels({"red": ["bag"], "bag": ["brand"]})
        graph.prepare(records)
        self.assertEqual(graph.witness(*records[:2]), "red")
        narrowed = graph.level(*records[:2])
        self.assertEqual(narrowed, graph.level(Facts(user_labels={"red"}), Facts(user_labels={"red"})))
        self.assertLess(narrowed, graph.level(Facts(user_labels={"brand"}), Facts(user_labels={"brand"})))
        self.assertIsNone(graph.level(records[0], records[-1]))

    def test_training_excludes_own_pairs_even_in_overlapping_sessions(self):
        records, _, _ = bench_things.make(things=9)
        question = fusion.SAME_THING
        voters = question.graphs()
        rules = question.candidates(records, voters)
        # Deliberately duplicate candidate ownership so the normal disjoint reservation
        # cannot be the reason the learner avoids the graph's own input.
        overlap = set(sorted(rules["labels"])[:8])
        rules["look"].update(overlap)
        trace = []
        pairs = sorted(set().union(*rules.values()))
        fusion.learn(records, pairs, graphs=voters, by_rule=rules, trace=trace, question=question)
        training = trace[0]["training"]
        self.assertNotIn("вигляд", training["look"])
        self.assertNotIn("спільні мітки", training["labels"])
        self.assertEqual(training["look"]["спільні мітки"], len(rules["look"] - rules["labels"]))
        self.assertEqual(training["labels"]["вигляд"], len(rules["labels"] - rules["look"]))

    def test_review_uses_canonical_endorsements_and_keeps_outings(self):
        with tempfile.TemporaryDirectory() as directory:
            cfg = Config(Path(directory))
            con = db.open_db(cfg)
            self.addCleanup(con.close)
            ids = [f"{k:064x}" for k in range(3)]
            now = db.now()
            with con:
                for k, fid in enumerate(ids):
                    con.execute("""INSERT INTO files(id,size,taken_at,date_source,added_at,kind,sensitive)
                                   VALUES(?,1,?,'exif',?,'image',?)""",
                                (fid, ("2026-05-01", "2026-12-01", "2026-12-02")[k], now, k == 2))
                lid = db.label_id(con, "tag", "Шрайк", author=1)
                extra = db.label_id(con, "tag", "Лише пропозиція")
                db.assign(con, ids[0], lid, "user", confidence=.9, attribution="user")
                db.assign(con, ids[1], lid, "user", confidence=.9, statement_source="confirmed", attribution="user")
                db.assign(con, ids[1], extra, "model", model="suggest", confidence=.9)
                db.assign(con, ids[2], lid, "user", confidence=.9)
                con.execute("INSERT INTO meta(key,value) VALUES('fusion_events','{}')")
            records = fusion.SAME_THING.load(con)
            self.assertEqual([f.id for f in records], ids[:2])
            self.assertEqual(records[0].user_labels, records[1].user_labels)
            self.assertEqual(len(records[1].user_labels), 1)
            app = web.App(cfg)
            page = app.fusion(con, {"mode": ["thing"]})
            self.assertIn("Та сама річ", page)
            self.assertNotIn(ids[2], page)
            self.assertEqual(con.execute("SELECT value FROM meta WHERE key='fusion_events'").fetchone()[0], "{}")
            self.assertTrue(con.execute("SELECT 1 FROM meta WHERE key='fusion_same_thing'").fetchone())

    def test_explanations_sample_large_pair_sets(self):
        F = [Facts() for _ in range(20_000)]
        g = graphs.Colour()
        m = fusion.Model([g], [np.ones(3) / 3], [np.ones(3) / 3], .1, 0, 0)
        self.assertEqual(fusion.explain(F, list(range(len(F))), None, m, max_pairs=50)["pairs"], 50)
