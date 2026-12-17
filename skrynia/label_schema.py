"""UUID labels and links, with projections for processing that still uses integer IDs."""

import json
import re
import sqlite3
import unicodedata
from uuid import uuid4

from . import tree
from .progress import SILENT

CYRILLIC = str.maketrans(dict(zip(
    "абвгґдеєжзиіїйклмнопрстуфхцчшщьюя",
    "a b v h g d e ye zh z y i yi y k l m n o p r s t u f kh ts ch sh shch _ yu ya".split(),
)))
CYRILLIC[ord("ь")] = ""


def name_key(name):
    """Fold Ukrainian spelling and common English vowel spellings for label lookup."""
    words = re.findall(r"[^\W_]+", unicodedata.normalize("NFKC", name).casefold())
    folded = []
    for word in words:
        if word.isascii():
            # The English long i in «Shrike» is written «ай» in Ukrainian («Шрайк»).
            word = re.sub(r"i([bcdfghklmnprstvwz]+)e$", r"ay\1", word)
            word = re.sub(r"igh(?=t|$)", "ay", word)
        folded.append(word.translate(CYRILLIC))
    return " ".join(folded)


def slice_name(type_, kind, facet):
    if kind and type_ in ("tag", "entity", "collection", "smart") and kind.casefold() not in tree.KIND_BRANCH:
        return kind.strip().capitalize() or tree.NEUTRAL
    branch, group = tree.branch_of(type_, kind, facet)
    return group or branch


def ensure_slice(con, name, parent=None):
    row = con.execute("SELECT label_id FROM label_slices WHERE name=?", (name,)).fetchone()
    if row:
        return row[0]
    ident = str(uuid4())
    con.execute("""INSERT INTO labels(id,name,name_key,level,service,sensitive,nsfw,created_at,updated_at)
                   VALUES(?,?,?, 'shared', ?, 0, 0, datetime('now'), datetime('now'))""",
                (ident, name, name_key(name), name == tree.SERVICE))
    con.execute("INSERT INTO label_slices VALUES(?,?,?)", (ident, parent, name))
    return ident


def register(con):
    con.create_function("label_uuid", 0, lambda: str(uuid4()))
    con.create_function("label_name_key", 1, name_key, deterministic=True)
    con.create_function("legacy_slice", 3, slice_name, deterministic=True)


