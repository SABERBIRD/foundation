"""The Python side of the interop test (rust/crates/skrynia-store/tests/python_interop.rs).

Each command opens an archive with the Python code, does one thing and prints JSON. The test runs it
against archives that the Rust core created or wrote to, so both sides are checked on the same file.
"""

import json
import os
import sys
from contextlib import closing
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent))

from skrynia import db, label_schema  # noqa: E402
from skrynia.config import Config  # noqa: E402


def archive(folder):
    return db.open_db(Config(Path(folder)))


def schema(folder):
    with closing(archive(folder)) as con:
        kinds = {row["name"]: row["type"] for row in con.execute("PRAGMA table_list")}
        objects = sorted([row["type"], row["name"], row["tbl_name"], row["sql"]] for row in con.execute(
            "SELECT type,name,tbl_name,sql FROM sqlite_schema WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%'")
            if kinds.get(row["name"]) != "shadow")
        slices = sorted([row["name"], row["parent"]] for row in con.execute(
            """SELECT s.name, p.name AS parent FROM label_slices s LEFT JOIN label_slices p ON p.label_id=s.parent_id"""))
        counts = {table: con.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
                  for table in ("labels", "label_names", "label_links", "nodes", "volumes", "users", "meta")}
        return {"objects": objects, "slices": slices, "counts": counts,
                "space": con.execute("SELECT name FROM labels WHERE role='space'").fetchone()[0]}


def write(folder):
    with closing(archive(folder)) as con, con:
        lid = db.label_id(con, "tag", "Мітка з Python", author=1)
        return {"label": lid}


def read(folder, file_id):
    with closing(archive(folder)) as con:
        statements = [dict(row) for row in con.execute(
            """SELECT d.name,s.source,s.model,s.sign,s.confidence,s.value,s.statement_source,s.attribution,s.solid,
                      s.confirmations FROM label_statements s JOIN label_details d ON d.id=s.label_id
               WHERE s.file_id=? ORDER BY d.name,s.source,s.model""", (file_id,))]
        return {
            "statements": statements,
            "search": [row["name"] for row in label_schema.search(con, "Shrike")],
            "result": db.get_result(con, file_id, "exif"),
            "journal": [[row["action"], json.loads(row["label_refs"])] for row in con.execute(
                "SELECT action,label_refs FROM journal ORDER BY id")],
            "tasks": [list(row) for row in con.execute("SELECT kind,label_id,priority,state FROM tasks ORDER BY id")],
            "kind_branch": con.execute(
                """SELECT s.name FROM label_links k JOIN label_slices s ON s.label_id=k.to_id
                   JOIN labels l ON l.id=k.from_id WHERE l.name='Шрайк' AND k.legacy=1""").fetchone()[0],
        }


def assign_again(folder, file_id, label):
    with closing(archive(folder)) as con, con:
        db.assign(con, file_id, label, "user", confirm=True, statement_source="confirmed")
        return {"rows": con.execute("SELECT COUNT(*) FROM file_labels WHERE label_id=?", (label,)).fetchone()[0],
                "confirmations": con.execute(
                    "SELECT confirmations FROM file_labels WHERE label_id=? AND provenance='user'", (label,)).fetchone()[0]}


def import_(folder, source):
    from skrynia import importer
    with closing(archive(folder)) as con:
        stats = importer.import_folder(con, Config(Path(folder)), source, lambda *_: None)
        stats.pop("seconds", None)
        return stats


def refresh(folder):
    from skrynia import dups
    with closing(archive(folder)) as con:
        return dups.refresh(con)


def keep_all(folder, label_name):
    from skrynia import dups
    with closing(archive(folder)) as con, con:
        lid = con.execute("SELECT id FROM label_details WHERE name=?", (label_name,)).fetchone()[0]
        dups.keep_all(con, lid)
        return {}


def _rows(con, sql, *args):
    return [list(row) for row in con.execute(sql, args)]


def dump(folder):
    """What an import and a duplicate refresh left in the archive, without ids and times that differ by run."""
    with closing(archive(folder)) as con:
        vol = con.execute("SELECT path FROM volumes ORDER BY id LIMIT 1").fetchone()[0]
        stats = [json.loads(row[0]) for row in con.execute("SELECT stats FROM batches ORDER BY id")]
        for s in stats:
            s.pop("seconds", None)
        names = {row[0]: row[1] for row in con.execute("SELECT id, name FROM label_details")}

        def value(v):
            if v is None:
                return None
            v = json.loads(v)
            if isinstance(v, dict) and "дублі" in v:
                v["дублі"] = names.get(v["дублі"], v["дублі"])
            return v

        return {
            "files": _rows(con, """SELECT id,size,ext,sniffed,kind,taken_at,date_source,width,height,pixel_hash,
                                          dhash,parse_state,owner_id,trashed_at IS NOT NULL,extra FROM files ORDER BY id"""),
            "locations": _rows(con, "SELECT file_id,rel_path FROM locations ORDER BY file_id"),
            "read_only": sorted(r for (r,) in con.execute("SELECT rel_path FROM locations")
                                if not (Path(vol) / r).stat().st_mode & 0o222),
            "origins": _rows(con, """SELECT file_id,path,rel,mtime,ctime,parent_file_id FROM origins
                                     ORDER BY rel,file_id"""),
            "journal": [[a, e, i, {k: v for k, v in json.loads(d).items() if k != "seconds"}, json.loads(refs)]
                        for a, e, i, d, refs in con.execute(
                            "SELECT action,entity,entity_id,data,label_refs FROM journal ORDER BY id")],
            "tasks": _rows(con, "SELECT kind,file_id,label_id,priority,state FROM tasks ORDER BY id"),
            "batches": stats,
            "statements": sorted([[d, t, fid, src, m, value(v), c] for d, t, fid, src, m, v, c in con.execute(
                """SELECT d.name,d.type,s.file_id,s.source,s.model,s.value,s.confidence
                   FROM label_statements s JOIN label_details d ON d.id=s.label_id""")],
                key=lambda row: json.dumps(row, ensure_ascii=False, sort_keys=True)),
            "meta_keep_all": json.loads((con.execute("SELECT value FROM meta WHERE key='dups_keep_all'").fetchone()
                                         or ["[]"])[0]),
        }


COMMANDS = {"create": lambda folder: archive(folder).close() or {}, "schema": schema, "write": write,
            "read": read, "assign-again": assign_again, "import": import_, "refresh": refresh,
            "keep-all": keep_all, "dump": dump}

if __name__ == "__main__":
    print(json.dumps(COMMANDS[sys.argv[1]](*sys.argv[2:]), ensure_ascii=False))
