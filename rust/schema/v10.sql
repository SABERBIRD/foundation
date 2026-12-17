-- Schema 10 = schema 9 + the user's own labels kept apart (docs/decisions.md, «His labels first»).
--
-- user_labels is the source of truth for what the user said about a file: «так» (yes=1) or «точно ні»
-- (yes=0), with nothing else in it, no confidence, no model. Everything the archive works out (its own
-- labels, questions, proposals, suggestions and its confidence about his labels) stays in its own layer:
-- file_labels, label_suggestions and the graphs.
--
-- file_labels still carries a copy of each of his statements (provenance 'user', model '', attribution
-- 'user') because every page reads labels from there. The triggers keep that copy an exact echo of
-- user_labels: it is written from user_labels, and any other attempt to create, change or turn into
-- something else a statement of his is refused. The archive may keep its own confidence on that copy;
-- whether it is «так» or «ні» only he decides.

CREATE TABLE user_labels(
    file_id TEXT NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    label_id TEXT NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL DEFAULT 1,
    yes INTEGER NOT NULL CHECK(yes IN (0,1)),
    how TEXT NOT NULL DEFAULT 'set' CHECK(how IN ('set','confirmed')),
    at TEXT NOT NULL,
    PRIMARY KEY(file_id,label_id,user_id)
);

CREATE INDEX user_labels_by_label ON user_labels(label_id,file_id);

-- his statement written: its copy in file_labels follows (made when missing)
CREATE TRIGGER user_labels_copy_insert AFTER INSERT ON user_labels BEGIN
    UPDATE file_labels SET attribution='user',solid=1,
        value=CASE WHEN NEW.yes=1 THEN abs(value) ELSE -abs(value) END
        WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND coalesce(user_id,1)=NEW.user_id
        AND provenance='user' AND model='';
    INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,properties,
        confirmations,created_at,updated_at,attribution,solid)
        SELECT NEW.file_id,NEW.label_id,NEW.user_id,NEW.how,'','user',
            CASE WHEN NEW.yes=1 THEN 0.99 ELSE -0.99 END,0.99,NULL,1,NEW.at,NEW.at,'user',1
        WHERE NOT EXISTS (SELECT 1 FROM file_labels WHERE file_id=NEW.file_id AND label_id=NEW.label_id
            AND coalesce(user_id,1)=NEW.user_id AND provenance='user' AND model='');
END;

CREATE TRIGGER user_labels_copy_update AFTER UPDATE ON user_labels BEGIN
    UPDATE file_labels SET attribution='user',solid=1,
        value=CASE WHEN NEW.yes=1 THEN abs(value) ELSE -abs(value) END
        WHERE file_id=NEW.file_id AND label_id=NEW.label_id AND coalesce(user_id,1)=NEW.user_id
        AND provenance='user' AND model='';
END;

CREATE TRIGGER user_labels_copy_delete AFTER DELETE ON user_labels BEGIN
    DELETE FROM file_labels WHERE file_id=OLD.file_id AND label_id=OLD.label_id
        AND coalesce(user_id,1)=OLD.user_id AND provenance='user' AND model='' AND attribution='user';
END;

-- nothing but user_labels makes or changes a statement of his
CREATE TRIGGER user_labels_guard_insert BEFORE INSERT ON file_labels
WHEN NEW.attribution='user' AND NEW.provenance='user' AND NEW.model=''
    AND NOT EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=NEW.file_id AND u.label_id=NEW.label_id
        AND u.user_id=coalesce(NEW.user_id,1) AND u.yes=(NEW.value>0))
BEGIN
    SELECT RAISE(ABORT,'a statement of the user is written only through user_labels');
END;

CREATE TRIGGER user_labels_guard_update BEFORE UPDATE ON file_labels
WHEN (NEW.attribution='user' AND NEW.provenance='user' AND NEW.model=''
        AND NOT EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=NEW.file_id AND u.label_id=NEW.label_id
            AND u.user_id=coalesce(NEW.user_id,1) AND u.yes=(NEW.value>0)))
    OR (OLD.attribution='user' AND OLD.provenance='user' AND OLD.model=''
        AND NOT (NEW.attribution='user' AND NEW.provenance='user' AND NEW.model=''
            AND NEW.file_id=OLD.file_id AND NEW.label_id=OLD.label_id)
        AND EXISTS (SELECT 1 FROM user_labels u WHERE u.file_id=OLD.file_id AND u.label_id=OLD.label_id
            AND u.user_id=coalesce(OLD.user_id,1)))
BEGIN
    SELECT RAISE(ABORT,'a statement of the user is changed only through user_labels');
END;

-- his statement taken back (unmark, a deleted label or file): it leaves user_labels too
CREATE TRIGGER user_labels_copy_gone AFTER DELETE ON file_labels
WHEN OLD.attribution='user' AND OLD.provenance='user' AND OLD.model=''
BEGIN
    DELETE FROM user_labels WHERE file_id=OLD.file_id AND label_id=OLD.label_id
        AND user_id=coalesce(OLD.user_id,1)
        AND NOT EXISTS (SELECT 1 FROM file_labels f WHERE f.file_id=OLD.file_id AND f.label_id=OLD.label_id
            AND coalesce(f.user_id,1)=coalesce(OLD.user_id,1) AND f.provenance='user' AND f.model=''
            AND f.attribution='user');
END;
