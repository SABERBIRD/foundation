"""Keep the event engine's evidence separate from the memberships shown as applied."""
from . import label_schema


def install(con):
    # An explicit rename covers the members seen when the user gave the event its name.
    # For pre-snapshot renames, the journal time bounds which files were present.
    con.execute("""WITH renames AS (
        SELECT coalesce(i.id, json_extract(s.value,'$.id')) AS lid,
               json_extract(s.value,'$.members') AS members
        FROM decisions d,json_each(d.evidence,'$.labels') s
        LEFT JOIN label_identifiers i ON i.legacy_id=json_extract(s.value,'$.id')
        WHERE d.action='rename' AND d.user_id=1 AND json_type(s.value,'$.members')='array'
    ), approved AS (
        SELECT lid,json_extract(m.value,'$.file_id') AS fid FROM renames,json_each(members) m
        WHERE json_extract(m.value,'$.sign')=1
    )
    UPDATE file_labels AS f SET model='retained-event:'||model,source='derived'
    WHERE source='proposal' AND provenance='model' AND label_id IN
        (SELECT id FROM labels WHERE role='event' AND (json_extract(properties,'$.renamed')=1 OR id IN (SELECT lid FROM renames)))
    AND ((NOT EXISTS (SELECT 1 FROM renames WHERE lid=f.label_id) AND EXISTS (
            SELECT 1 FROM journal j WHERE j.action='rename' AND j.user_id=1 AND j.at>=f.created_at
            AND (j.entity_id=f.label_id OR EXISTS (SELECT 1 FROM json_each(j.label_refs) ref WHERE ref.value=f.label_id))))
         OR EXISTS (SELECT 1 FROM approved WHERE lid=f.label_id AND fid=f.file_id))""")
    label_schema.statements(con, """
CREATE TABLE previously_adopted_events (
    label_id TEXT REFERENCES labels(id) ON DELETE CASCADE,
    file_id TEXT REFERENCES files(id) ON DELETE CASCADE,
    PRIMARY KEY(label_id,file_id)
);
INSERT OR IGNORE INTO previously_adopted_events(label_id,file_id)
 SELECT l.id,f.id FROM decisions d,json_each(d.files) member
 JOIN files f ON f.id=member.value
 LEFT JOIN label_identifiers i ON i.legacy_id=json_extract(d.details,'$.adopted_from')
 JOIN labels l ON l.id=coalesce(i.id,json_extract(d.details,'$.adopted_from'))
 WHERE d.user_id=1 AND d.action IN ('set','confirm') AND l.role='event';
CREATE VIEW finding_candidates AS
 SELECT f.rowid AS statement_row,f.label_id,f.file_id,f.updated_at,f.confidence
 FROM file_labels f JOIN labels l ON l.id=f.label_id
 WHERE l.service=0 AND f.source='proposal' AND f.value>0;
CREATE VIEW event_candidates AS
 SELECT c.* FROM finding_candidates c JOIN labels l ON l.id=c.label_id WHERE l.role='event';
CREATE VIEW applied_file_labels AS
 SELECT f.* FROM file_labels f WHERE NOT EXISTS
 (SELECT 1 FROM finding_candidates c WHERE c.statement_row=f.rowid);
CREATE VIEW applied_statements AS
 SELECT s.* FROM label_statements s WHERE NOT EXISTS
 (SELECT 1 FROM finding_candidates c WHERE c.statement_row=s.statement_row);
""")
    from .process import reindex_labels
    for fid, in con.execute("SELECT DISTINCT file_id FROM finding_candidates").fetchall():
        reindex_labels(con, fid)