# The table alias in these views must not be "old" or "new": inside a trigger, "old.rowid" in a view resolves
# to the trigger's OLD row, so "legacy_rowid=NEW.rowid" matched every row. Each change to one legacy membership
# then rewrote all memberships (quadratic time), and a deletion removed every projected membership.
# Schema 7 recreates the views in archives that were migrated with the old definitions.
PROJECTION_VIEWS = """
CREATE VIEW legacy_label_projection AS
    SELECT lg.id AS legacy_id, ident.id, lg.name, label_name_key(lg.name) AS name_key,
           lg.author, coalesce(lg.level,'own') AS level,
           lg.type IN ('service','facet','space','copies','similar','letter') AS service,
           lg.name='Чутливе' AND lg.type='service' OR coalesce(json_extract(lg.extra,'$.sensitive'),0)<>0 AS sensitive,
           coalesce(json_extract(lg.extra,'$.nsfw'),0)<>0 AS nsfw,
           json_remove(lg.extra,'$.kind','$.part_of','$.aliases') AS properties, lg.created_at
    FROM legacy_labels lg JOIN label_identifiers ident ON ident.legacy_id=lg.id;

CREATE VIEW legacy_membership_projection AS
    -- The minimum positive normal float retains the direction of a legacy zero-confidence statement.
    SELECT lg.rowid AS legacy_rowid, lg.label_id AS legacy_label_id, lg.file_id, ident.id AS label_id,
           CASE WHEN lg.source='user' THEN 1 END AS user_id,
           CASE WHEN lg.model='owner' AND l.type='space' THEN 'service'
                WHEN lg.source='user' THEN coalesce(lg.statement_source,'set')
                WHEN l.type IN ('service','facet','space','copies','similar','letter') THEN 'service'
                WHEN lg.model IN ('suggest','clip-suggest') OR (lg.source='model' AND l.type='event')
                     OR (lg.model='project' AND lg.confidence<1) THEN 'proposal'
                ELSE 'derived' END AS source,
           lg.model, lg.source AS provenance, lg.sign * min(0.99,max(2.2250738585072014e-308,lg.confidence)) AS value,
           lg.confidence, lg.value AS properties, lg.confirmations, lg.created_at, lg.updated_at
    FROM legacy_file_labels lg
    JOIN label_identifiers ident ON ident.legacy_id=lg.label_id
    JOIN legacy_labels l ON l.id=lg.label_id;

CREATE VIEW legacy_link_projection AS
    SELECT lg.id AS legacy_id, src.id AS from_id,
           coalesce(dest.id, ls.label_id, service_slice.label_id) AS to_id,
           CASE WHEN dest.id IS NOT NULL THEN 'user'
                WHEN json_extract(lg.extra,'$.kind') IS NOT NULL AND lg.type<>'event'
                     AND json_extract(lg.extra,'$.project_root') IS NULL THEN 'user'
                ELSE 'archive' END AS source
    FROM legacy_labels lg JOIN label_identifiers src ON src.legacy_id=lg.id
    LEFT JOIN legacy_labels parent ON parent.id=lg.parent_id
    LEFT JOIN legacy_labels part ON part.id=json_extract(lg.extra,'$.part_of') AND part.id<>lg.id
    LEFT JOIN label_identifiers dest ON dest.legacy_id=part.id
    LEFT JOIN label_slices ls ON ls.name=legacy_slice(lg.type,json_extract(lg.extra,'$.kind'),parent.name)
    LEFT JOIN label_slices service_slice ON lg.type='facet' AND service_slice.name='Метадані'
    WHERE lg.type NOT IN ('service','space','copies','similar')
      AND (lg.type<>'facet' OR lg.parent_id<>0)
    UNION ALL
    SELECT lg.id, src.id, parent.id, 'archive'
    FROM legacy_labels lg JOIN label_identifiers src ON src.legacy_id=lg.id
    JOIN legacy_labels p ON p.id=lg.parent_id
    JOIN label_identifiers parent ON parent.legacy_id=p.id
    WHERE lg.id<>p.id
    UNION ALL
    SELECT lg.id, src.id, ls.label_id,
           CASE WHEN json_extract(lg.extra,'$.kind') IS NOT NULL AND lg.type<>'event'
                     AND json_extract(lg.extra,'$.project_root') IS NULL THEN 'user' ELSE 'archive' END
    FROM legacy_labels lg JOIN label_identifiers src ON src.legacy_id=lg.id
    LEFT JOIN legacy_labels parent ON parent.id=lg.parent_id
    JOIN label_slices ls ON ls.name=legacy_slice(lg.type,json_extract(lg.extra,'$.kind'),parent.name)
    WHERE json_extract(lg.extra,'$.part_of') IS NOT NULL
      AND lg.type NOT IN ('service','space','copies','similar');
"""

SCHEMA = """
ALTER TABLE labels RENAME TO legacy_labels;
ALTER TABLE file_labels RENAME TO legacy_file_labels;
ALTER TABLE legacy_labels ADD COLUMN author INTEGER REFERENCES users(id);
ALTER TABLE legacy_labels ADD COLUMN level TEXT CHECK(level IN ('own','shared'));
ALTER TABLE legacy_file_labels ADD COLUMN statement_source TEXT CHECK(statement_source IN ('set','confirmed'));

CREATE TABLE label_identifiers(
    legacy_id INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE
);
CREATE TABLE labels(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    author INTEGER REFERENCES users(id),
    level TEXT NOT NULL CHECK(level IN ('own','shared')),
    service INTEGER NOT NULL CHECK(service IN (0,1)),
    sensitive INTEGER NOT NULL CHECK(sensitive IN (0,1)),
    nsfw INTEGER NOT NULL CHECK(nsfw IN (0,1)),
    properties TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX labels_name_key ON labels(name_key COLLATE NOCASE);
CREATE INDEX labels_scope ON labels(level, author);
CREATE VIRTUAL TABLE label_names USING fts5(name_key, tokenize='trigram');

CREATE TABLE label_links(
    from_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    to_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    strength REAL NOT NULL CHECK(strength BETWEEN -0.99 AND 0.99),
    direction TEXT NOT NULL CHECK(direction IN ('none','from_to')),
    source TEXT NOT NULL CHECK(source IN ('archive','user')),
    confirmed INTEGER NOT NULL CHECK(confirmed IN (0,1)),
    updated_at TEXT NOT NULL,
    legacy INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(from_id, to_id, direction),
    CHECK(from_id <> to_id)
);
CREATE INDEX label_links_to ON label_links(to_id);
CREATE TABLE label_slices(
    label_id TEXT PRIMARY KEY REFERENCES labels(id),
    parent_id TEXT REFERENCES label_slices(label_id),
    name TEXT NOT NULL UNIQUE
);
CREATE VIEW label_placements AS
    SELECT link.from_id AS id, root.name AS branch,
           CASE WHEN part.parent_id IS NOT NULL THEN part.name END AS sub,
           link.confirmed, link.strength
    FROM label_links link JOIN label_slices part ON part.label_id=link.to_id
    JOIN label_slices root ON root.label_id=coalesce(part.parent_id,part.label_id)
    WHERE link.direction='from_to' AND link.strength>0;
CREATE TABLE label_use(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id),
    opens INTEGER NOT NULL,
    PRIMARY KEY(label_id,user_id)
);
CREATE TABLE file_labels(
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER REFERENCES users(id),
    source TEXT NOT NULL CHECK(source IN ('set','confirmed','proposal','derived','service')),
    model TEXT NOT NULL,
    provenance TEXT NOT NULL DEFAULT '',
    value REAL NOT NULL CHECK(value BETWEEN -0.99 AND 0.99),
    confidence REAL NOT NULL,
    properties TEXT,
    confirmations INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX file_label_origin ON file_labels(file_id,label_id,coalesce(user_id,0),source,model,provenance);
CREATE INDEX file_labels_by_label ON file_labels(label_id, file_id);

ALTER TABLE journal ADD COLUMN label_refs TEXT NOT NULL DEFAULT '[]';
ALTER TABLE decisions ADD COLUMN label_uuids TEXT NOT NULL DEFAULT '[]';

""" + PROJECTION_VIEWS

