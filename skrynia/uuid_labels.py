"""Schema 8: use the existing UUID rows as the only writable label and membership records."""

import json

from . import label_schema


def source(role, provenance, model, statement, confidence):
    if role == "space" and model == "owner":
        return "service"
    if provenance == "user":
        return statement or "set"
    if role in ("service", "facet", "space", "copies", "similar", "letter"):
        return "service"
    if model in ("suggest", "clip-suggest") or (provenance == "model" and role == "event") or (
            model == "project" and confidence < 1):
        return "proposal"
    return "derived"


def register(con):
    con.create_function("membership_source", 5, source, deterministic=True)


LAYOUT = """
CREATE TABLE personal_label_names(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL REFERENCES users(id),
    name TEXT NOT NULL, name_key TEXT NOT NULL, PRIMARY KEY(user_id,label_id)
);
CREATE INDEX personal_names_prefix ON personal_label_names(user_id,name_key COLLATE NOCASE);
CREATE VIRTUAL TABLE personal_names_fts USING fts5(name_key,tokenize='trigram');
CREATE TRIGGER personal_names_insert AFTER INSERT ON personal_label_names BEGIN
    INSERT INTO personal_names_fts(rowid,name_key) VALUES(NEW.rowid,NEW.name_key);
END;
CREATE TRIGGER personal_names_update AFTER UPDATE ON personal_label_names BEGIN
    UPDATE personal_names_fts SET name_key=NEW.name_key WHERE rowid=OLD.rowid;
END;
CREATE TRIGGER personal_names_delete AFTER DELETE ON personal_label_names BEGIN
    DELETE FROM personal_names_fts WHERE rowid=OLD.rowid;
END;
ALTER TABLE labels ADD COLUMN role TEXT;
ALTER TABLE labels ADD COLUMN context_parent DEFAULT 0;
ALTER TABLE file_labels ADD COLUMN solid INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX label_context_name ON labels(role,context_parent,name,level,
    CASE WHEN level='own' THEN coalesce(author,0) ELSE 0 END) WHERE role IS NOT NULL;
"""

# These views give the processors their familiar column names. Both use UUIDs throughout.
VIEWS = """
CREATE VIEW label_details AS
    SELECT l.id,l.role AS type,coalesce(n.name,l.name) AS name,l.context_parent AS parent_id,l.created_at,
           CASE WHEN part.to_id IS NULL THEN l.properties ELSE json_set(l.properties,'$.part_of',part.to_id) END
           AS extra,l.author,l.level FROM labels l LEFT JOIN personal_label_names n
           ON n.label_id=l.id AND n.user_id=1 LEFT JOIN label_links part ON part.from_id=l.id AND part.legacy=2
           WHERE l.role IS NOT NULL;
CREATE VIEW label_statements AS
    SELECT rowid AS statement_row,file_id,label_id,user_id,provenance AS source,model,
           CASE WHEN value<0 THEN -1 ELSE 1 END AS sign,confidence,confirmations,solid,
           properties AS value,created_at,updated_at,
           CASE WHEN source IN ('set','confirmed') THEN source END AS statement_source,attribution
    FROM file_labels WHERE user_id IS NULL OR user_id=1;
CREATE VIEW trusted_label_statements AS
    SELECT f.file_id,f.label_id,f.user_id,f.value FROM file_labels f JOIN labels l ON l.id=f.label_id
    WHERE f.attribution='user' AND f.source IN ('set','confirmed') AND f.model='' AND l.service=0;
CREATE TRIGGER label_details_update INSTEAD OF UPDATE ON label_details BEGIN
    UPDATE labels SET name=CASE WHEN OLD.name<>NEW.name THEN NEW.name ELSE name END,
        name_key=CASE WHEN OLD.name<>NEW.name THEN label_name_key(NEW.name) ELSE name_key END,
        author=NEW.author,level=NEW.level,
        role=NEW.type,context_parent=NEW.parent_id,properties=json_remove(NEW.extra,'$.part_of'),
        service=NEW.type IN ('service','facet','space','copies','similar','letter'),
        sensitive=(NEW.type='service' AND NEW.name='Чутливе') OR coalesce(json_extract(NEW.extra,'$.sensitive'),0)<>0,
        nsfw=coalesce(json_extract(NEW.extra,'$.nsfw'),0)<>0,
        updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=OLD.id;
    DELETE FROM label_links WHERE from_id=OLD.id AND legacy=2
        AND to_id IS NOT json_extract(NEW.extra,'$.part_of');
    INSERT INTO label_links(from_id,to_id,strength,direction,source,confirmed,updated_at,legacy)
        SELECT OLD.id,l.id,.99,'from_to','user',1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),2
        FROM labels l WHERE l.id=json_extract(NEW.extra,'$.part_of')
        AND json_extract(OLD.extra,'$.part_of') IS NOT l.id
        ON CONFLICT(from_id,to_id,direction) DO UPDATE SET strength=.99,source='user',confirmed=1,
        legacy=2,updated_at=excluded.updated_at;
END;
CREATE TRIGGER label_details_delete INSTEAD OF DELETE ON label_details BEGIN
    DELETE FROM labels WHERE id=OLD.id;
END;
CREATE TRIGGER label_statements_delete INSTEAD OF DELETE ON label_statements BEGIN
    DELETE FROM file_labels WHERE rowid=OLD.statement_row;
END;
CREATE TRIGGER label_statements_update INSTEAD OF UPDATE ON label_statements BEGIN
    UPDATE file_labels SET source=membership_source((SELECT role FROM labels WHERE id=NEW.label_id),
        NEW.source,NEW.model,NEW.statement_source,NEW.confidence),
        value=NEW.sign*min(0.99,max(2.2250738585072014e-308,NEW.confidence)),
        confidence=NEW.confidence,confirmations=NEW.confirmations,solid=NEW.solid,
        properties=NEW.value,updated_at=NEW.updated_at,attribution=NEW.attribution
        WHERE rowid=OLD.statement_row;
END;
CREATE TRIGGER label_role_memberships AFTER UPDATE OF role ON labels WHEN OLD.role IS NOT NEW.role BEGIN
    UPDATE file_labels SET source=membership_source(NEW.role,provenance,model,source,confidence)
    WHERE label_id=NEW.id AND provenance<>'' AND provenance<>'user';
END;
"""

