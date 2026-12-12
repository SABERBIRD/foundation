"""Obsidian-style names resolve to a label UUID before a file is marked."""
import re

from . import label_schema


class InvalidLink(ValueError):
    pass


def parse(text):
    text = text.strip()
    if text.startswith("[[") or text.endswith("]]"):
        if not (text.startswith("[[") and text.endswith("]]")):
            raise InvalidLink("Незавершене посилання на мітку.")
        text = text[2:-2]
    parts = [part.strip() for part in text.split("|")]
    if len(parts) > 2 or any(not p or len(p) > 80 or re.search(r'[\[\]\r\n]', p) for p in parts):
        raise InvalidLink("Введи назву або посилання у вигляді [[Назва|Аліас]].")
    return parts[0], parts[1] if len(parts) == 2 else None


def install(con):
    label_schema.statements(con, """
CREATE TABLE label_aliases(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id),
    alias TEXT NOT NULL, folded TEXT NOT NULL, name_key TEXT NOT NULL,
    PRIMARY KEY(label_id,user_id,folded)
);
CREATE INDEX aliases_exact ON label_aliases(user_id,folded);
CREATE INDEX aliases_prefix ON label_aliases(user_id,name_key COLLATE NOCASE);
""")
    for lid, viewer, alias in con.execute("""SELECT labels.id,coalesce(labels.author,1),a.value FROM labels,json_each(properties,'$.aliases') a
                                    WHERE a.type='text'"""):
        if alias.strip():
            add(con, lid, alias, viewer)


def add(con, lid, alias, user=1):
    con.execute("INSERT OR IGNORE INTO label_aliases VALUES(?,?,?,?,?)",
                (lid, user, alias, alias.casefold(), label_schema.name_key(alias)))


def lookup(con, alias, user=1):
    rows = con.execute("""SELECT a.label_id FROM label_aliases a JOIN labels l ON l.id=a.label_id
        WHERE a.user_id=? AND a.folded=? AND (l.level='shared' OR l.author IS NULL OR l.author=?) LIMIT 2""",
                       (user, alias.casefold(), user)).fetchall()
    if len(rows) > 1:
        raise InvalidLink("Цей аліас мають кілька міток. Введи основну назву.")
    return rows[0][0] if rows else None