# Old hierarchy and kind assignments were explicit links, not estimated similarities.
# Use the highest bounded vote until link strengths are learned. Keep provenance per edge.
PROJECT_LINKS = """
    INSERT OR IGNORE INTO label_links(from_id,to_id,strength,direction,source,confirmed,updated_at,legacy)
    SELECT from_id,to_id,0.99,'from_to',source,source='user',strftime('%Y-%m-%dT%H:%M:%fZ','now'),1
    FROM legacy_link_projection
    WHERE to_id IS NOT NULL AND from_id<>to_id {filter}
    ORDER BY source DESC;
"""

PROJECT_LABEL = """
    INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,properties,created_at,updated_at)
    SELECT id,name,name_key,author,level,service,sensitive,nsfw,properties,created_at,{updated}
    FROM legacy_label_projection WHERE {filter}
    ON CONFLICT(id) DO UPDATE SET name=excluded.name,name_key=excluded.name_key,author=excluded.author,
        level=excluded.level,service=excluded.service,sensitive=excluded.sensitive,nsfw=excluded.nsfw,
        properties=excluded.properties,updated_at=excluded.updated_at;
"""

PROJECT_MEMBER = """
    INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,properties,confirmations,created_at,updated_at)
    SELECT file_id,label_id,user_id,source,model,provenance,value,confidence,properties,confirmations,created_at,updated_at
    FROM legacy_membership_projection WHERE {filter}
    ON CONFLICT DO UPDATE SET
        value=excluded.value,confidence=excluded.confidence,properties=excluded.properties,
        confirmations=excluded.confirmations,updated_at=excluded.updated_at;
"""

# A compatibility row can change from set to confirmed. Delete the projection of its previous source first.
DELETE_MEMBER = """
    DELETE FROM file_labels WHERE (file_id,label_id,coalesce(user_id,0),source,model,provenance) IN (
        SELECT file_id,label_id,coalesce(user_id,0),source,model,provenance FROM legacy_membership_projection WHERE legacy_rowid=OLD.rowid
    );
"""


def statements(con, sql):
    """Execute complete statements inside the caller's transaction (executescript commits first)."""
    pending = ""
    for line in sql.splitlines(keepends=True):
        pending += line
        if sqlite3.complete_statement(pending):
            con.execute(pending)
            pending = ""
    if pending.strip():
        raise ValueError("incomplete label migration SQL")


# Steps reported by install(); label_migration counts them for "step N of M".
INSTALL_STEPS = 7