# Preserve independently authored links while refreshing edges derived from classification.
CONTEXT_LINKS = """
    INSERT OR IGNORE INTO label_links(from_id,to_id,strength,direction,source,confirmed,updated_at,legacy)
    SELECT NEW.id,to_id,0.99,'from_to',origin,origin='user',strftime('%Y-%m-%dT%H:%M:%fZ','now'),1
    FROM (
        SELECT id AS to_id,'archive' AS origin FROM labels WHERE id=NEW.context_parent
        UNION ALL SELECT label_id,
            CASE WHEN json_extract(NEW.properties,'$.kind') IS NOT NULL AND NEW.role<>'event'
                 AND json_extract(NEW.properties,'$.project_root') IS NULL THEN 'user' ELSE 'archive' END
            FROM label_slices WHERE name=legacy_slice(NEW.role,json_extract(NEW.properties,'$.kind'),
                (SELECT name FROM labels WHERE id=NEW.context_parent))
    ) WHERE to_id<>NEW.id AND NEW.role NOT IN ('service','space','copies','similar')
       AND (NEW.role<>'facet' OR NEW.context_parent<>0) ORDER BY origin DESC;
"""


def install(con):
    # Validate the old projections while both representations are available. A failure rolls back
    # the entire upgrade and leaves the old store intact.
    from .label_migration import _check_memberships, _check_labels_and_journal
    _check_memberships(con, lambda sql: con.execute(sql).fetchone()[0])
    _check_labels_and_journal(con)
    if con.execute("""SELECT 1 FROM legacy_file_labels lg JOIN label_identifiers i ON i.legacy_id=lg.label_id
                      JOIN file_labels f ON f.file_id=lg.file_id AND f.label_id=i.id
                        AND f.provenance=lg.source AND f.model=lg.model
                      WHERE f.attribution IS NOT lg.attribution LIMIT 1""").fetchone():
        raise ValueError("Походження призначень міток у старих таблицях не збігається.")
    for name, in con.execute("""SELECT name FROM sqlite_schema WHERE type='trigger' AND
            (tbl_name IN ('legacy_labels','legacy_file_labels') OR name LIKE 'file_labels_attribution_%')""").fetchall():
        con.execute(f'DROP TRIGGER "{name}"')
    label_schema.statements(con, LAYOUT)
    con.execute("""UPDATE labels AS l SET (role,context_parent,properties)=(
        SELECT lg.type,coalesce(parent.id,0),CASE WHEN json_type(lg.extra,'$.part_of')='integer'
          THEN json_set(lg.extra,'$.part_of',part.id) ELSE lg.extra END
        FROM label_identifiers i JOIN legacy_labels lg ON lg.id=i.legacy_id
        LEFT JOIN label_identifiers parent ON parent.legacy_id=lg.parent_id
        LEFT JOIN label_identifiers part ON part.legacy_id=json_extract(lg.extra,'$.part_of')
        WHERE i.id=l.id) WHERE id IN (SELECT id FROM label_identifiers) AND EXISTS
        (SELECT 1 FROM label_identifiers i JOIN legacy_labels lg ON lg.id=i.legacy_id WHERE i.id=l.id)""")
    con.execute("""UPDATE file_labels AS f SET solid=coalesce((
        SELECT lg.solid FROM label_identifiers i JOIN legacy_file_labels lg ON lg.label_id=i.legacy_id
        WHERE i.id=f.label_id AND lg.file_id=f.file_id AND lg.model=f.model AND lg.source=f.provenance),0)""")
    con.execute("""UPDATE label_links AS k SET legacy=2 WHERE k.direction='from_to' AND EXISTS (
        SELECT 1 FROM labels l WHERE l.id=k.from_id AND k.to_id=json_extract(l.properties,'$.part_of'))""")
    con.execute("CREATE UNIQUE INDEX label_part_origin ON label_links(from_id) WHERE legacy=2")
    con.execute("UPDATE labels SET properties=json_remove(properties,'$.part_of') WHERE json_type(properties,'$.part_of') IS NOT NULL")
    _references(con)
    label_schema.statements(con, """
DROP VIEW trusted_label_statements;
DROP VIEW legacy_membership_projection;
DROP VIEW legacy_label_projection;
DROP VIEW legacy_link_projection;
DROP TABLE legacy_file_labels;
DROP TABLE legacy_labels;
""")
    time_slice = label_schema.ensure_slice(con, "Час")
    # Older templates placed date values under the metadata/date slice.
    con.execute("""DELETE FROM label_links WHERE legacy=1 AND to_id IN (
        SELECT label_id FROM label_slices WHERE name='Дата') AND from_id IN (
        SELECT child.id FROM labels child JOIN labels parent ON parent.id=child.context_parent
        WHERE child.role='facet' AND parent.name='Дата')""")
    con.execute("""INSERT OR IGNORE INTO label_links
        SELECT child.id,?,.99,'from_to','archive',0,child.updated_at,1 FROM labels child
        JOIN labels parent ON parent.id=child.context_parent WHERE child.role='facet' AND parent.name='Дата'""",
                (time_slice,))
    label_schema.statements(con, VIEWS)
    label_schema.statements(con, f"""
CREATE TRIGGER label_context_insert AFTER INSERT ON labels WHEN NEW.role IS NOT NULL BEGIN
{CONTEXT_LINKS}
END;
CREATE TRIGGER label_context_update AFTER UPDATE OF role,context_parent,properties ON labels
WHEN NEW.role IS NOT NULL AND (OLD.role IS NOT NEW.role OR OLD.context_parent IS NOT NEW.context_parent
 OR json_extract(OLD.properties,'$.kind') IS NOT json_extract(NEW.properties,'$.kind')
 OR json_extract(OLD.properties,'$.project_root') IS NOT json_extract(NEW.properties,'$.project_root')) BEGIN
    DELETE FROM label_links WHERE from_id=NEW.id AND legacy=1;
{CONTEXT_LINKS}
END;
""")


