-- Schema 11 = schema 10 + the rest of what the user says, kept apart from what the archive works out
-- (docs/layers.md). Each table named user_… is written only by what a person does. The archive's tables and
-- columns carry copies of it, because every page reads from there; the triggers keep each copy equal to his
-- word, and put it back when anything writes over it.

-- ---------------------------------------------------------------- places of files

-- trashed_at is his alone now: he put the file in the bin (or the bin was emptied of it since). A file that is
-- not in the folder any more has gone_at, whoever took it away.
ALTER TABLE files ADD COLUMN trash_from TEXT;      -- where it lay before the bin: {"volume": "path"}
ALTER TABLE files ADD COLUMN gone_at TEXT;         -- since when it is not on the disk
ALTER TABLE files ADD COLUMN became TEXT;          -- the file that took its place, when its content changed
ALTER TABLE files ADD COLUMN here INTEGER GENERATED ALWAYS AS (trashed_at IS NULL AND gone_at IS NULL) VIRTUAL;

-- ---------------------------------------------------------------- facts of a file

CREATE TABLE user_facts(
    file_id TEXT PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
    date TEXT,                                      -- when it was made
    sensitive INTEGER CHECK(sensitive IN (0,1)),    -- «Чутливе»: yes or no
    keep INTEGER CHECK(keep IN (0,1)),              -- «Лишити»
    chose TEXT,                                     -- JSON: he chose another copy instead of it, and why
    at TEXT NOT NULL
);

-- ---------------------------------------------------------------- labels on files

ALTER TABLE user_labels ADD COLUMN said TEXT;       -- JSON: what he said it with (the story)

