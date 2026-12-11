"""Preview or apply the label migration, checking that it preserves archive data."""

import sqlite3
from contextlib import closing
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory

from . import db


def _snapshot(source, destination):
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as src:
        with closing(sqlite3.connect(destination)) as dst:
            src.backup(dst)


def _report(con):
    def count(sql):
        return con.execute(sql).fetchone()[0]

    if con.execute("PRAGMA foreign_key_check").fetchone():
        raise ValueError("Після міграції знайдено пошкоджені посилання.")
    # Check each original assignment against the real UUID table. Include provenance so that two
    # sources with the same model name cannot silently overwrite one another.
    assignment_columns = ("file_id,label_id,user_id,source,model,provenance,value,confidence,properties,"
                          "confirmations,created_at,updated_at")
    if con.execute(f"""SELECT {assignment_columns} FROM legacy_membership_projection
                       EXCEPT SELECT {assignment_columns} FROM file_labels LIMIT 1""").fetchone():
        raise ValueError("Після міграції бракує початкових призначень міток.")
    if count("SELECT COUNT(*) FROM legacy_file_labels") != count("SELECT COUNT(*) FROM file_labels"):
        raise ValueError("Кількість призначень міток змінилася.")
    if con.execute("""SELECT 1 FROM legacy_labels old LEFT JOIN label_identifiers i ON i.legacy_id=old.id
                      LEFT JOIN labels l ON l.id=i.id WHERE l.id IS NULL OR old.name<>l.name LIMIT 1""").fetchone():
        raise ValueError("Після міграції бракує початкових міток.")
    for table, column in (("journal", "label_refs"), ("decisions", "label_uuids")):
        if con.execute(f"""SELECT 1 FROM {table} r,json_each(r.{column}) ref
                           LEFT JOIN label_identifiers i ON i.id=ref.value
                           WHERE i.id IS NULL LIMIT 1""").fetchone():
            raise ValueError("Є нерозпізнане посилання в журналі.")
    return {
        "files": count("SELECT COUNT(*) FROM files"),
        "migrated_labels": count("SELECT COUNT(*) FROM legacy_labels"),
        "file_labels": count("SELECT COUNT(*) FROM file_labels"),
        "user_statements": count("SELECT COUNT(*) FROM file_labels WHERE attribution='user' AND source IN ('set','confirmed')"),
        "user_rejections": count("SELECT COUNT(*) FROM file_labels WHERE attribution='user' AND source IN ('set','confirmed') AND value<0"),
        "links": count("SELECT COUNT(*) FROM label_links"),
        "journal_entries": count("SELECT COUNT(*) FROM journal"),
        "decisions": count("SELECT COUNT(*) FROM decisions"),
    }


def run(path: Path, *, apply=False):
    """A preview migrates a disposable SQLite snapshot. Applying first saves a dated backup."""
    path = path.resolve(strict=True)
    if not apply:
        with TemporaryDirectory(prefix="skrynia-labels-") as tmp:
            copy = Path(tmp) / path.name
            _snapshot(path, copy)
            with closing(db.connect(copy)) as con:
                if not db.schema_version(con):
                    raise ValueError("Файл не містить бази Скрині.")
                report = db.migrate(con, allow_labels=True, verify=_report)
            return report, None

    with closing(db.connect(path)) as con:
        with con:
            con.execute("BEGIN IMMEDIATE")
            version = db.schema_version(con)
            if version >= db.SCHEMA_VERSION:
                return _report(con), None
            if not version:
                raise ValueError("Файл не містить бази Скрині.")
            stamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H%M%S.%fZ")
            backup = path.with_name(f"{path.stem}.before-labels-{stamp}{path.suffix}")
            with backup.open("xb"):
                pass
            # The write reservation prevents changes between the snapshot and the migration.
            _snapshot(path, backup)
            return db.migrate(con, allow_labels=True, verify=_report), backup
