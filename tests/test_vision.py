"""Модель зору без Ollama: підставний сервер відповідає як Ollama. Перевіряє конвеєр: черга,
контекст у запиті, посилання на мітки в описі, назва події, чутливі файли не передаються.
python -m unittest tests.test_vision"""

import json
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from skrynia import config, db, importer, process, vision
from tests.make_fixture import main as make_fixture

PROMPTS = []


class FakeOllama(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def _json(self, obj):
        data = json.dumps(obj).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self._json({"models": [{"name": "qwen2.5vl:7b"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        msg = body["messages"][-1]                    # останнє — від користувача (перше — системне)
        prompt = msg["content"]
        PROMPTS.append((prompt, len(msg["images"])))
        if "3 кадри" in prompt:
            ans = {"title": "Весілля Тані", "description": "Весільна зйомка, на фото [Тетяна] і гості."}
        else:
            ans = {"title": "Гості на весіллі", "description": "На фото [Тетяна] серед гостей, [Невідомий Хтось] поруч."}
        self._json({"message": {"content": json.dumps(ans, ensure_ascii=False)}})


class Vision(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.srv = HTTPServer(("127.0.0.1", 0), FakeOllama)
        threading.Thread(target=cls.srv.serve_forever, daemon=True).start()
        vision.HOST = f"http://127.0.0.1:{cls.srv.server_port}"
        vision._avail.update(t=0, ok=False)
        cls.tmp = Path(tempfile.mkdtemp())
        make_fixture(cls.tmp / "звалка")
        cls.cfg = config.load(str(cls.tmp / "дані"))
        cls.con = db.open_db(cls.cfg)
        importer.import_folder(cls.con, cls.cfg, str(cls.tmp / "звалка"), lambda *_: None)
        process.run_queue(cls.con, cls.cfg, lambda *_: None)
        # твоя мітка на весіллі — має потрапити в контекст і стати посиланням
        cls.tag = db.label_id(cls.con, "tag", "Тетяна")
        for (fid,) in cls.con.execute("SELECT DISTINCT file_id FROM origins WHERE rel LIKE '%Весілля%'").fetchall():
            db.assign(cls.con, fid, cls.tag, "user", confidence=0.9)
        cls.con.commit()
        process.finish(cls.con, lambda *_: None)
        cls.r = process.run_queue(cls.con, cls.cfg, lambda *_: None, kinds=process.ALL_KINDS)

    @classmethod
    def tearDownClass(cls):
        cls.srv.shutdown()

    def test_speed_logged(self):
        """Швидкість моделі зору видно: середній час запиту, прогноз для шапки, запис у журнал."""
        self.assertTrue(process.VISION["avg"].get("vision_file"))
        self.assertIn("с/фото", process.vision_eta({"vision_file": 100}))
        n = self.con.execute("SELECT COUNT(*) FROM journal WHERE action='vision'").fetchone()[0]
        self.assertGreaterEqual(n, 1)

    def test_language_guard(self):
        self.assertEqual(vision.language_problem("Чоловік тримає чорну сумку [WAR] біля вікна."), "")
        self.assertEqual(vision.language_problem("Мужчина держит сумку, это фотосессия"), "російські літери")
        self.assertEqual(vision.language_problem("Чоловік 拿着 сумку"), "ієрогліфи")
        self.assertTrue(vision.language_problem("Чоловік holding the black leather bag near the window у студії"))
        self.assertEqual(vision.language_problem("Сумка byLEUS на столі, поруч ремінь і гаманець", keep=["byLEUS"]), "")

    def test_key_frames_first(self):
        """Спершу 1–3 кадри на частину зйомки (пріоритет 85), решта — потім (95)."""
        pr = {r[0] for r in self.con.execute("SELECT priority FROM tasks WHERE kind='vision_file'")}
        self.assertEqual(pr, {85, 95})
        keys = vision.key_frames(self.con, {r[0] for r in self.con.execute("SELECT id FROM files WHERE kind='image'")})
        n_img = self.con.execute("SELECT COUNT(*) FROM files WHERE kind='image' AND trashed_at IS NULL").fetchone()[0]
        self.assertLess(len(keys), n_img)

    def test_event_named_with_context(self):
        names = [r[0] for r in self.con.execute("SELECT name FROM label_details WHERE type='event' AND parent_id=0")]
        self.assertTrue(any(n.startswith("Весілля Тані · 10 серпня 2019") for n in names), names)
        ev_prompts = [p for p, n in PROMPTS if "3 кадри" in p]
        self.assertTrue(any("[Тетяна]" in p for p in ev_prompts))

    def test_description_links(self):
        fid = self.con.execute("SELECT file_id FROM origins WHERE rel LIKE '%IMG_2034%'").fetchone()[0]
        d = db.get_result(self.con, fid, "describe")
        self.assertIn(f"[Тетяна](/label/{self.tag})", d["description"])
        self.assertNotIn("[Невідомий Хтось]", d["description"])      # чужі дужки — без посилання
        file_prompts = [p for p, n in PROMPTS if "Опиши фото" in p and "Мітки власника на цьому фото: [Тетяна]" in p]
        self.assertTrue(file_prompts)

    def test_sensitive_not_sent(self):
        sens = self.con.execute("SELECT COUNT(*) FROM results r JOIN files f ON f.id=r.file_id "
                                "WHERE r.step='describe' AND f.sensitive=1").fetchone()[0]
        self.assertEqual(sens, 0)
        self.assertGreater(self.r["vision"], 0)


if __name__ == "__main__":
    unittest.main()
