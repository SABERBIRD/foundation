"""База: SQLite, один шар доступу (згодом — Postgres), міграції з першого дня.

Головні таблиці (див. architecture.md):
    nodes / volumes / locations   вузли, томи й де лежать копії файлу
    files                         один рядок на ВМІСТ (id = SHA-256)
    origins                       звідки файл прийшов (кожна копія при імпорті — окремий рядок)
    labels / file_labels          єдина модель міток; зв'язок файл↔мітка з джерелом,
                                  знаком, впевненістю, підтвердженнями й «залізобетоном»
    results                       результат кроку обробки: один на файл + крок + модель
    tasks                         фонова черга з пріоритетами
    journal                       журнал змін (основа відкатів і синхронізації)
    search                        повнотекстовий пошук (FTS5)
"""

import json
import sqlite3
from uuid import uuid4
from datetime import datetime, timezone

from . import label_schema, uuid_labels
from .progress import SILENT

# Джерела призначення мітки (architecture.md → «Мітка на файлі»)
SOURCES = {
    "signal": "сигнал",
    "model": "модель",
    "story": "розповідь",
    "example": "приклад",
    "user": "користувач",
}

# Типи міток
LABEL_TYPES = {
    "facet": "ознака",         # зчитане з файлу, з групою: Рік › 2024, Камера › Canon (усередині — фасет)
    "tag": "тег",              # ручні теги користувача
    "collection": "колекція",
    "smart": "розумна папка",
    "space": "простір",
    "event": "подія",
    "service": "службова",     # «Невпевнено», «Вміст не розібрано» …
    "copies": "копії",         # ті самі пікселі
    "similar": "схожі",        # перцептивно схожі (стиснуті/зменшені копії)
    "letter": "лист",          # лист EML і його вкладення
    "entity": "сутність",      # людина, персонаж, виріб, проєкт… (довідник сутностей)
}

UNCERTAIN = "Невпевнено"
UNPARSED = "Вміст не розібрано"
SENSITIVE = "Чутливе"

SCHEMA_VERSION = 9

# The alias of legacy_file_labels must not be "old" inside a trigger (see label_schema.PROJECTION_VIEWS).
ATTRIBUTION_TRIGGERS = """
    CREATE TRIGGER file_labels_attribution_insert AFTER INSERT ON file_labels WHEN NEW.provenance<>'' BEGIN
        UPDATE file_labels SET attribution=coalesce((
            SELECT lg.attribution FROM legacy_file_labels lg
            JOIN label_identifiers i ON i.legacy_id=lg.label_id
            WHERE i.id=NEW.label_id AND lg.file_id=NEW.file_id
              AND lg.source=NEW.provenance AND lg.model=NEW.model
        ),'archive') WHERE rowid=NEW.rowid;
    END;
    CREATE TRIGGER file_labels_attribution_update AFTER UPDATE OF updated_at ON file_labels WHEN NEW.provenance<>'' BEGIN
        UPDATE file_labels SET attribution=coalesce((
            SELECT lg.attribution FROM legacy_file_labels lg
            JOIN label_identifiers i ON i.legacy_id=lg.label_id
            WHERE i.id=NEW.label_id AND lg.file_id=NEW.file_id
              AND lg.source=NEW.provenance AND lg.model=NEW.model
        ),'archive') WHERE rowid=NEW.rowid;
    END;
"""