def install(con, progress=SILENT):
    with progress.step("нова схема міток", con):
        _install_schema(con)
    with progress.step("твої підтвердження з журналу рішень", con):
        _mark_confirmations(con)
    with progress.step("нові номери міток", con):
        con.execute("INSERT INTO label_identifiers SELECT id,label_uuid() FROM legacy_labels")
        con.execute(PROJECT_LABEL.format(updated="created_at", filter="1"))
    rows = con.execute("SELECT COUNT(*) FROM legacy_file_labels").fetchone()[0]
    with progress.step(f"перенесення призначень міток ({rows} рядків)", con):
        con.execute(PROJECT_MEMBER.format(filter="1"))
    with progress.step("групи й зв’язки міток", con):
        _project_links(con)
    with progress.step("тригери сумісності", con):
        _install_triggers(con)
    with progress.step("посилання на мітки в журналі й рішеннях", con):
        migrate_references(con, progress)


def _install_schema(con):
    statements(con, SCHEMA)
    con.execute("""UPDATE legacy_labels SET level='shared'
                   WHERE type IN ('service','facet','space','copies','similar','letter')""")
    con.execute("""UPDATE legacy_labels SET author=(SELECT MIN(id) FROM users)
                   WHERE type IN ('tag','entity','smart') OR json_extract(extra,'$.renamed')
                   OR json_extract(extra,'$.made_by')='user'
                   OR id IN (SELECT label_id FROM legacy_file_labels WHERE source='user')""")


def _mark_confirmations(con):
    answered = {}
    for action, files, labels in con.execute(
            "SELECT action,files,labels FROM decisions WHERE action IN ('confirm','set','reject','remove') ORDER BY id"):
        for fid in json.loads(files):
            for lid in json.loads(labels):
                answered[fid, lid] = action
    con.executemany("""UPDATE legacy_file_labels SET statement_source='confirmed'
                       WHERE file_id=? AND label_id=? AND source='user' AND sign=1""",
                    (pair for pair, action in answered.items() if action == "confirm"))


def _project_links(con):
    anchors = {name: ensure_slice(con, name) for name in tree.BRANCHES}
    for branch, group in sorted(set(tree.KIND_BRANCH.values()) | set(tree.FACET_BRANCH.values()),
                                key=lambda pair: (pair[0], pair[1] or "")):
        if group and group not in anchors:
            anchors[group] = ensure_slice(con, group, anchors[branch])
    for type_, kind in con.execute("""SELECT DISTINCT type,json_extract(extra,'$.kind') FROM legacy_labels
                                    WHERE json_type(extra,'$.kind')='text'"""):
        name = slice_name(type_, kind, None)
        if name not in anchors:
            anchors[name] = ensure_slice(con, name, anchors[tree.NEUTRAL])
    con.execute(PROJECT_LINKS.format(filter=""))
    con.execute("INSERT INTO label_names(rowid,name_key) SELECT rowid,name_key FROM labels")


def _install_triggers(con):
    statements(con, f"""
    CREATE TRIGGER labels_names_insert AFTER INSERT ON labels BEGIN
        INSERT INTO label_names(rowid,name_key) VALUES(NEW.rowid,NEW.name_key);
    END;
    CREATE TRIGGER labels_names_delete AFTER DELETE ON labels BEGIN
        DELETE FROM label_names WHERE rowid=OLD.rowid;
    END;
    CREATE TRIGGER labels_names_update AFTER UPDATE OF name_key ON labels WHEN OLD.name_key<>NEW.name_key BEGIN
        UPDATE label_names SET name_key=NEW.name_key WHERE rowid=NEW.rowid;
    END;
    CREATE TRIGGER legacy_labels_insert AFTER INSERT ON legacy_labels BEGIN
        INSERT INTO label_identifiers VALUES(NEW.id,label_uuid());
        {PROJECT_LABEL.format(updated='created_at', filter='legacy_id=NEW.id')}
        {PROJECT_LINKS.format(filter='AND legacy_id=NEW.id')}
    END;
    CREATE TRIGGER legacy_labels_update AFTER UPDATE ON legacy_labels BEGIN
        {PROJECT_LABEL.format(updated="strftime('%Y-%m-%dT%H:%M:%fZ','now')", filter='legacy_id=NEW.id')}
        DELETE FROM label_links WHERE legacy=1 AND from_id=(SELECT id FROM label_identifiers WHERE legacy_id=NEW.id);
        {PROJECT_LINKS.format(filter='AND legacy_id=NEW.id')}
    END;
    CREATE TRIGGER legacy_labels_memberships AFTER UPDATE OF type ON legacy_labels WHEN OLD.type<>NEW.type BEGIN
        DELETE FROM file_labels WHERE label_id=(SELECT id FROM label_identifiers WHERE legacy_id=NEW.id)
            AND provenance<>'';
        {PROJECT_MEMBER.format(filter='legacy_label_id=NEW.id')}
    END;
    CREATE TRIGGER legacy_labels_delete AFTER DELETE ON legacy_labels BEGIN
        DELETE FROM labels WHERE id=(SELECT id FROM label_identifiers WHERE legacy_id=OLD.id);
    END;
    CREATE TRIGGER legacy_membership_insert AFTER INSERT ON legacy_file_labels BEGIN
        {PROJECT_MEMBER.format(filter='legacy_rowid=NEW.rowid')}
    END;
    CREATE TRIGGER legacy_membership_before_update BEFORE UPDATE ON legacy_file_labels
    WHEN OLD.file_id<>NEW.file_id OR OLD.label_id<>NEW.label_id OR OLD.source<>NEW.source OR OLD.model<>NEW.model
         OR OLD.statement_source IS NOT NEW.statement_source
         OR (OLD.model='project' AND (OLD.confidence<1)<>(NEW.confidence<1)) BEGIN
        {DELETE_MEMBER}
    END;
    CREATE TRIGGER legacy_membership_update AFTER UPDATE ON legacy_file_labels BEGIN
        {PROJECT_MEMBER.format(filter='legacy_rowid=NEW.rowid')}
    END;
    CREATE TRIGGER legacy_membership_delete BEFORE DELETE ON legacy_file_labels BEGIN
        {DELETE_MEMBER}
    END;
    """)


