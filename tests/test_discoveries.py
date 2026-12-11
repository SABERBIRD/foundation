"""Regression coverage for mixed label kinds, review counts and previous entry points."""

import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from threading import Thread
from urllib.request import urlopen

from skrynia import db, discoveries, web
from skrynia.config import Config


class Discoveries(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.cfg = Config(Path(temp.name))
        self.con = self.enterContext(closing(db.open_db(self.cfg)))
        self.app = web.App(self.cfg)
        self.ids = [f"{i:064x}" for i in range(6)]
        with self.con as con:
            for i, fid in enumerate(self.ids):
                con.execute("INSERT INTO files(id,size,added_at,trashed_at,sensitive) VALUES(?,1,?,?,?)",
                            (fid, db.now(), db.now() if i == 3 else None, i == 4))
            self.bag = db.label_id(con, "tag", "Сумка", author=1)
            event = db.label_id(con, "event", "Ювілей")
            for fid in self.ids[:4]:
                db.assign(con, fid, self.bag, "model")
            db.assign(con, self.ids[0], self.bag, "user", attribution="user")
            db.assign(con, self.ids[2], self.bag, "user", sign=-1, attribution="user")
            db.assign(con, self.ids[1], event, "model")
            hidden = db.label_id(con, "tag", "Приховано", extra={"hidden": True})
            db.assign(con, self.ids[5], hidden, "user")
            con.execute("INSERT INTO meta VALUES('fusion_same_thing',?)",
                        (db.dumps({"groups": [self.ids], "computed": db.now()}),))

    def test_mixed_feed_and_visible_members(self):
        _, groups = discoveries.collect(self.con, self.app.hidden(self.con), None)
        by_name = {g.name: g for g in groups.values()}
        self.assertEqual(set(by_name), {"Сумка", "Ювілей", "Та сама річ"})
        self.assertEqual(by_name["Сумка"].members, self.ids[:2])
        self.assertEqual(by_name["Та сама річ"].members, self.ids[:3])
        small = self.app.home(self.con, {"sort": ["small"]})
        self.assertLess(small.index("Ювілей"), small.index("Сумка"))
        detail = self.app.home(self.con, {"group": [by_name["Сумка"].key]})
        self.assertIn("Файлів: 2", detail)
        self.assertIn("Зняти цю мітку", detail)
        self.assertNotIn(self.ids[2], detail)

    def test_routes_and_naming(self):
        from urllib.parse import urlencode
        server = web.Server(("127.0.0.1", 0), web.make_handler(self.app))
        self.addCleanup(server.server_close)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        base = "http://127.0.0.1:" + str(server.server_port)
        for path in ("/events", "/experiment", "/fusion"):
            with urlopen(base + path) as r:
                self.assertEqual(r.url, base + "/")
                self.assertIn("Найменші", r.read().decode())
        _, groups = discoveries.collect(self.con, self.app.hidden(self.con), None)
        group = next(g for g in groups.values() if g.name == "Та сама річ")
        data = urlencode({"group": group.key, "label": "Моя річ"}).encode()
        with urlopen(base + "/name-finding", data=data) as r:
            self.assertIn("Моя річ", r.read().decode())
        self.assertEqual(self.con.execute("SELECT count(*) FROM file_labels f JOIN labels l ON l.id=f.label_id "
                                          "WHERE l.name='Моя річ' AND f.attribution='user'").fetchone()[0], 3)

    def test_series_review_and_naming_with_hidden_and_sensitive_files(self):
        from urllib.parse import urlencode

        with self.con as con:
            visits = [self.ids[:2], self.ids[2:4], self.ids[4:]]
            con.execute("INSERT INTO meta VALUES('fusion_series',?)",
                        (db.dumps({"groups": [{"visits": visits, "found": db.now()}]}),))
        _, groups = discoveries.collect(self.con, self.app.hidden(self.con), None)
        proposal = next(g for g in groups.values() if g.visits)
        self.assertEqual(proposal.visits, [self.ids[:2], self.ids[2:3]])
        detail = self.app.home(self.con, {"group": [proposal.key]})
        self.assertIn("Відвідування 2", detail)
        self.assertIn("Файлів: 3", detail)
        self.assertNotIn(self.ids[4], detail)

        server = web.Server(("127.0.0.1", 0), web.make_handler(self.app))
        self.addCleanup(server.server_close)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        data = urlencode({"group": proposal.key, "label": "Кав’ярня"}).encode()
        with urlopen(f"http://127.0.0.1:{server.server_port}/name-finding", data=data) as response:
            self.assertEqual(response.status, 200)
        _, groups = discoveries.collect(self.con, self.app.hidden(self.con), None)
        self.assertNotIn(proposal.key, groups)
        named = next(g for g in groups.values() if g.name == "Кав’ярня")
        self.assertEqual(named.members, self.ids[:3])
        self.assertEqual(self.con.execute("SELECT id FROM labels WHERE id=?", (named.key,)).fetchone()[0], named.key)