MIGRATIONS = {
    1: """
    CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT);

    CREATE TABLE nodes(
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        is_main INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE volumes(
        id INTEGER PRIMARY KEY,
        node_id INTEGER NOT NULL REFERENCES nodes(id),
        name TEXT NOT NULL,
        path TEXT NOT NULL,
        kind TEXT NOT NULL DEFAULT 'hdd',          -- ssd / hdd
        role TEXT NOT NULL DEFAULT 'originals',
        capacity INTEGER,
        UNIQUE(node_id, name)
    );
    CREATE TABLE users(
        id INTEGER PRIMARY KEY,
        email TEXT UNIQUE,
        name TEXT NOT NULL,
        role TEXT NOT NULL DEFAULT 'admin',
        created_at TEXT NOT NULL
    );
    CREATE TABLE batches(
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL,
        root TEXT,
        user_id INTEGER,
        started_at TEXT NOT NULL,
        finished_at TEXT,
        undone_at TEXT,
        stats TEXT NOT NULL DEFAULT '{}'
    );
    CREATE TABLE files(
        id TEXT PRIMARY KEY,                       -- SHA-256 вмісту
        size INTEGER NOT NULL,
        ext TEXT NOT NULL DEFAULT '',
        sniffed TEXT NOT NULL DEFAULT '',          -- тип за сигнатурою
        kind TEXT NOT NULL DEFAULT 'other',        -- image/document/video/audio/archive/other
        taken_at TEXT,                             -- найкраща відома дата (ISO, місцевий час)
        date_source TEXT,                          -- exif/document/video/filename/mtime/import
        width INTEGER, height INTEGER,
        pixel_hash TEXT,                           -- хеш декодованих пікселів
        dhash TEXT,                                -- перцептивний хеш (64 біти, hex)
        parse_state TEXT NOT NULL DEFAULT 'pending', -- pending/ok/no_reader/error
        reader TEXT, reader_version INTEGER,
        owner_id INTEGER REFERENCES users(id),
        sensitive INTEGER NOT NULL DEFAULT 0,      -- «Чутливе»
        delete_candidate INTEGER NOT NULL DEFAULT 0,
        trashed_at TEXT,
        batch_id INTEGER,
        added_at TEXT NOT NULL,
        extra TEXT NOT NULL DEFAULT '{}'
    );
    CREATE INDEX files_pixel ON files(pixel_hash);
    CREATE INDEX files_taken ON files(taken_at);
    CREATE TABLE locations(
        file_id TEXT NOT NULL REFERENCES files(id),
        volume_id INTEGER NOT NULL REFERENCES volumes(id),
        rel_path TEXT NOT NULL,
        verified_at TEXT,
        PRIMARY KEY(file_id, volume_id)
    );
    CREATE TABLE origins(
        id INTEGER PRIMARY KEY,
        file_id TEXT NOT NULL REFERENCES files(id),
        batch_id INTEGER,
        path TEXT NOT NULL,                        -- повний шлях, звідки взято
        rel TEXT NOT NULL,                         -- шлях відносно папки імпорту (з її назвою)
        mtime TEXT, ctime TEXT,
        parent_file_id TEXT,                       -- для вкладень листа
        seen_at TEXT NOT NULL,
        UNIQUE(file_id, path)
    );
    CREATE INDEX origins_file ON origins(file_id);
    CREATE TABLE labels(
        id INTEGER PRIMARY KEY,
        type TEXT NOT NULL,
        name TEXT NOT NULL,
        parent_id INTEGER NOT NULL DEFAULT 0,      -- 0 = корінь
        created_at TEXT NOT NULL,
        extra TEXT NOT NULL DEFAULT '{}',
        UNIQUE(type, parent_id, name)
    );
    CREATE TABLE file_labels(
        file_id TEXT NOT NULL REFERENCES files(id),
        label_id INTEGER NOT NULL REFERENCES labels(id),
        source TEXT NOT NULL,                      -- signal/model/story/example/user
        model TEXT NOT NULL DEFAULT '',            -- хто саме поставив (читач, модель, правило)
        sign INTEGER NOT NULL DEFAULT 1,           -- 1 = так, -1 = точно ні
        confidence REAL NOT NULL DEFAULT 1.0,
        confirmations INTEGER NOT NULL DEFAULT 1,
        solid INTEGER NOT NULL DEFAULT 0,          -- «залізобетон» — лише від користувача
        value TEXT,                                -- JSON: номер у серії, причина сумніву…
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY(file_id, label_id, source, model)
    );
    CREATE INDEX file_labels_label ON file_labels(label_id);
    CREATE TABLE results(
        file_id TEXT NOT NULL,
        step TEXT NOT NULL,                        -- text / exif / meta …
        model TEXT NOT NULL,                       -- читач або модель
        version INTEGER NOT NULL DEFAULT 1,
        status TEXT NOT NULL DEFAULT 'ok',         -- ok / degraded / error
        params TEXT NOT NULL DEFAULT '{}',
        data TEXT NOT NULL DEFAULT '{}',
        created_at TEXT NOT NULL,
        PRIMARY KEY(file_id, step, model)
    );
    CREATE TABLE tasks(
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL,                        -- parse / recheck / …
        file_id TEXT NOT NULL DEFAULT '',
        label_id INTEGER NOT NULL DEFAULT 0,
        priority INTEGER NOT NULL DEFAULT 50,      -- менше = раніше
        state TEXT NOT NULL DEFAULT 'queued',      -- queued / done / error
        attempts INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        created_at TEXT NOT NULL,
        done_at TEXT,
        UNIQUE(kind, file_id, label_id)
    );
    CREATE INDEX tasks_queue ON tasks(state, priority, id);
    CREATE TABLE journal(
        id INTEGER PRIMARY KEY,
        at TEXT NOT NULL,
        user_id INTEGER,
        batch_id INTEGER,
        action TEXT NOT NULL,
        entity TEXT NOT NULL,
        entity_id TEXT NOT NULL,
        data TEXT NOT NULL DEFAULT '{}'
    );
    CREATE VIRTUAL TABLE search USING fts5(
        file_id UNINDEXED, name, path, body, labels,
        tokenize = 'unicode61 remove_diacritics 2'
    );
    """,
    # 2: задачу «забирає» один виконавець (сторінка й командний рядок можуть працювати разом)
    2: """
    ALTER TABLE tasks ADD COLUMN started_at TEXT;
    """,
    # 3: ембединги (CLIP тощо) — з назвою й версією моделі; похідне, перераховується
    3: """
    CREATE TABLE embeddings(
        file_id TEXT NOT NULL,
        model TEXT NOT NULL,
        version INTEGER NOT NULL DEFAULT 1,
        dim INTEGER NOT NULL,
        vec BLOB NOT NULL,                         -- float32, нормований
        created_at TEXT NOT NULL,
        PRIMARY KEY(file_id, model)
    );
    """,
    4: """
    CREATE TABLE IF NOT EXISTS decisions(
        id INTEGER PRIMARY KEY,
        at TEXT NOT NULL,
        user_id INTEGER NOT NULL,
        action TEXT NOT NULL,
        files TEXT NOT NULL,
        labels TEXT NOT NULL,
        answered_proposal INTEGER NOT NULL,
        confidence REAL,
        evidence TEXT NOT NULL,
        versions TEXT NOT NULL,
        session TEXT,
        unanswered TEXT NOT NULL,
        details TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS decision_proposals(
        session TEXT NOT NULL,
        target TEXT NOT NULL,
        evidence TEXT NOT NULL,
        answered INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(session, target)
    );
    """,
    6: """
    ALTER TABLE legacy_file_labels ADD COLUMN attribution TEXT NOT NULL DEFAULT 'archive'
        CHECK(attribution IN ('archive','historical','user'));
    ALTER TABLE file_labels ADD COLUMN attribution TEXT NOT NULL DEFAULT 'archive'
        CHECK(attribution IN ('archive','historical','user'));
""" + ATTRIBUTION_TRIGGERS + """
    CREATE VIEW trusted_label_statements AS
        SELECT fl.file_id,i.legacy_id,fl.label_id,fl.user_id,fl.value
        FROM file_labels fl JOIN label_identifiers i ON i.id=fl.label_id
        JOIN labels l ON l.id=i.id
        WHERE fl.attribution='user' AND fl.source IN ('set','confirmed') AND fl.model='' AND l.service=0;
    CREATE TABLE label_suggestions(
        file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
        label_id INTEGER NOT NULL,
        sign INTEGER NOT NULL CHECK(sign IN (-1,1)),
        score REAL NOT NULL,
        prior REAL NOT NULL,
        impact REAL NOT NULL,
        evidence TEXT NOT NULL,
        PRIMARY KEY(file_id,label_id)
    );
    """,
    # 7: projection views and triggers without the "old" alias (archives that reached 5 or 6 before the fix)
    7: """
    DROP TRIGGER file_labels_attribution_insert;
    DROP TRIGGER file_labels_attribution_update;
    DROP VIEW legacy_label_projection;
    DROP VIEW legacy_membership_projection;
    DROP VIEW legacy_link_projection;
    """ + label_schema.PROJECTION_VIEWS + ATTRIBUTION_TRIGGERS,
}


