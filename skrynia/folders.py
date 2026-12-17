"""Folders as places files came from (origins), and "forget this folder" (user, 2026-12-08).

A test import leaves placements that mean nothing: a photo then "lies" in four folders, three of them
test copies, and the folder graph is fooled by them. Forgetting a folder removes only the PLACEMENTS of
files in that folder and its subfolders; the files themselves and their other places stay. A file that
lay only there goes to the bin, as always. The removed rows are kept in the journal, so the action can be
undone exactly (journal → «Повернути»).

Folder paths are origins.rel prefixes: "import folder name/sub/sub".
"""

from . import db


def _under(prefix: str):
    """SQL condition + args: rel lies in `prefix` or below it."""
    return "(rel = ? OR substr(rel, 1, ?) = ?)", (prefix, len(prefix) + 1, prefix + "/")


def children(con, prefix: str = "") -> list[tuple[str, int]]:
    """Direct subfolders of `prefix` ("" = the import roots) with the number of placements below each."""
    out = {}
    if prefix:
        cond, args = _under(prefix)
        rows = con.execute(f"SELECT rel FROM origins WHERE {cond}", args)
        cut = len(prefix) + 1
    else:
        rows = con.execute("SELECT rel FROM origins")
        cut = 0
    for (rel,) in rows:
        rest = rel[cut:]
        if "/" not in rest:
            continue                                  # a file directly in this folder
        name = rest.split("/", 1)[0]
        out[name] = out.get(name, 0) + 1
    return sorted(out.items(), key=lambda x: x[0].lower())


def summary(con, prefix: str) -> dict:
    """What forgetting would do: placements removed, files that keep other places, files going to the bin."""
    cond, args = _under(prefix)
    rows = con.execute(f"SELECT id, file_id FROM origins WHERE {cond}", args).fetchall()
    fids = {r["file_id"] for r in rows}
    alone = []
    for f in fids:
        other = con.execute(f"SELECT 1 FROM origins WHERE file_id=? AND NOT {cond} LIMIT 1", (f, *args)).fetchone()
        if not other:
            alone.append(f)
    direct = con.execute("SELECT COUNT(*) FROM origins WHERE substr(rel, 1, ?) = ? AND instr(substr(rel, ?), '/') = 0",
                         (len(prefix) + 1, prefix + "/", len(prefix) + 2)).fetchone()[0] if prefix else 0
    return {"placements": len(rows), "files": len(fids), "only_here": alone, "keep": len(fids) - len(alone),
            "direct": direct}


def forget(con, prefix: str, user_id=1) -> int:
    """Remove the placements under `prefix`; files with no place left go to the bin. Returns the journal id."""
    prefix = prefix.strip("/")
    if not prefix:
        raise ValueError("empty folder")
    cond, args = _under(prefix)
    s = summary(con, prefix)
    rows = [dict(r) for r in con.execute(f"SELECT * FROM origins WHERE {cond}", args)]
    trashed = []
    with con:
        con.execute(f"DELETE FROM origins WHERE {cond}", args)
        now = db.now()
        for f in s["only_here"]:
            if not con.execute("SELECT trashed_at FROM files WHERE id=?", (f,)).fetchone()[0]:
                con.execute("UPDATE files SET trashed_at=? WHERE id=?", (now, f))
                trashed.append(f)
        for f in {r["file_id"] for r in rows} - set(s["only_here"]):
            db.enqueue(con, "parse", f, priority=5)  # folder signals, dates from mtime, search text
        db.enqueue(con, "regroup", "", 0, priority=40)
        con.execute("DELETE FROM meta WHERE key='fusion_events'")      # «Графи» recompute
        db.log(con, "forget-folder", "folder", prefix, {"rows": rows, "trashed": trashed}, user_id=user_id)
        jid = con.execute("SELECT MAX(id) FROM journal").fetchone()[0]
    return jid


def unforget(con, data: dict) -> int:
    """Undo `forget` from its journal data: the placements come back, files it put in the bin come out.
    Returns how many placements could not be restored (already present again)."""
    skipped = 0
    for r in data.get("rows", []):
        cols = [c for c in ("id", "file_id", "batch_id", "path", "rel", "mtime", "ctime", "parent_file_id", "seen_at")
                if c in r]
        cur = con.execute(f"INSERT OR IGNORE INTO origins({','.join(cols)}) VALUES({','.join('?' * len(cols))})",
                          [r[c] for c in cols])
        if cur.rowcount == 0:
            skipped += 1
        db.enqueue(con, "parse", r["file_id"], priority=5)
    for f in data.get("trashed", []):
        con.execute("UPDATE files SET trashed_at=NULL WHERE id=?", (f,))
    db.enqueue(con, "regroup", "", 0, priority=40)
    con.execute("DELETE FROM meta WHERE key='fusion_events'")
    return skipped


def crumbs(rel: str) -> list[tuple[str, str]]:
    """'a/b/c.jpg' → [('a', 'a'), ('b', 'a/b')] — each folder level of a placement with its prefix."""
    parts = rel.split("/")[:-1]
    return [(p, "/".join(parts[:k + 1])) for k, p in enumerate(parts)]
