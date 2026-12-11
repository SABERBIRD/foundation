"""Stage 1 regressions exercised through the application and the fused recount."""

import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from skrynia import checks, db, decisions, events, fusion, graphs, process, web
from skrynia.config import Config


class Decisions(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        cfg = Config(Path(tmp.name))
        self.con = db.open_db(cfg)
        self.addCleanup(self.con.close)
        self.app = web.App(cfg)
        self.app._tl.session = "test-session"
        self.a, self.b, self.c, self.d = (ch * 64 for ch in "abcd")
        for fid in (self.a, self.b, self.c, self.d):
            self.con.execute("""INSERT INTO files(id,size,kind,taken_at,date_source,added_at,extra)
                                VALUES(?,1,'image','2020-01-01T12:00:00','exif',?,'{"date_reliability":1}')""",
                             (fid, db.now()))
        self.con.commit()

    def recount(self, *members):
        with patch.object(fusion, "events", return_value={"groups": [list(members)], "sessions": [[0]]}):
            with self.con:
                events.regroup_fused(self.con)

    def test_emptied_event_matches_when_only_other_versions_return(self):
        self.recount(self.a, self.b)
        lid = self.con.execute("SELECT id FROM legacy_labels WHERE type='event'").fetchone()[0]
        self.app.drop(self.con, {"label_id": [str(lid)], "f": [self.a, self.b]})
        for original, version in ((self.a, self.c), (self.b, self.d)):
            group = db.label_id(self.con, "similar", version)
            db.assign(self.con, original, group, "model")
            db.assign(self.con, version, group, "model")
            self.con.execute("UPDATE files SET trashed_at=?, extra=? WHERE id=?",
                             (db.now(), db.dumps({"dedupe": {"лишено": version}}), original))
        self.recount(self.c, self.d)
        self.recount(self.c, self.d)
        self.assertEqual([r[0] for r in self.con.execute("SELECT id FROM legacy_labels WHERE type='event'")], [lid])
        self.assertEqual({tuple(r) for r in self.con.execute(
            "SELECT file_id, sign FROM legacy_file_labels WHERE label_id=?", (lid,))},
            {(self.a, -1), (self.b, -1)})
        self.assertNotIn(f'/label/{lid}', self.app.events_list(self.con))

    def test_recount_keeps_event_uuid_name_and_rejection_when_members_change(self):
        self.recount(self.a, self.b)
        lid = self.con.execute("SELECT id FROM legacy_labels WHERE type='event'").fetchone()[0]
        ident = self.con.execute("SELECT id FROM label_identifiers WHERE legacy_id=?", (lid,)).fetchone()[0]
        self.app.rename(self.con, {"id": [str(lid)], "name": ["Зйомка біля кафе"]})
        self.app.drop(self.con, {"label_id": [str(lid)], "f": [self.a]})
        self.recount(self.a, self.b, self.c)
        self.assertEqual(self.con.execute("SELECT name FROM labels WHERE id=?", (ident,)).fetchone()[0],
                         "Зйомка біля кафе")
        self.assertEqual({tuple(row) for row in self.con.execute(
            "SELECT file_id,sign FROM legacy_file_labels WHERE label_id=?", (lid,))},
            {(self.a, -1), (self.b, 1), (self.c, 1)})

    def test_event_answer_keeps_the_votes_against_the_other_members(self):
        self.recount(self.a, self.b)
        lid = self.con.execute("SELECT id FROM legacy_labels WHERE type='event'").fetchone()[0]
        weights = [{"graph": graph.name, "level": level, "m": 0.5, "u": 0.5}
                   for graph in graphs.EVENT_GRAPHS for level in graph.levels]
        self.con.execute("UPDATE meta SET value=? WHERE key='fusion_events'",
                         (db.dumps({"weights": weights, "prior": 0.2}),))
        self.con.commit()
        self.app.drop(self.con, {"label_id": [str(lid)], "f": [self.a]})
        row = self.con.execute("SELECT * FROM decisions").fetchone()
        evidence = json.loads(row["evidence"])["files"][0]["graphs"]
        self.assertEqual(evidence["pairs"], 1)
        self.assertEqual(evidence["p_avg"], 0.2)
        self.assertTrue(json.loads(row["versions"])["fusion"])

    def test_failed_recount_is_rolled_back_and_reported(self):
        def partial(con):
            db.label_id(con, "event", "Partial")
            raise RuntimeError("recount failed")

        messages = []
        with patch.object(events, "regroup_fused", side_effect=partial), patch.object(events, "regroup", create=True) as old:
            result = process.finish(self.con, messages.append)
        old.assert_not_called()
        self.assertIn("recount failed", result["events"]["error"])
        self.assertTrue(any("recount failed" in msg for msg in messages))
        self.assertFalse(self.con.execute("SELECT 1 FROM legacy_labels WHERE type='event'").fetchone())
        self.assertEqual(json.loads(self.con.execute(
            "SELECT data FROM journal WHERE action='events-error'").fetchone()[0]), {"error": "recount failed"})

    def test_label_actions_preserve_proposal_evidence(self):
        parent = db.label_id(self.con, "tag", "Сумки")
        child = db.label_id(self.con, "tag", "Вуді", extra={"part_of": parent})
        db.assign(self.con, self.a, child, "model", model="suggest", confidence=0.81)
        decisions.show(self.con, "test-session", [self.a], [child], "membership", 0.8)
        decisions.show(self.con, "test-session", [self.b], [child], "membership", 0.7)
        self.con.commit()
        form = {"label_id": [str(child)], "f": [self.a]}
        self.app.mark(self.con, form)
        with self.con:
            checks.derive(self.con)
        self.assertEqual(tuple(self.con.execute(
            "SELECT source, model FROM legacy_file_labels WHERE label_id=?", (parent,)).fetchone()),
            ("model", checks.DERIVED))
        self.app.unmark(self.con, form)
        self.app.rename(self.con, {"id": [str(child)], "name": ["Вуді червоний"]})
        self.app.merge(self.con, {"id": [str(child)], "into": ["Сумки"]})
        rows = self.con.execute("SELECT * FROM decisions ORDER BY id").fetchall()
        self.assertEqual([r["action"] for r in rows], ["confirm", "remove", "rename", "merge"])
        self.assertEqual(rows[0]["confidence"], 0.8)
        self.assertEqual(json.loads(rows[0]["evidence"])["files"][0]["confidence"], 0.81)
        self.assertEqual(json.loads(rows[0]["unanswered"])[0]["files"], [self.b])
        self.assertEqual(json.loads(rows[2]["evidence"])["labels"][0]["name"], "Вуді")