def now() -> str:
    return datetime.now(timezone.utc).astimezone().replace(microsecond=0).isoformat()


def dumps(obj) -> str:
    return json.dumps(obj, ensure_ascii=False, separators=(",", ":"))


def connect(path) -> sqlite3.Connection:
    con = sqlite3.connect(str(path), timeout=30, check_same_thread=False)
    con.row_factory = sqlite3.Row
    label_schema.register(con)
    uuid_labels.register(con)
    con.execute("PRAGMA journal_mode=WAL")
    con.execute("PRAGMA foreign_keys=ON")
    con.execute("PRAGMA synchronous=NORMAL")
    return con


class LabelMigrationRequired(RuntimeError):
    pass


def schema_version(con):
    if not con.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta'").fetchone():
        return 0
    row = con.execute("SELECT value FROM meta WHERE key='schema_version'").fetchone()
    return int(row[0]) if row else 0


def migration_steps(current, target=SCHEMA_VERSION):
    """How many progress steps migrate() reports for this upgrade."""
    steps = 0
    for version in range(current + 1, target + 1):
        if version == 5:
            steps += label_schema.INSTALL_STEPS
        elif version == 6 and current:
            steps += 2
        elif current:
            steps += 1
    return steps


def migrate(con: sqlite3.Connection, *, allow_labels=False, target=SCHEMA_VERSION, verify=None, progress=SILENT):
    """All schema changes and the new version number commit together."""
    with con:
        if not con.in_transaction:
            con.execute("BEGIN IMMEDIATE")
        current = schema_version(con)
        if current and (current < 5 <= target or current < 8 <= target) and not allow_labels:
            raise LabelMigrationRequired("Для цього архіву потрібне окреме підтвердження міграції міток.")
        for version in range(current + 1, target + 1):
            if version == 5:
                label_schema.install(con, progress)
            elif version == 9:
                from . import event_review, label_links_text
                with progress.step("пропозиції автоматичних подій", con):
                    event_review.install(con)
                    label_links_text.install(con)
            elif version == 8:
                with progress.step("глобальні ID міток та призначень", con):
                    uuid_labels.install(con)
            elif not current:
                label_schema.statements(con, MIGRATIONS[version])
            else:
                with progress.step(f"оновлення схеми до версії {version}", con):
                    label_schema.statements(con, MIGRATIONS[version])
                    if version == 7 and current >= 5:
                        # Restore memberships that a deletion removed through the old views.
                        con.execute(label_schema.PROJECT_MEMBER.format(filter="1"))
            if version == 6 and current:
                rows = con.execute("SELECT COUNT(*) FROM legacy_file_labels").fetchone()[0]
                with progress.step(f"старі призначення міток стають неперевіреними ({rows} рядків)", con):
                    _establish_label_baseline(con)
            con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES('schema_version', ?)", (str(version),))
        return verify(con) if verify else max(current, target)


