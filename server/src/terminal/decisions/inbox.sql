-- Optional server-owned data alongside the versioned, shared HQ tables.
-- Older servers can roll back without seeing or releasing drafts.
CREATE TABLE IF NOT EXISTS decision_drafts (
    question TEXT PRIMARY KEY, agent TEXT NOT NULL, revision INTEGER NOT NULL,
    token TEXT NOT NULL, answer TEXT NOT NULL, choice TEXT
);
CREATE TABLE IF NOT EXISTS inbox_items (
    batch TEXT NOT NULL, agent TEXT NOT NULL, question TEXT NOT NULL,
    revision INTEGER NOT NULL, state TEXT NOT NULL, PRIMARY KEY(batch,question)
);
CREATE INDEX IF NOT EXISTS inbox_question ON inbox_items(question,revision);

-- Also invalidate private drafts on changes made by an older CLI.
CREATE TRIGGER IF NOT EXISTS decision_draft_changed AFTER UPDATE ON question_details
WHEN json_extract(NEW.value,'$.decision.revision') IS NOT json_extract(OLD.value,'$.decision.revision')
BEGIN
    DELETE FROM decision_drafts WHERE question=OLD.question;
END;
CREATE TRIGGER IF NOT EXISTS decision_draft_closed AFTER UPDATE OF resolved ON questions
WHEN NEW.resolved IS NOT NULL
BEGIN
    DELETE FROM decision_drafts WHERE question=NEW.id;
END;
CREATE TRIGGER IF NOT EXISTS inbox_removed AFTER DELETE ON questions
BEGIN
    DELETE FROM decision_drafts WHERE question=OLD.id;
    DELETE FROM inbox_items WHERE question=OLD.id;
END;