def _references(con):
    # IDs embedded in archived decisions stay in their original evidence; label_uuids identifies
    # their subjects. Active records, including a question displayed before upgrade, use UUIDs.
    for table in ("tasks", "label_suggestions"):
        orphaned = con.execute(f"""SELECT DISTINCT label_id FROM {table}
            WHERE typeof(label_id)='integer' AND label_id>0
            AND label_id NOT IN (SELECT legacy_id FROM label_identifiers)""").fetchall()
        label_schema.resolve_legacy(con, [row[0] for row in orphaned])
        con.execute(f"""UPDATE {table} SET label_id=i.id FROM label_identifiers i
                        WHERE {table}.label_id=i.legacy_id""")
    for key in ("мітка", "дублі"):
        path = "$." + key
        con.execute("""UPDATE file_labels SET properties=json_set(properties,?,i.id)
                       FROM label_identifiers i WHERE json_extract(properties,?)=i.legacy_id
                       AND json_type(properties,?)='integer'""", (path, path, path))
    for prefix in ("events:", "suggest:", "user:"):
        con.execute("""UPDATE file_labels SET model=?||i.id FROM label_identifiers i
                       WHERE model LIKE ? AND i.legacy_id=cast(substr(model,?) AS INTEGER)
                       AND model=?||i.legacy_id""", (prefix, prefix+"%", len(prefix)+1, prefix))
    for key in ("labels_distinct", "dismissed_events"):
        label_schema.sync_meta(con, key)
        con.execute("UPDATE meta SET value=(SELECT value FROM meta WHERE key=?) WHERE key=?", (key+"_uuid", key))
    for row in con.execute("SELECT rowid,session,evidence FROM decision_proposals").fetchall():
        data = json.loads(row["evidence"])
        data["labels"] = label_schema.resolve_legacy(con, data["labels"])
        target = label_schema.dump([data["files"], data["labels"], data["kind"]])
        con.execute("UPDATE decision_proposals SET target=?,evidence=? WHERE rowid=?",
                    (target, label_schema.dump(data), row["rowid"]))