def _establish_label_baseline(con):
    """One-time upgrade for development archives with unreliable old attribution."""
    con.execute("""UPDATE legacy_file_labels SET attribution='historical'
                   WHERE label_id IN (SELECT id FROM legacy_labels
                                      WHERE type IN ('tag','entity','collection','smart','event'))""")
    con.execute("""INSERT INTO meta(key,value) SELECT 'label_learning_after',coalesce(max(id),0) FROM decisions""")
    con.execute("DELETE FROM meta WHERE key='fusion_same_thing'")
    con.execute("""DELETE FROM decision_proposals WHERE json_extract(evidence,'$.kind')='membership'""")
    con.execute("""DELETE FROM legacy_file_labels WHERE (model LIKE 'suggest:%' OR model LIKE 'user:%')
                   AND label_id IN (SELECT id FROM legacy_labels WHERE type='service')""")


def open_db(cfg):
    """Відкрити (і за потреби створити) базу: міграції, головний вузол, том за замовчуванням,
    користувач «я» з особистим простором."""
    con = connect(cfg.db_path)
    try:
        migrate(con)
    except Exception:
        con.close()
        raise
    with con:
        if not con.execute("SELECT 1 FROM nodes").fetchone():
            con.execute("INSERT INTO nodes(name, is_main) VALUES('головний', 1)")
        if not con.execute("SELECT 1 FROM volumes").fetchone():
            cfg.default_volume.mkdir(parents=True, exist_ok=True)
            con.execute("INSERT INTO volumes(node_id, name, path, kind) VALUES(1, 'Оригінали', ?, 'hdd')",
                        (str(cfg.default_volume),))
        if not con.execute("SELECT 1 FROM users").fetchone():
            con.execute("INSERT INTO users(name, role, created_at) VALUES('я', 'admin', ?)", (now(),))
    personal_space(con, 1)
    return con