-- Memberships he did not say one by one: files an automatic label brought into his when he merged them
-- (who='archive': the archive's guess), and marks of old archives of which nobody knows who made them
-- (who='historical').
CREATE TABLE user_carried(
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL DEFAULT 1,
    who TEXT NOT NULL CHECK(who IN ('archive','historical')),
    yes INTEGER NOT NULL CHECK(yes IN (0,1)),
    how TEXT NOT NULL DEFAULT 'set' CHECK(how IN ('set','confirmed')),
    confidence REAL NOT NULL,
    said TEXT,
    at TEXT NOT NULL,
    PRIMARY KEY(file_id,label_id,user_id)
);

CREATE INDEX user_carried_by_label ON user_carried(label_id,file_id);

-- The faces he named with a label on a file: JSON {"file", "index", "box"}.
CREATE TABLE user_faces(
    file_id TEXT NOT NULL,
    label_id TEXT NOT NULL,
    user_id INTEGER NOT NULL DEFAULT 1,
    face TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY(file_id,label_id,user_id,face),
    FOREIGN KEY(file_id,label_id,user_id) REFERENCES user_labels(file_id,label_id,user_id) ON DELETE CASCADE
);

-- ---------------------------------------------------------------- facts of a label

-- What he said a label is: name, hidden, nsfw, sensitive, kind, sure (a project), title. value is JSON.
CREATE TABLE user_label_facts(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    what TEXT NOT NULL CHECK(what IN ('name','hidden','nsfw','sensitive','kind','sure','title')),
    value TEXT NOT NULL,
    at TEXT NOT NULL,
    PRIMARY KEY(label_id,what)
);

-- What the archive itself calls the same thing, for a label it made: it comes back when he takes his word away.
CREATE TABLE label_guesses(
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    what TEXT NOT NULL,
    value TEXT,
    PRIMARY KEY(label_id,what)
);

-- ---------------------------------------------------------------- answers

-- One row an answer: what was asked, about what, the answer (JSON), when (NULL: before schema 11).
CREATE TABLE user_answers(
    what TEXT NOT NULL,
    about TEXT NOT NULL,
    value TEXT NOT NULL,
    at TEXT,
    PRIMARY KEY(what,about)
);

-- ================================================================ the copies

-- his date and «Чутливе» are what the file has
CREATE TRIGGER user_facts_insert AFTER INSERT ON user_facts BEGIN
    UPDATE files SET taken_at=coalesce(NEW.date,taken_at),
        date_source=CASE WHEN NEW.date IS NULL THEN date_source ELSE 'user' END,
        sensitive=coalesce(NEW.sensitive,sensitive) WHERE id=NEW.file_id;
END;

CREATE TRIGGER user_facts_update AFTER UPDATE ON user_facts BEGIN
    UPDATE files SET taken_at=coalesce(NEW.date,taken_at),
        date_source=CASE WHEN NEW.date IS NULL THEN date_source ELSE 'user' END,
        sensitive=coalesce(NEW.sensitive,sensitive) WHERE id=NEW.file_id;
END;

CREATE TRIGGER user_facts_hold AFTER UPDATE OF taken_at,date_source,sensitive ON files
WHEN EXISTS (SELECT 1 FROM user_facts u WHERE u.file_id=NEW.id AND (
        (u.date IS NOT NULL AND (NEW.taken_at IS NOT u.date OR NEW.date_source IS NOT 'user'))
        OR (u.sensitive IS NOT NULL AND NEW.sensitive<>u.sensitive)))
BEGIN
    UPDATE files SET (taken_at,date_source,sensitive)=(
        SELECT coalesce(u.date,NEW.taken_at),CASE WHEN u.date IS NULL THEN NEW.date_source ELSE 'user' END,
            coalesce(u.sensitive,NEW.sensitive) FROM user_facts u WHERE u.file_id=NEW.id) WHERE id=NEW.id;
END;

-- his statement about a label on a file: its row in file_labels follows (the triggers of schema 10, with `said`)
DROP TRIGGER IF EXISTS user_labels_copy_insert;
DROP TRIGGER IF EXISTS user_labels_copy_update;
DROP TRIGGER IF EXISTS user_labels_guard_insert;
DROP TRIGGER IF EXISTS user_labels_guard_update;

CREATE TRIGGER user_labels_copy_insert AFTER INSERT ON user_labels BEGIN
    UPDATE file_labels SET attribution='user',solid=1,source=NEW.how,properties=NEW.said,updated_at=NEW.at,
        value=CASE WHEN NEW.yes=1 THEN abs(value) ELSE -abs(value) END
        WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND coalesce(user_id,1)=NEW.user_id
        AND provenance='user' AND model='';
    INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,properties,
        confirmations,created_at,updated_at,attribution,solid)
        SELECT NEW.file_id,NEW.label_id,NEW.user_id,NEW.how,'','user',
            CASE WHEN NEW.yes=1 THEN 0.99 ELSE -0.99 END,0.99,NEW.said,1,NEW.at,NEW.at,'user',1
        WHERE NOT EXISTS (SELECT 1 FROM file_labels WHERE file_id=NEW.file_id AND label_id=NEW.label_id
            AND coalesce(user_id,1)=NEW.user_id AND provenance='user' AND model='');
    -- now he has said it himself
    DELETE FROM user_carried WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND user_id=NEW.user_id;
END;

CREATE TRIGGER user_labels_copy_update AFTER UPDATE ON user_labels BEGIN
    UPDATE file_labels SET attribution='user',solid=1,source=NEW.how,properties=NEW.said,updated_at=NEW.at,
        value=CASE WHEN NEW.yes=1 THEN abs(value) ELSE -abs(value) END
        WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND coalesce(user_id,1)=NEW.user_id
        AND provenance='user' AND model='';
END;

CREATE TRIGGER user_labels_guard_insert BEFORE INSERT ON file_labels
WHEN NEW.provenance='user' AND NEW.model=''
    AND NOT EXISTS (SELECT 1 FROM user_labels u WHERE NEW.attribution='user' AND u.file_id=NEW.file_id
        AND u.label_id=NEW.label_id AND u.user_id=coalesce(NEW.user_id,1) AND u.yes=(NEW.value>0))
    AND NOT EXISTS (SELECT 1 FROM user_carried c WHERE NEW.attribution=c.who AND c.who='historical'
        AND c.file_id=NEW.file_id AND c.label_id=NEW.label_id AND c.user_id=coalesce(NEW.user_id,1))
BEGIN
    SELECT RAISE(ABORT,'a statement of the user is written only through user_labels');
END;