def uuid_text(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", value)


def existing_id(con, value):
    """Resolve old URLs and historical journal entries without allocating an identifier."""
    if uuid_text(value):
        return value
    if str(value).isascii() and str(value).isdigit() and len(str(value)) <= 19:
        row = con.execute("SELECT id FROM label_identifiers WHERE legacy_id=?", (str(value),)).fetchone()
        if row:
            return row[0]
    return None


def resolve_legacy(con, ids):
    """Keep legacy references resolvable even after a label is deleted."""
    result = []
    seen = set()
    for legacy_id in ids:
        if isinstance(legacy_id, str) and uuid_text(legacy_id):
            if legacy_id not in seen:
                result.append(legacy_id)
                seen.add(legacy_id)
            continue
        if not isinstance(legacy_id, (str, int)) or not str(legacy_id).isascii() or not str(legacy_id).isdigit():
            continue
        key = int(legacy_id)
        if not 0 < key <= 2**63 - 1 or key in seen:
            continue
        seen.add(key)
        row = con.execute("SELECT id FROM label_identifiers WHERE legacy_id=?", (key,)).fetchone()
        if row is None:
            ident = str(uuid4())
            con.execute("INSERT INTO label_identifiers VALUES(?,?)", (key, ident))
        else:
            ident = row[0]
        result.append(ident)
    return result


def journal_refs(con, entity, entity_id, action, data):
    ids = [entity_id] if entity == "label" else []
    ids.extend(data.get(key) for key in ("label", "ціле", "з", "дублі"))
    if action == "adopt":
        ids.append(data.get("from"))
    if action == "merge-auto":
        ids.append((data.get("src") or {}).get("id"))
    return resolve_legacy(con, ids)


def dump(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":"))


def migrate_references(con, progress=SILENT):
    rows = con.execute("SELECT id,entity,entity_id,action,data FROM journal").fetchall()
    for done, row in enumerate(rows, 1):
        refs = journal_refs(con, row["entity"], row["entity_id"], row["action"], json.loads(row["data"]))
        con.execute("UPDATE journal SET label_refs=? WHERE id=?", (dump(refs), row["id"]))
        progress.count(done, len(rows), "записи журналу")
    rows = con.execute("SELECT id,labels FROM decisions").fetchall()
    for done, row in enumerate(rows, 1):
        refs = resolve_legacy(con, json.loads(row["labels"]))
        con.execute("UPDATE decisions SET label_uuids=? WHERE id=?", (dump(refs), row["id"]))
        progress.count(done, len(rows), "рішення")
    sync_meta(con, "labels_distinct")
    sync_meta(con, "dismissed_events")


