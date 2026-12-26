"""Preview or apply the label migration, checking that it preserves archive data."""

import sqlite3
from contextlib import closing
from datetime import datetime, timezone
from pathlib import Path
from tempfile import TemporaryDirectory

from . import db
from .progress import SILENT

# Steps reported by _report(); counted for "step N of M".
REPORT_STEPS = 4
MB = 1024 * 1024


def _snapshot(source, destination, progress=SILENT):
    with closing(sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)) as src:
        with closing(sqlite3.connect(destination)) as dst:
            page_size = src.execute("PRAGMA page_size").fetchone()[0]

            def copied(_status, remaining, total):
                if total * page_size >= MB:
                        progress.count((total - remaining) * page_size // MB, total * page_size // MB, "скопійовано МБ")

            # Copy in chunks so that a multi-gigabyte archive shows how far the copy has got.
            src.backup(dst, pages=max(1, 64 * MB // page_size), progress=copied)


def describe(path, progress):
    """Print the archive's size before the long work, so a slow run can be judged from its output."""
    progress.out(f"База: {path} ({path.stat().st_size / MB:.0f} МБ)")
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as con:
        tables = {row[0] for row in con.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        counts = []
        for table, title in (("files", "файлів"), ("labels", "міток"), ("legacy_labels", "міток"),
                             ("file_labels", "призначень"), ("legacy_file_labels", "старих призначень"),
                             ("journal", "записів журналу"), ("decisions", "рішень"),
                             ("embeddings", "ембедингів")):
            if table in tables:
                counts.append(f"{title} {con.execute(f'SELECT COUNT(*) FROM {table}').fetchone()[0]}")
        version = db.schema_version(con)
    progress.out("У базі: " + ", ".join(counts))
    return version


def _report(con, progress=SILENT):
    def count(sql):
        return con.execute(sql).fetchone()[0]

    with progress.step("перевірка посилань між таблицями", con):
        if con.execute("PRAGMA foreign_key_check").fetchone():
            raise ValueError("Після міграції знайдено пошкоджені посилання.")
    with progress.step("звірка призначень міток зі старими", con):
        if db.schema_version(con) < 8:
            _check_memberships(con, count)
        elif con.execute("SELECT 1 FROM file_labels WHERE length(label_id)<>36 LIMIT 1").fetchone():
            raise ValueError("Призначення мітки містить локальний ID.")
    with progress.step("звірка міток і журналу", con):
        if db.schema_version(con) < 8:
            _check_labels_and_journal(con)
        else:
            for table,column in (("labels","id"),("journal","label_refs"),("decisions","label_uuids")):
                refs = "id" if table=="labels" else "ref.value"
                join = "" if table=="labels" else f",json_each({column}) ref"
                if con.execute(f"SELECT 1 FROM {table}{join} WHERE length({refs})<>36 LIMIT 1").fetchone():
                    raise ValueError("Після міграції знайдено локальне посилання на мітку.")
    with progress.step("підрахунок результату", con):
        return _summary(count)


def _check_memberships(con, count):
    # Check each original assignment against the real UUID table. Include provenance so that two
    # sources with the same model name cannot silently overwrite one another.
    assignment_columns = ("file_id,label_id,user_id,source,model,provenance,value,confidence,properties,"
                          "confirmations,created_at,updated_at")
    if con.execute(f"""SELECT {assignment_columns} FROM legacy_membership_projection
                       EXCEPT SELECT {assignment_columns} FROM file_labels LIMIT 1""").fetchone():
        raise ValueError("Після міграції бракує початкових призначень міток.")
    if count("SELECT COUNT(*) FROM legacy_file_labels") != count("SELECT COUNT(*) FROM file_labels"):
        raise ValueError("Кількість призначень міток змінилася.")


def _check_labels_and_journal(con):
    if con.execute("""SELECT 1 FROM legacy_labels old LEFT JOIN label_identifiers i ON i.legacy_id=old.id
                      LEFT JOIN labels l ON l.id=i.id WHERE l.id IS NULL OR old.name<>l.name LIMIT 1""").fetchone():
        raise ValueError("Після міграції бракує початкових міток.")
    for table, column in (("journal", "label_refs"), ("decisions", "label_uuids")):
        if con.execute(f"""SELECT 1 FROM {table} r,json_each(r.{column}) ref
                           LEFT JOIN label_identifiers i ON i.id=ref.value
                           WHERE i.id IS NULL LIMIT 1""").fetchone():
            raise ValueError("Є нерозпізнане посилання в журналі.")


def _summary(count):
    return {
        "files": count("SELECT COUNT(*) FROM files"),
        "migrated_labels": count("SELECT COUNT(*) FROM labels WHERE role IS NOT NULL"),
        "file_labels": count("SELECT COUNT(*) FROM file_labels"),
        "user_statements": count("SELECT COUNT(*) FROM file_labels WHERE attribution='user' AND source IN ('set','confirmed')"),
        "user_rejections": count("SELECT COUNT(*) FROM file_labels WHERE attribution='user' AND source IN ('set','confirmed') AND value<0"),
        # The user's statements from before schema 6 are kept, but not trusted for learning (decisions.md,
        # "Stage 5 approved"); report them separately so the zero above is not read as a loss.
        "earlier_statements": count("""SELECT COUNT(*) FROM file_labels WHERE user_id IS NOT NULL
                                       AND source IN ('set','confirmed') AND attribution<>'user'"""),
        "earlier_rejections": count("""SELECT COUNT(*) FROM file_labels WHERE user_id IS NOT NULL
                                       AND source IN ('set','confirmed') AND attribution<>'user' AND value<0"""),
        "links": count("SELECT COUNT(*) FROM label_links"),
        "journal_entries": count("SELECT COUNT(*) FROM journal"),
        "decisions": count("SELECT COUNT(*) FROM decisions"),
    }


def run(path: Path, *, apply=False, progress=SILENT):
    """A preview migrates a disposable SQLite snapshot. Applying first saves a dated backup."""
    path = path.resolve(strict=True)
    version = describe(path, progress)
    if not apply:
        with TemporaryDirectory(prefix="skrynia-labels-") as tmp:
            copy = Path(tmp) / path.name
            progress.total = 1 + db.migration_steps(version) + REPORT_STEPS
            with progress.step(f"копіювання бази в тимчасову папку {tmp}"):
                _snapshot(path, copy, progress)
            with closing(db.connect(copy)) as con:
                if not db.schema_version(con):
                    raise ValueError("Файл не містить бази Скрині.")
                report = db.migrate(con, allow_labels=True, verify=lambda c: _report(c, progress), progress=progress)
            return report, None

    with closing(db.connect(path)) as con:
        with con:
            con.execute("BEGIN IMMEDIATE")
            version = db.schema_version(con)
            if version >= db.SCHEMA_VERSION:
                progress.total = REPORT_STEPS
                return _report(con, progress), None
            if not version:
                raise ValueError("Файл не містить бази Скрині.")
            progress.total = 1 + db.migration_steps(version) + REPORT_STEPS
            stamp = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H%M%S.%fZ")
            backup = path.with_name(f"{path.stem}.before-labels-{stamp}{path.suffix}")
            with backup.open("xb"):
                pass
            # The write reservation prevents changes between the snapshot and the migration.
            with progress.step(f"резервна копія {backup.name}"):
                _snapshot(path, backup, progress)
            report = db.migrate(con, allow_labels=True, verify=lambda c: _report(c, progress), progress=progress)
            return report, backup