CREATE TRIGGER user_labels_guard_update BEFORE UPDATE ON file_labels
WHEN (NEW.attribution='user' AND NEW.provenance='user' AND NEW.model=''
        AND NOT EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=NEW.file_id AND u.label_id=NEW.label_id
            AND u.user_id=coalesce(NEW.user_id,1) AND u.yes=(NEW.value>0) AND u.said IS NEW.properties))
    OR (OLD.attribution='user' AND OLD.provenance='user' AND OLD.model=''
        AND NOT (NEW.attribution='user' AND NEW.provenance='user' AND NEW.model=''
            AND NEW.file_id=OLD.file_id AND NEW.label_id=OLD.label_id)
        AND EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=OLD.file_id AND u.label_id=OLD.label_id
            AND u.user_id=coalesce(OLD.user_id,1)))
BEGIN
    SELECT RAISE(ABORT,'a statement of the user is changed only through user_labels');
END;

-- a carried membership: a guess of the archive (provenance 'merge'), or an old mark (provenance 'user')
CREATE TRIGGER user_carried_copy_insert AFTER INSERT ON user_carried BEGIN
    DELETE FROM file_labels WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND model='' AND attribution<>'user'
        AND (provenance='merge' OR (provenance='user' AND coalesce(user_id,1)=NEW.user_id));
    INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,properties,
        confirmations,created_at,updated_at,attribution,solid)
        SELECT NEW.file_id,NEW.label_id,CASE NEW.who WHEN 'archive' THEN NULL ELSE NEW.user_id END,
            CASE NEW.who WHEN 'archive' THEN 'derived' ELSE NEW.how END,'',
            CASE NEW.who WHEN 'archive' THEN 'merge' ELSE 'user' END,
            (CASE WHEN NEW.yes=1 THEN 1 ELSE -1 END)*min(0.99,max(2.2250738585072014e-308,NEW.confidence)),
            NEW.confidence,NEW.said,1,NEW.at,NEW.at,NEW.who,NEW.who='historical'
        WHERE NOT EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=NEW.file_id AND u.label_id=NEW.label_id
            AND u.user_id=NEW.user_id);
END;

CREATE TRIGGER user_carried_copy_delete AFTER DELETE ON user_carried BEGIN
    DELETE FROM file_labels WHERE file_id=OLD.file_id AND label_id=OLD.label_id AND model='' AND attribution=OLD.who
        AND (provenance='merge' OR (provenance='user' AND coalesce(user_id,1)=OLD.user_id));
END;

CREATE TRIGGER user_carried_copy_gone AFTER DELETE ON file_labels
WHEN OLD.model='' AND (OLD.provenance='merge' OR (OLD.provenance='user' AND OLD.attribution='historical'))
BEGIN
    DELETE FROM user_carried WHERE file_id=OLD.file_id AND label_id=OLD.label_id AND who=OLD.attribution
        AND user_id=coalesce(OLD.user_id,1)
        AND NOT EXISTS (SELECT 1 FROM file_labels f WHERE f.file_id=OLD.file_id AND f.label_id=OLD.label_id
            AND f.model='' AND f.provenance=OLD.provenance AND f.attribution=OLD.attribution);
END;

-- what he said a label is
CREATE VIEW label_facts_now AS
    SELECT l.id,
        coalesce((SELECT u.value ->> '$' FROM user_label_facts u WHERE u.label_id=l.id AND u.what='name'),l.name) AS name,
        CASE WHEN EXISTS (SELECT 1 FROM user_label_facts u WHERE u.label_id=l.id AND u.what='name')
            THEN json_set(json_patch(l.properties,(SELECT json_group_object(u.what,json(u.value)) FROM user_label_facts u
                WHERE u.label_id=l.id AND u.what<>'name')),'$.renamed',json('true'))
            ELSE json_patch(l.properties,(SELECT json_group_object(u.what,json(u.value)) FROM user_label_facts u
                WHERE u.label_id=l.id AND u.what<>'name')) END AS properties
    FROM labels l;

