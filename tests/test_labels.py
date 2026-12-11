"""Об'єднання міток, «подія чи мітка», пошук за словами з назви. python -m unittest tests.test_labels"""

import tempfile
import unittest
from pathlib import Path

from skrynia import config, db, importer, labelops, process
from tests.make_fixture import main as make_fixture


class Labels(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        make_fixture(self.tmp / "звалка")
        self.cfg = config.load(str(self.tmp / "дані"))
        self.con = db.open_db(self.cfg)
        importer.import_folder(self.con, self.cfg, str(self.tmp / "звалка"), lambda *_: None)
        process.run_queue(self.con, self.cfg, lambda *_: None)
        process.finish(self.con, lambda *_: None)

    def files(self, like):
        return [r[0] for r in self.con.execute("SELECT DISTINCT file_id FROM origins WHERE rel LIKE ?", (f"%{like}%",))]

    def tag(self, name, fids):
        lid = db.label_id(self.con, "tag", name)
        for f in fids:
            db.assign(self.con, f, lid, "user", confidence=0.9)
        self.con.commit()
        return lid

    def test_review_identical_part_distinct(self):
        """Ті самі файли → одна мітка сама (і «Повернути» розділяє назад); частина → «Сумки › Вуді»,
        нова «Вуді» ставить і «Сумки»; «це різні» — більше не питає."""
        from skrynia import web
        f = [x for i in range(1, 9) for x in self.files(f"Аватар 000{i}")]
        a = self.tag("Котик", f[:3])
        b = self.tag("котик сірий", f[:3])
        other = self.tag("Андрій", f[:3])                               # інша назва на тих самих файлах — не зливати
        self.assertEqual(labelops.review(self.con), 1)
        left = [r[0] for r in self.con.execute("SELECT name FROM legacy_labels WHERE type='tag'")]
        self.assertEqual(sorted(left), ["Андрій", "котик сірий"])
        jid = self.con.execute("SELECT id FROM journal WHERE action='merge-auto'").fetchone()[0]
        web.App(self.cfg).undo(self.con, {"id": [str(jid)]})
        self.assertEqual(len([r for r in self.con.execute("SELECT 1 FROM legacy_labels WHERE type='tag'")]), 3)
        asked = {frozenset((x[0]["name"], x[1]["name"])) for x in labelops.similar_pairs(self.con)}
        self.assertIn(frozenset(("Андрій", "Котик")), asked)            # спитає
        self.assertEqual(labelops.review(self.con), 0)                   # розділені тобою — не зливає знову
        bags = self.tag("Сумки", f[:8])
        woody = self.tag("Вуді", f[:3])
        pairs = [(x[0]["id"], x[1]["id"]) for x in labelops.part_pairs(self.con)]
        self.assertIn((woody, bags), pairs)
        labelops.set_part(self.con, woody, bags)
        self.assertNotIn((woody, bags), [(x[0]["id"], x[1]["id"]) for x in labelops.part_pairs(self.con)])
        extra_file = self.files("IMG_2035")[0]
        web.App(self.cfg).mark(self.con, {"f": [extra_file], "label_id": [str(woody)]})
        self.assertIn(extra_file, labelops._files(self.con, bags))
        _ = (a, b, other)

    def test_combine(self):
        self.assertEqual(labelops.combine("Мій кіт", "Вася"), "Мій кіт Вася")
        self.assertEqual(labelops.combine("Енн/Вуді", "Енн|Вуді"), "Енн/Вуді")
        self.assertEqual(labelops.combine("Ювілей", "Ювілей 50 років"), "Ювілей 50 років")

    def test_merge_one_label_no_leftovers(self):
        a = self.tag("Мій кіт", self.files("Аватар 0001") + self.files("Аватар 0002"))
        b = self.tag("Вася", self.files("Аватар 0003"))
        keep, _ = labelops.merge(self.con, b, a)
        self.con.commit()
        names = [r[0] for r in self.con.execute("SELECT name FROM legacy_labels WHERE type='tag'")]
        self.assertEqual(names, ["Мій кіт Вася"])
        self.assertEqual(len(labelops._files(self.con, keep)), 3)
        for fid in labelops._files(self.con, keep):
            process.reindex_labels(self.con, fid)
        hits = self.con.execute("SELECT COUNT(*) FROM search WHERE search MATCH '\"кіт\"*'").fetchone()[0]
        self.assertEqual(hits, 3)

    def test_event_tag_switch(self):
        ev = self.con.execute("SELECT id FROM legacy_labels WHERE type='event' AND name LIKE 'фотосесія%'").fetchone()[0]
        n = len(labelops._files(self.con, ev))
        t = labelops.to_tag(self.con, ev)
        self.assertEqual(len(labelops._files(self.con, t)), n)
        e2 = labelops.to_event(self.con, t)
        self.assertEqual(len(labelops._files(self.con, e2)), n)
        self.assertEqual((t, e2), (ev, ev))
        self.assertEqual(self.con.execute("SELECT type FROM legacy_labels WHERE id=?", (ev,)).fetchone()[0],
                         "event")

    def test_user_event_name_wins_but_person_stays_tag(self):
        wed = self.files("Весілля Тані 2019")
        self.tag("Тетяна", wed)                       # людина — лишається міткою
        self.tag("Весілля Тетяни", wed)               # подієве слово — стає назвою події
        labelops.auto_tidy(self.con)
        tags = [r[0] for r in self.con.execute("SELECT name FROM legacy_labels WHERE type='tag'")]
        events = [r[0] for r in self.con.execute("SELECT name FROM legacy_labels WHERE type='event' AND parent_id=0")]
        self.assertIn("Тетяна", tags)
        self.assertIn("Весілля Тетяни", events)
        self.assertNotIn("Весілля Тетяни", tags)


    def test_kind_change_and_period(self):
        t = self.tag("Куб", self.files("Весілля Тані 2019"))
        lid = labelops.set_kind(self.con, t, "бренд")
        self.assertEqual(labelops.group_of("бренд"), "Бренди")
        ev = labelops.set_kind(self.con, lid, "подія")
        import json
        ex = json.loads(self.con.execute("SELECT extra FROM legacy_labels WHERE id=?", (ev,)).fetchone()[0])
        self.assertEqual(ex["period"]["from"], "2019-08-10")          # рамки — з дат файлів
        back = labelops.set_kind(self.con, ev, "мем")
        row = self.con.execute("SELECT type, extra FROM legacy_labels WHERE id=?", (back,)).fetchone()
        self.assertEqual(row[0], "tag")
        self.assertEqual(json.loads(row[1])["kind"], "мем")
        self.assertEqual(labelops.group_of("мем"), "Мем")


if __name__ == "__main__":
    unittest.main()


class Tree(unittest.TestCase):
    """One label tree with fixed wide branches (docs/decisions.md, 2026-12-08)."""

    def test_every_old_type_has_a_branch(self):
        from skrynia import tree
        self.assertEqual(tree.branch_of("event"), ("Події", None))
        self.assertEqual(tree.branch_of("tag", "людина"), ("Люди", None))
        self.assertEqual(tree.branch_of("entity", "бренд"), ("Речі", "Бренди"))
        self.assertEqual(tree.branch_of("tag", None), (tree.NEUTRAL, None))
        self.assertEqual(tree.branch_of("tag", "щось нове"), (tree.NEUTRAL, None))
        self.assertEqual(tree.branch_of("facet", facet="Формат"), (tree.SERVICE, "Формат"))
        self.assertEqual(tree.branch_of("facet", facet="Дата")[0], tree.SERVICE)
        self.assertEqual(tree.branch_of("facet", facet="Колір")[0], "Вигляд")
        for t in ("tag", "entity", "event", "facet", "letter", "service"):
            self.assertIn(tree.branch_of(t)[0], tree.BRANCHES)

    def test_service_labels_cannot_be_removed(self):
        from skrynia import tree
        self.assertFalse(tree.removable("facet", tree.SERVICE))
        self.assertFalse(tree.removable("facet", "Вміст"))
        self.assertTrue(tree.removable("facet", "Вигляд"))
        self.assertTrue(tree.removable("tag", tree.NEUTRAL))

    def test_order_keeps_neutral_and_service_last(self):
        from skrynia import tree
        self.assertEqual(tree.order(["Метадані", "Інше", "Люди", "Події"]), ["Події", "Люди", "Інше", "Метадані"])