# ---------------------------------------------------------------- мітки

def label_id(con, type_: str, name: str, parent: str | int = 0, extra: dict | None = None,
             *, author=None, space_level="own") -> str:
    name = name.strip()[:200] or "?"
    service = type_ in ("facet", "service", "space", "copies", "similar", "letter")
    scope = "shared" if service else space_level
    props = extra or {}
    if not con.in_transaction:
        con.execute("BEGIN IMMEDIATE")
    row = con.execute("""SELECT id FROM labels WHERE role=? AND context_parent=? AND name=? AND level=?
                         AND (level='shared' OR author IS ?)""", (type_, parent, name, scope, author)).fetchone()
    if row:
        return row[0]
    ident = str(uuid4())
    t = now()
    con.execute("""INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,properties,
                   created_at,updated_at,role,context_parent) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)""",
                (ident, name, label_schema.name_key(name), author, scope,
                 service, bool(props.get("sensitive") or (type_ == "service" and name == SENSITIVE)),
                 bool(props.get("nsfw")), dumps({k:v for k,v in props.items() if k != "part_of"}), t, t, type_, parent))
    if props.get("part_of"):
        con.execute("UPDATE label_details SET extra=json_set(extra,'$.part_of',?) WHERE id=?", (props["part_of"], ident))
    return ident


def facet(con, facet_name: str, value: str) -> str:
    """Мітка-значення фасету: facet('Рік', '2024') → «Рік › 2024»."""
    parent = label_id(con, "facet", facet_name)
    return label_id(con, "facet", str(value), parent)


def personal_space(con, user_id: int) -> str:
    with con:
        return label_id(con, "space", f"особисте:{user_id}")