CREATE TRIGGER user_label_facts_insert AFTER INSERT ON user_label_facts BEGIN
    INSERT OR IGNORE INTO label_guesses(label_id,what,value)
        SELECT id,NEW.what,CASE NEW.what WHEN 'name' THEN json_quote(name) ELSE properties -> ('$.'||NEW.what) END
        FROM labels WHERE id=NEW.label_id AND (role NOT IN ('tag','entity','collection','smart')
            OR json_extract(properties,'$.project_root') IS NOT NULL)
        AND CASE NEW.what WHEN 'name' THEN name ELSE properties ->> ('$.'||NEW.what) END IS NOT (NEW.value ->> '$');
    UPDATE labels SET name=n.name,name_key=label_name_key(n.name),properties=n.properties,
        sensitive=(role='service' AND n.name='Чутливе') OR coalesce(json_extract(n.properties,'$.sensitive'),0)<>0,
        nsfw=coalesce(json_extract(n.properties,'$.nsfw'),0)<>0,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
        FROM label_facts_now n WHERE labels.id=NEW.label_id AND n.id=NEW.label_id;
END;

CREATE TRIGGER user_label_facts_update AFTER UPDATE ON user_label_facts BEGIN
    UPDATE labels SET name=n.name,name_key=label_name_key(n.name),properties=n.properties,
        sensitive=(role='service' AND n.name='Чутливе') OR coalesce(json_extract(n.properties,'$.sensitive'),0)<>0,
        nsfw=coalesce(json_extract(n.properties,'$.nsfw'),0)<>0,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
        FROM label_facts_now n WHERE labels.id=NEW.label_id AND n.id=NEW.label_id;
END;

-- he takes his word away: the archive's own is there again
CREATE TRIGGER user_label_facts_delete AFTER DELETE ON user_label_facts BEGIN
    UPDATE OR IGNORE labels SET
        name=CASE OLD.what WHEN 'name' THEN coalesce((SELECT value ->> '$' FROM label_guesses g
            WHERE g.label_id=OLD.label_id AND g.what='name'),name) ELSE name END,
        properties=CASE OLD.what WHEN 'name' THEN json_remove(properties,'$.renamed')
            ELSE json_patch(properties,json_object(OLD.what,json(coalesce((SELECT value FROM label_guesses g
                WHERE g.label_id=OLD.label_id AND g.what=OLD.what),'null')))) END,
        updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=OLD.label_id;
    UPDATE labels SET name_key=label_name_key(name),
        sensitive=(role='service' AND name='Чутливе') OR coalesce(json_extract(properties,'$.sensitive'),0)<>0,
        nsfw=coalesce(json_extract(properties,'$.nsfw'),0)<>0 WHERE id=OLD.label_id;
    DELETE FROM label_guesses WHERE label_id=OLD.label_id AND what=OLD.what;
END;

-- anything else writes over it: what it wrote is kept as the archive's own, and his word is put back
CREATE TRIGGER user_label_facts_hold AFTER UPDATE OF name,properties,sensitive,nsfw ON labels
WHEN EXISTS (SELECT 1 FROM user_label_facts u WHERE u.label_id=NEW.id AND (u.value ->> '$') IS NOT
        CASE u.what WHEN 'name' THEN NEW.name ELSE NEW.properties ->> ('$.'||u.what) END)
    OR (json_extract(NEW.properties,'$.renamed') IS NULL
        AND EXISTS (SELECT 1 FROM user_label_facts u WHERE u.label_id=NEW.id AND u.what='name'))
BEGIN
    INSERT INTO label_guesses(label_id,what,value)
        SELECT NEW.id,u.what,CASE u.what WHEN 'name' THEN json_quote(NEW.name) ELSE NEW.properties -> ('$.'||u.what) END
        FROM user_label_facts u WHERE u.label_id=NEW.id AND (u.value ->> '$') IS NOT
            CASE u.what WHEN 'name' THEN NEW.name ELSE NEW.properties ->> ('$.'||u.what) END
            AND (NEW.role NOT IN ('tag','entity','collection','smart')
                OR json_extract(NEW.properties,'$.project_root') IS NOT NULL)
        ON CONFLICT(label_id,what) DO UPDATE SET value=excluded.value;
    UPDATE labels SET name=n.name,name_key=label_name_key(n.name),properties=n.properties,
        sensitive=(role='service' AND n.name='Чутливе') OR coalesce(json_extract(n.properties,'$.sensitive'),0)<>0,
        nsfw=coalesce(json_extract(n.properties,'$.nsfw'),0)<>0
        FROM label_facts_now n WHERE labels.id=NEW.id AND n.id=NEW.id;
END;
