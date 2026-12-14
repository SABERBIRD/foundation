#!/usr/bin/env python3
"""Two labels of one name on the test archive, for S42: «Озеро» as the user's own tag (on no file yet) and
«Озеро» the archive put on місто-00…02 and asks about there, as in his archive before he merged twins.
Written with the Python code of Скриня (repo root), which writes rows exactly as the core does.
Usage: twins.py DATA_FOLDER"""
import os, sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
from skrynia import db  # noqa: E402

con = db.connect(os.path.join(sys.argv[1], "skrynia.sqlite"))
with con:
    db.label_id(con, "tag", "Озеро", author=1)
    asked = db.label_id(con, "entity", "Озеро", author=1)
    for name in ["місто-00.jpg", "місто-01.jpg", "місто-02.jpg"]:
        fid = con.execute("SELECT file_id FROM origins WHERE path LIKE ?", (f"%/{name}",)).fetchone()[0]
        db.assign(con, fid, asked, "model", model="clip", confidence=0.6)
        db.mark_uncertain(con, fid, f"clip:{asked}", "схоже на воду", 0.6, about=asked)