def assign(con, file_id: str, lid: str, source: str, *, model: str = "", sign: int = 1,
           confidence: float = 1.0, value=None, confirm: bool = False, statement_source=None, attribution=None,
           user_id=1) -> None:
    """Поставити мітку файлу. Повторне призначення тим самим джерелом оновлює впевненість;
    confirm=True ще й рахує його як незалежне підтвердження."""
    t = now()
    val = None if value is None else dumps(value)
    if not con.in_transaction:
        con.execute("BEGIN IMMEDIATE")
    row = con.execute("""SELECT rowid,solid,source FROM file_labels WHERE file_id=? AND label_id=?
                         AND provenance=? AND model=? AND user_id IS ?""",
                      (file_id, lid, source, model, user_id if source == "user" else None)).fetchone()
    if row and row["solid"] and source != "user":
        return
    role = con.execute("SELECT role FROM labels WHERE id=?", (lid,)).fetchone()[0]
    kind = uuid_labels.source(role, source, model, statement_source or (row["source"] if row else None), confidence)
    vote = sign * min(.99, max(float.fromhex("0x1p-1022"), confidence))
    if row:
        con.execute("""UPDATE file_labels SET source=?,value=?,confidence=?,properties=?,updated_at=?,
                       confirmations=confirmations+?,attribution=coalesce(?,attribution) WHERE rowid=?""",
                    (kind, vote, confidence, val, t, int(confirm), attribution, row["rowid"]))
    else:
        con.execute("""INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,
                       confidence,properties,confirmations,created_at,updated_at,attribution,solid)
                       VALUES(?,?,?,?,?,?,?,?,?,1,?,?,?,?)""",
                    (file_id, lid, user_id if source == "user" else None, kind, model, source, vote, confidence,
                     val, t, t, attribution or "archive", int(source == "user")))


def unassign(con, file_id: str, lid: str, source: str, model: str = "") -> None:
    con.execute("DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source=? AND model=? AND solid=0",
                (file_id, lid, source, model))


def mark_uncertain(con, file_id: str, reason_key: str, reason: str, confidence: float = 0.4,
                   about: str | None = None) -> None:
    """Службова мітка «Невпевнено». reason_key — хто сумнівається (events, dates…), щоб
    потім зняти саме цей сумнів; about — мітка, щодо якої сумнів (тоді на сторінці є кнопки
    «так, належить / ні»)."""
    val = {"чому": reason}
    if about:
        val["мітка"] = about
    assign(con, file_id, label_id(con, "service", UNCERTAIN), "model", model=reason_key,
           confidence=confidence, value=val)


def clear_uncertain(con, file_id: str, reason_key: str) -> None:
    unassign(con, file_id, label_id(con, "service", UNCERTAIN), "model", reason_key)


# ---------------------------------------------------------------- журнал і черга

def log(con, action: str, entity: str, entity_id, data=None, batch_id=None, user_id=None) -> None:
    refs = label_schema.journal_refs(con, entity, entity_id, action, data or {})
    con.execute("""INSERT INTO journal(at,user_id,batch_id,action,entity,entity_id,data,label_refs)
                   VALUES(?,?,?,?,?,?,?,?)""",
                (now(), user_id, batch_id, action, entity, str(entity_id), dumps(data or {}), dumps(refs)))


def enqueue(con, kind: str, file_id: str = "", label: str | int = 0, priority: int = 50) -> None:
    con.execute("""INSERT INTO tasks(kind, file_id, label_id, priority, created_at) VALUES(?,?,?,?,?)
                   ON CONFLICT(kind, file_id, label_id) DO UPDATE SET state='queued', priority=MIN(priority, excluded.priority)""",
                (kind, file_id, label, priority, now()))


def save_result(con, file_id: str, step: str, model: str, data, *, version: int = 1,
                status: str = "ok", params=None) -> None:
    con.execute("""INSERT OR REPLACE INTO results(file_id, step, model, version, status, params, data, created_at)
                   VALUES(?,?,?,?,?,?,?,?)""",
                (file_id, step, model, version, status, dumps(params or {}), dumps(data), now()))


def get_result(con, file_id: str, step: str):
    row = con.execute("SELECT data FROM results WHERE file_id=? AND step=? ORDER BY created_at DESC LIMIT 1",
                      (file_id, step)).fetchone()
    return json.loads(row[0]) if row else None
