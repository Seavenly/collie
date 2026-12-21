WITH recent_waits AS (
    SELECT *, rowid AS position FROM wait_events ORDER BY at DESC, rowid DESC LIMIT ?
), recent_reviews AS (
    SELECT *, rowid AS position FROM review_events ORDER BY at DESC, rowid DESC LIMIT ?
), recent_briefs AS (
    SELECT *, rowid AS position FROM brief_events ORDER BY at DESC, rowid DESC LIMIT ?
)
SELECT e.id, coalesce(a.session, e.session) AS session, coalesce(a.block, e.block) AS block,
    e.pr, e.title, e.body, e.level, e.at, e.dismissed, a.id AS agent,
    a.archived_at AS agent_archived_at, 'wait' AS source, e.position, NULL AS question, NULL AS day,
    NULL AS event_key
FROM recent_waits e LEFT JOIN agent_sessions a ON a.id = e.agent
UNION ALL
SELECT id, NULL, NULL, pr, title, body, level, at, dismissed, NULL, NULL, 'review', position, NULL, NULL,
    NULL
FROM recent_reviews
UNION ALL
SELECT n.question,
    CASE WHEN q.agent IS NULL OR a.id IS NOT NULL THEN coalesce(a.session, q.session) END,
    CASE WHEN q.agent IS NULL OR a.id IS NOT NULL THEN coalesce(a.block, q.block) END, NULL,
    CASE WHEN q.kind = 'approval' THEN 'Approval requested'
        ELSE 'Question from ' || coalesce(a.title, 'a Rex terminal') END,
    substr(q.body, 1, 300), 'warning', q.created, coalesce(n.dismissed, q.resolved),
    a.id, a.archived_at, 'agent', n.rowid, n.question, NULL,
    CASE WHEN q.kind = 'reply' THEN q.event_key END
FROM question_notices n JOIN questions q ON q.id = n.question
    LEFT JOIN agent_sessions a ON a.id = n.agent
WHERE q.pending_owner IS NULL
UNION ALL
SELECT id, session, block, NULL, title, body, level, at, dismissed, NULL, NULL, publication, position, NULL, day,
    NULL
FROM recent_briefs
ORDER BY at DESC, position DESC, source, id
