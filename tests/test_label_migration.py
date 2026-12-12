"""Exercise a pre-UUID archive, including the review gate and retained backup."""

import json
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from unittest.mock import patch
from uuid import UUID

from skrynia import db, label_migration, label_schema, progress, tree, web
from skrynia.config import Config


class LabelMigration(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.cfg = Config(Path(tmp.name))
        with closing(db.connect(self.cfg.db_path)) as con:
            db.migrate(con, target=4)
            with con:
                con.execute("INSERT INTO users VALUES(1, NULL, 'я', 'admin', '2020-01-01')")
                self.photo = "a" * 64
                self.removed = "b" * 64
                con.executemany("INSERT INTO files(id,size,added_at) VALUES(?,1,'2020-01-01')",
                                [(self.photo,), (self.removed,)])
                labels = [
                    (1, "tag", "Сумки", 0, {}),
                    (2, "tag", "Шрайк", 0, {"kind": "виріб", "part_of": 1, "sensitive": True}),
                    (3, "event", "У кавʼярні", 0, {"start": "2020-01-01", "end": "2020-01-02"}),
                    (4, "event", "Друга зала", 3, {"start": "2020-01-01"}),
                    (5, "service", "Чутливе", 0, {}),
                ]
                con.executemany("INSERT INTO labels VALUES(?,?,?,?, '2020-01-01',?)",
                                [(i, t, n, p, db.dumps(ex)) for i, t, n, p, ex in labels])
                rows = [
                    (self.photo, 2, "user", "", 1, .9, 1),
                    (self.removed, 2, "user", "", -1, .9, 1),
                    (self.photo, 2, "model", "suggest", 1, .82, 0),
                    (self.photo, 3, "model", "events-v1", 1, 1, 0),
                    (self.photo, 4, "model", "events-v1", 1, 1, 0),
                    (self.removed, 3, "user", "", -1, 0, 1),
                    (self.photo, 5, "signal", "", 1, 1, 0),
                    (self.photo, 5, "model", "", 1, 1, 0),
                ]
                con.executemany("""INSERT INTO file_labels(file_id,label_id,source,model,sign,confidence,solid,created_at,updated_at)
                                   VALUES(?,?,?,?,?,?,?,'2020-01-01','2020-01-02')""", rows)
                con.execute("""INSERT INTO decisions(at,user_id,action,files,labels,answered_proposal,confidence,evidence,
                               versions,unanswered,details) VALUES('2020-01-02',1,'confirm',?,'[2]',1,.82,'{}','{}','[]','{}')""",
                            (db.dumps([self.photo]),))
                con.executemany("INSERT INTO journal(at,user_id,action,entity,entity_id,data) VALUES('2020-01-01',1,?,?,?,?)",
                                [("part-of", "label", "2", '{"ціле":1}'),
                                 ("delete-label", "label", "42", '{"name":"Стара мітка"}')])
                con.executemany("INSERT INTO meta VALUES(?,?)", [("labels_distinct", "[[1,2]]"),
                                                                 ("dismissed_events", db.dumps([[self.removed]]))])

    def test_preview_reports_counts_without_migrating_the_original(self):
        with self.assertRaises(db.LabelMigrationRequired):
            db.open_db(self.cfg)
        report, backup = label_migration.run(self.cfg.db_path)
        self.assertIsNone(backup)
        self.assertEqual(report, {"files": 2, "migrated_labels": 5, "file_labels": 8,
                                  "user_statements": 0, "user_rejections": 0, "earlier_statements": 3,
                                  "earlier_rejections": 2, "links": 6,
                                  "journal_entries": 2, "decisions": 1})
        with closing(db.connect(self.cfg.db_path)) as con:
            self.assertEqual(db.schema_version(con), 4)
            self.assertEqual(con.execute("SELECT count(*) FROM file_labels").fetchone()[0], 8)

    def test_preview_numbers_every_step_it_reports(self):
        lines = []
        label_migration.run(self.cfg.db_path, progress=progress.Progress(lines.append))
        starts = [line for line in lines if line.startswith("[")]
        total = 1 + db.migration_steps(4) + label_migration.REPORT_STEPS
        self.assertEqual(starts[0], f"[1/{total}] " + starts[0].split("] ", 1)[1])
        self.assertTrue(starts[-1].startswith(f"[{total}/{total}] "))
        self.assertEqual(len(starts), total)
        self.assertEqual(sum("готово за" in line for line in lines), total)

    def test_heartbeat_names_the_running_step(self):
        lines = []
        ticks = iter(range(0, 10_000, 30))
        steps = progress.Progress(lines.append, clock=lambda: next(ticks))
        with closing(db.connect(self.cfg.db_path)) as con:
            with steps.step("довгий запит", con):
                con.execute("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<300000) "
                            "SELECT count(*) FROM n").fetchone()
        self.assertTrue(any("ще триває «довгий запит»" in line for line in lines))

    def test_one_legacy_change_touches_one_membership(self):
        with closing(db.connect(self.cfg.db_path)) as source:
            db.migrate(source, allow_labels=True, target=7)
        with closing(db.connect(self.cfg.db_path)) as con:
            with con:
                con.executemany("INSERT INTO files(id,size,added_at) VALUES(?,1,'2020-01-01')",
                                [(f"{i:064x}",) for i in range(2000)])
                con.executemany("""INSERT INTO legacy_file_labels(file_id,label_id,source,model,created_at,updated_at)
                                   VALUES(?,1,'signal','exif','2020-01-01','2020-01-01')""",
                                [(f"{i:064x}",) for i in range(2000)])
            before = con.execute("SELECT COUNT(*) FROM file_labels").fetchone()[0]
            ops = []
            con.set_progress_handler(lambda: ops.append(1) and 0, 100)
            with con:
                con.execute("UPDATE legacy_file_labels SET attribution='historical' WHERE file_id=? AND label_id=1",
                            (f"{0:064x}",))
            con.set_progress_handler(None, 0)
            # A scan of all 2000 rows per trigger costs tens of thousands of instructions.
            self.assertLess(len(ops) * 100, 10_000)
            with con:
                con.execute("DELETE FROM legacy_file_labels WHERE file_id=? AND label_id=1", (f"{1:064x}",))
            self.assertEqual(con.execute("SELECT COUNT(*) FROM file_labels").fetchone()[0], before - 1)
            self.assertEqual(con.execute("SELECT attribution FROM file_labels WHERE file_id=? AND label_id=?",
                                         (f"{0:064x}", con.execute("SELECT id FROM label_identifiers WHERE legacy_id=1")
                                          .fetchone()[0])).fetchone()[0], "historical")

    def test_schema_7_repairs_views_of_an_archive_migrated_before_the_fix(self):
        with closing(db.connect(self.cfg.db_path)) as con:
            db.migrate(con, allow_labels=True, target=6)
            with con:
                for name in ("legacy_membership_projection",):
                    sql = con.execute("SELECT sql FROM sqlite_master WHERE name=?", (name,)).fetchone()[0]
                    con.execute(f"DROP VIEW {name}")
                    con.execute(sql.replace("lg.", "old.").replace("legacy_file_labels lg", "legacy_file_labels old"))
                con.execute("DELETE FROM legacy_file_labels WHERE file_id=? AND label_id=3", (self.photo,))
            self.assertEqual(con.execute("SELECT COUNT(*) FROM file_labels").fetchone()[0], 0)
        with closing(db.connect(self.cfg.db_path)) as con:
            db.migrate(con, allow_labels=True, target=7)
            self.assertEqual(db.schema_version(con), 7)
            self.assertNotIn("old.", con.execute(
                "SELECT sql FROM sqlite_master WHERE name='legacy_membership_projection'").fetchone()[0])
            self.assertEqual(con.execute("SELECT COUNT(*) FROM file_labels").fetchone()[0], 7)

    def test_failed_validation_rolls_back_the_working_copy(self):
        with patch.object(label_migration, "_report", side_effect=ValueError("validation failed")):
            with self.assertRaisesRegex(ValueError, "validation failed"):
                label_migration.run(self.cfg.db_path, apply=True)
        with closing(db.connect(self.cfg.db_path)) as con:
            self.assertEqual(db.schema_version(con), 4)
            self.assertEqual(con.execute("SELECT COUNT(*) FROM labels").fetchone()[0], 5)
        self.assertEqual(len(list(self.cfg.data.glob("*.before-labels-*.sqlite"))), 1)

    def test_apply_preserves_links_provenance_and_history(self):
        _, backup = label_migration.run(self.cfg.db_path, apply=True)
        self.assertTrue(backup.is_file())
        with closing(db.connect(backup)) as old:
            self.assertEqual(db.schema_version(old), 4)
        with closing(db.open_db(self.cfg)) as con:
            ids = {r[0]: r[1] for r in con.execute("SELECT legacy_id,id FROM label_identifiers")}
            self.assertTrue(all(UUID(v).version == 4 for v in ids.values()))
            self.assertEqual([tuple(r) for r in con.execute(
                "SELECT source,value,confidence FROM file_labels WHERE user_id=1 AND file_id=?",
                (self.photo,))], [("confirmed", .9, .9)])
            self.assertEqual(con.execute(
                "SELECT COUNT(*) FROM file_labels WHERE user_id=1 AND value<0").fetchone()[0], 2)
            self.assertEqual(tuple(con.execute(
                "SELECT source,direction,confirmed FROM label_links WHERE from_id=? AND to_id=?",
                (ids[2], ids[1])).fetchone()), ("user", "from_to", 1))
            self.assertEqual(con.execute("SELECT properties FROM labels WHERE id=?", (ids[3],)).fetchone()[0],
                             '{"start":"2020-01-01","end":"2020-01-02"}')
            self.assertEqual(json.loads(con.execute("SELECT label_refs FROM journal WHERE id=1").fetchone()[0]),
                             [ids[2], ids[1]])
            self.assertEqual(json.loads(con.execute("SELECT label_refs FROM journal WHERE id=2").fetchone()[0]),
                             [ids[42]])
            self.assertEqual(json.loads(con.execute("SELECT label_uuids FROM decisions WHERE id=1").fetchone()[0]),
                             [ids[2]])
            self.assertEqual(json.loads(con.execute(
                "SELECT value FROM meta WHERE key='labels_distinct_uuid'").fetchone()[0]), [[ids[1], ids[2]]])
            self.assertEqual(json.loads(con.execute(
                "SELECT value FROM meta WHERE key='dismissed_events_uuid'").fetchone()[0]), [[self.removed]])
            self.assertEqual(tree.slices(con)["Речі"]["Вироби"][0]["id"], ids[2])
            for query in ("Shrike", "Шрйак"):
                self.assertEqual(label_schema.search(con, query)[0]["id"], ids[2])

            app = web.App(self.cfg)
            app.rename(con, {"id": ["2"], "name": ["Шрайк червоний"]})
            self.assertEqual(label_schema.search(con, "Shrike")[0]["id"], ids[2])
            app.drop(con, {"label_id": ["2"], "f": [self.photo]})
            self.assertEqual(tuple(con.execute(
                "SELECT source,value FROM file_labels WHERE label_id=? AND user_id=1 AND file_id=?",
                (ids[2], self.photo)).fetchone()), ("set", -.9))
            new = db.label_id(con, "tag", "Нова", author=1)
            self.assertEqual(UUID(new).version, 4)
            self.assertIsNone(con.execute("SELECT legacy_id FROM label_identifiers WHERE id=?", (new,)).fetchone())
            db.assign(con, self.photo, new, "user", attribution="user")
            self.assertEqual(con.execute("SELECT label_id FROM file_labels WHERE label_id=?", (new,)).fetchone()[0], new)
            self.assertFalse(con.execute("SELECT 1 FROM sqlite_schema WHERE name IN ('legacy_labels','legacy_file_labels')").fetchone())
            con.commit()
        _, second_backup = label_migration.run(self.cfg.db_path, apply=True)
        self.assertIsNone(second_backup)

    def test_schema_seven_queue_and_open_question_keep_the_same_label(self):
        with closing(db.connect(self.cfg.db_path)) as con:
            db.migrate(con, target=7, allow_labels=True)
            with con:
                ident = con.execute("SELECT id FROM label_identifiers WHERE legacy_id=2").fetchone()[0]
                db.enqueue(con, "recheck", label=2)
                evidence = {"files": [self.photo], "labels": [2], "kind": "membership", "confidence": .82}
                con.execute("INSERT INTO decision_proposals VALUES('session','old',?,0)", (db.dumps(evidence),))
                con.execute("INSERT INTO label_suggestions VALUES(?,2,1,.82,.5,1,'[]')", (self.photo,))
        label_migration.run(self.cfg.db_path, apply=True)
        with closing(db.connect(self.cfg.db_path)) as con:
            self.assertEqual(con.execute("SELECT label_id FROM tasks WHERE kind='recheck'").fetchone()[0], ident)
            self.assertEqual(con.execute("SELECT label_id FROM label_suggestions").fetchone()[0], ident)
            target, stored = con.execute("SELECT target,evidence FROM decision_proposals").fetchone()
            self.assertEqual(json.loads(target), [[self.photo], [ident], "membership"])
            self.assertEqual(json.loads(stored), {**evidence, "labels": [ident]})

    def test_shared_uuid_has_independent_names_and_private_labels_have_independent_ids(self):
        label_migration.run(self.cfg.db_path, apply=True)
        with closing(db.open_db(self.cfg)) as con, con:
            con.execute("INSERT INTO users VALUES(2,NULL,'друг','admin','2020-01-01')")
            shared = db.label_id(con, "tag", "Album", author=1, space_level="shared")
            self.assertEqual(shared, db.label_id(con, "tag", "Album", author=2, space_level="shared"))
            label_schema.set_personal_name(con, shared, 1, "Колекція")
            self.assertEqual(label_schema.search(con, "Колекція")[0]["id"], shared)
            self.assertFalse(label_schema.search(con, "Колекція", user_id=2))
            self.assertEqual(label_schema.search(con, "Album", user_id=2)[0]["id"], shared)
            private = [db.label_id(con, "tag", "Особисте фото", author=u) for u in (1, 2)]
            self.assertNotEqual(*private)
            for user, ident in enumerate(private, 1):
                self.assertEqual([r["id"] for r in label_schema.search(con, "Особисте фото", user_id=user)], [ident])

    def test_schema_eight_rename_snapshot_only_retains_members_seen_at_rename(self):
        with closing(db.connect(self.cfg.db_path)) as con:
            db.migrate(con, target=8, allow_labels=True)
            lid = label_schema.existing_id(con, 3)
            app = web.App(self.cfg)
            app.rename(con, {"id":[lid], "name":["Наша кав’ярня"]})
            with con:
                late = "c"*64
                con.execute("INSERT INTO files(id,size,added_at) VALUES(?,1,?)", (late, db.now()))
                db.assign(con, late, lid, "model", model="events-v1")
                app.decision(con).record("set", files=[self.photo], labels=[label_schema.existing_id(con, 2)],
                                         details={"adopted_from":lid})
            db.migrate(con)
            self.assertEqual(con.execute("SELECT file_id FROM previously_adopted_events WHERE label_id=?", (lid,)).fetchone()[0], self.photo)
            self.assertEqual([r[0] for r in con.execute("SELECT file_id FROM event_candidates WHERE label_id=?", (lid,))], [late])
            self.assertEqual({tuple(r) for r in con.execute("SELECT file_id,sign FROM applied_statements WHERE label_id=?", (lid,))},
                             {(self.photo,1), (self.removed,-1)})
