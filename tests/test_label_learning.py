"""Temporary archive baseline and Stage 5 proposals via the normal archive entry points."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from skrynia import checks, db, decisions, fusion, process, web
from skrynia.config import Config


class LabelLearning(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cfg = Config(Path(tmp.name))
        self.con = db.open_db(self.cfg)
        self.addCleanup(self.con.close)
        self.app = web.App(self.cfg)
        self.app._tl.session = "stage-five"
        self.ids = [f"{i:064x}" for i in range(6)]
        with self.con:
            self.con.executemany("INSERT INTO files(id,size,added_at,kind) VALUES(?,1,?,'image')",
                                 ((fid, db.now()) for fid in self.ids))

    def mark(self, i, lid, sign=1, **extra):
        self.app.mark(self.con, {"f": [self.ids[i]], "label_id": [str(lid)], "sign": [str(sign)], **extra})

    def test_upgrade_marks_every_old_assignment_without_removing_it(self):
        path = self.cfg.data / "previous.sqlite"
        old = db.connect(path)
        self.addCleanup(old.close)
        db.migrate(old, target=5)
        fid = self.ids[0]
        with old:
            old.execute("INSERT INTO users(id,name,role,created_at) VALUES(1,'я','admin',?)", (db.now(),))
            old.execute("INSERT INTO files(id,size,added_at) VALUES(?,1,?)", (fid, db.now()))
            old.execute("""INSERT INTO legacy_labels(id,type,name,created_at,author)
                           VALUES(1,'tag','Таня',?,1)""", (db.now(),))
            old.execute("""INSERT INTO legacy_file_labels(file_id,label_id,source,solid,confidence,
                           created_at,updated_at,statement_source) VALUES(?,1,'user',1,.9,?,?,'confirmed')""",
                        (fid, db.now(), db.now()))
            old.execute("INSERT INTO meta VALUES('fusion_same_thing','{}')")
            old.execute("""INSERT INTO decisions(at,user_id,action,files,labels,answered_proposal,confidence,
                           evidence,versions,unanswered,details)
                           VALUES(?,1,'confirm',?,'[1]',1,.8,'{}','{}','[]','{}')""",
                        (db.now(), db.dumps([fid])))
        db.migrate(old, allow_labels=True)
        self.assertFalse(fusion.SAME_THING.load(old)[0].user_labels)
        self.assertEqual(old.execute("SELECT sign,attribution FROM label_statements").fetchone()[:], (1, "historical"))
        self.assertEqual(old.execute("SELECT attribution FROM file_labels").fetchone()[0], "historical")
        self.assertFalse(old.execute("SELECT 1 FROM meta WHERE key='fusion_same_thing'").fetchone())
        self.app.mark(old, {"f": [fid], "label_id": ["1"], "review_old": ["1"]})
        db.migrate(old, allow_labels=True)
        self.assertTrue(fusion.SAME_THING.load(old)[0].user_labels)
        self.assertEqual(old.execute("SELECT source,attribution FROM file_labels").fetchone()[:],
                         ("confirmed", "user"))

    def test_tanya_rejection_and_new_label_reach_neighbours_without_applying(self):
        old = db.label_id(self.con, "tag", "Таня")
        new = db.label_id(self.con, "tag", "Таня фотограф")
        with self.con:
            for fid in self.ids:
                db.assign(self.con, fid, old, "user", confidence=.9, attribution="historical")
        self.mark(0, old, -1)
        self.mark(0, new)
        pairs = [(0, i) for i in range(1, 6)]
        with patch.object(fusion.Question, "affinities", return_value=(None, pairs, [.96] * 5, .5)):
            checks.user_marks(self.con)
        proposals = self.con.execute("SELECT file_id,label_id,sign FROM label_suggestions").fetchall()
        self.assertEqual({tuple(r) for r in proposals},
                         {(fid, lid, sign) for fid in self.ids[1:] for lid, sign in ((old, -1), (new, 1))})
        self.assertEqual(self.con.execute("SELECT COUNT(*) FROM trusted_label_statements").fetchone()[0], 2)
        self.assertFalse(self.con.execute("SELECT 1 FROM label_statements WHERE label_id=? AND file_id<>?",
                                          (new, self.ids[0])).fetchone())
        page = self.app.service(self.con, {}, db.UNCERTAIN)
        self.assertIn("Уточнити мітки", page)
        questions = checks.questions(self.con, "stage-five", set())
        self.assertEqual(len(questions), 3)
        first = questions[0]
        self.app.mark(self.con, {"f": first["files"], "label_id": [str(first["labels"][0])],
                                 "sign": [str(first["sign"])]})
        next_items = checks.questions(self.con, "stage-five", set())
        self.assertEqual(len(next_items), 2)
        self.assertEqual({(q["files"][0], q["labels"][0]) for q in next_items},
                         {(q["files"][0], q["labels"][0]) for q in questions[1:]})
        self.assertTrue(checks.feedback(self.con)[first["labels"][0]])
        with self.con:
            decisions.show(self.con, "stage-five", first["files"], first["labels"], "membership", .99)
        self.assertEqual(checks.questions(self.con, "stage-five", set()), next_items)
        self.app._tl.session = "another-session"
        second = next_items[0]
        self.app.mark(self.con, {"f": second["files"], "label_id": [str(second["labels"][0])],
                                 "sign": [str(second["sign"])]})
        self.assertEqual(checks.questions(self.con, "stage-five", set()), next_items[1:])

    def test_derived_labels_are_searchable_and_have_no_training_vote(self):
        parent = db.label_id(self.con, "tag", "byLEUS")
        child = db.label_id(self.con, "tag", "Шрайк червоний", extra={"part_of": parent})
        fid = self.ids[0]
        with self.con:
            process.index_search(self.con, fid, "bag.jpg", "", "")
        self.mark(0, child)
        self.assertEqual(self.con.execute("SELECT model,attribution FROM label_statements WHERE label_id=?",
                                          (parent,)).fetchone()[:], (checks.DERIVED, "archive"))
        self.assertIn("byLEUS", self.con.execute("SELECT labels FROM search WHERE file_id=?", (fid,)).fetchone()[0])
        record = next(f for f in fusion.SAME_THING.load(self.con) if f.id == fid)
        self.assertEqual(len(record.user_labels), 1)
        self.mark(0, child, -1)
        self.assertNotIn("byLEUS", self.con.execute("SELECT labels FROM search WHERE file_id=?", (fid,)).fetchone()[0])

    def test_duplicate_copies_and_undo_do_not_certify_old_memberships(self):
        lid = db.label_id(self.con, "tag", "Вуді")
        with self.con:
            db.assign(self.con, self.ids[0], lid, "user", attribution="historical")
        form = {"f": [self.ids[0]], "label_id": [str(lid)]}
        self.app.drop(self.con, form)
        self.app.undrop(self.con, {**form, "was": ["1"]})
        with self.con:
            # Older archives retain derived evidence from the former duplicate cleanup.
            db.assign(self.con, self.ids[1], lid, "model", model="dedupe-label",
                      value={"from": self.ids[0]}, attribution="historical")
        rows = self.con.execute("SELECT source,attribution FROM label_statements ORDER BY file_id").fetchall()
        self.assertEqual([tuple(r) for r in rows], [("user", "historical"), ("model", "historical")])
        self.assertFalse(self.con.execute("SELECT 1 FROM trusted_label_statements").fetchone())

    def test_trust_lowers_when_independent_archive_evidence_disagrees(self):
        self.assertAlmostEqual(checks.learn_trust([]), .9)
        self.assertLess(checks.learn_trust([(.05, True, 1)] * 5), .9)
        self.assertGreater(checks.learn_trust([(.95, True, 1)] * 5), .9)