def sync_meta(con, key):
    row = con.execute("SELECT value FROM meta WHERE key=?", (key,)).fetchone()
    if row is None:
        return
    data = json.loads(row[0])
    if key == "labels_distinct":
        data = [resolve_legacy(con, group) for group in data]
    else:
        # Dismissed groups in released archives contain SHA-256 file IDs. Older integer references,
        # if present, are carried across without interpreting file hashes as IDs.
        data = [[(resolve_legacy(con, [item]) or [item])[0] if isinstance(item, int) else item for item in group]
                for group in data]
    con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)", (key + "_uuid", dump(data)))


def _distance(left, right):
    """Edit distance with an adjacent transposition counted as one mistyped pair."""
    previous = list(range(len(right) + 1))
    before_previous = previous
    for i, a in enumerate(left, 1):
        current = [i]
        for j, b in enumerate(right, 1):
            current.append(min(current[-1] + 1, previous[j] + 1, previous[j - 1] + (a != b)))
            if i > 1 and j > 1 and a == right[j - 2] and left[i - 2] == b:
                current[j] = min(current[j], before_previous[j - 2] + 1)
        before_previous, previous = previous, current
    return previous[-1]


def search(con, name, *, user_id=1, limit=20):
    """Return visible label names from indexed prefix and trigram candidates."""
    key = name_key(name[:200])
    if not key:
        return []
    def matches(table, index, personal):
        if personal:
            fields = """SELECT l.id,n.name,n.name_key FROM personal_label_names n JOIN labels l ON l.id=n.label_id
                        WHERE n.user_id=:viewer AND (l.level='shared' OR l.author IS NULL OR l.author=:viewer)"""
        else:
            fields = """SELECT l.id,l.name,l.name_key FROM labels l
                        WHERE (l.level='shared' OR l.author IS NULL OR l.author=:viewer)
                        AND NOT EXISTS (SELECT 1 FROM personal_label_names n
                                        WHERE n.user_id=:viewer AND n.label_id=l.id)"""
        fields += " AND l.service=0"
        params = {"viewer": user_id, "key": key, "prefix": key + "%", "cap": limit}
        direct = con.execute(fields + f" AND {table}.name_key LIKE :prefix ORDER BY {table}.name_key<>:key,"
                             f" {table}.name_key COLLATE NOCASE,l.id LIMIT :cap", params).fetchall()
        if len(key) < 3 or len(direct) >= limit:
            return direct
        grams = sorted({key[i:i+3] for i in range(len(key)-2)})
        params.update(search=" OR ".join('"' + gram + '"' for gram in grams), cap=max(100, limit))
        fuzzy = con.execute(fields + f" AND {table}.rowid IN (SELECT rowid FROM {index} WHERE {index} MATCH "
                            ":search ORDER BY rank LIMIT :cap)", params)
        return direct + [r for r in fuzzy if _distance(key, r["name_key"]) <= 1]

    found = {r["id"]: r for r in matches("l", "label_names", False) + matches("n", "personal_names_fts", True)}
    found = {lid: dict(r, alias=None) for lid, r in found.items()}
    aliases = con.execute("""SELECT l.id,coalesce(n.name,l.name) AS name,coalesce(n.name_key,l.name_key) AS name_key,
                             a.alias FROM label_aliases a JOIN labels l ON l.id=a.label_id
                             LEFT JOIN personal_label_names n ON n.label_id=l.id AND n.user_id=a.user_id
                             WHERE a.user_id=? AND a.name_key LIKE ? AND l.service=0
                             AND (l.level='shared' OR l.author IS NULL OR l.author=?)
                             ORDER BY a.folded<>?,a.alias,l.id LIMIT ?""",
                          (user_id, key+"%", user_id, name.casefold(), limit))
    for r in aliases:
        prior = found.get(r["id"])
        if not prior or (not prior["alias"] and not prior["name"].casefold().startswith(name.casefold())):
            found[r["id"]] = dict(r)
    return sorted(found.values(), key=lambda r: (r["name"].casefold() != name.casefold(),
                        (r["alias"] or "").casefold() != name.casefold(), r["name_key"] != key,
                        not r["name_key"].startswith(key), r["name_key"], r["id"]))[:limit]


def set_personal_name(con, label, user, name):
    """Store the viewer's name for a shared label under its stable UUID."""
    con.execute("""INSERT INTO personal_label_names(label_id,user_id,name,name_key)
                   SELECT id,?,?,? FROM labels WHERE id=? AND level='shared'
                   ON CONFLICT(user_id,label_id) DO UPDATE SET name=excluded.name,name_key=excluded.name_key""",
                (user, name, name_key(name), label))
