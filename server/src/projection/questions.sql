SELECT q.id, q.agent, q.session, q.block, q.body, q.created, q.kind,
    q.event_key GLOB 'codex-async:*' AS asynchronous,
    CASE WHEN r.pr IS NULL THEN 'null' ELSE
        json_object('key', r.pr, 'file', r.file, 'find', r.needle)
    END AS review, CASE WHEN json_extract(d.value,'$.decision') IS NOT NULL THEN
        json_set(d.value, '$.decision.batching', json('true'), '$.decision.draft',
            CASE WHEN s.question IS NOT NULL THEN json_object('token',s.token,'answer',s.answer,'choice',s.choice) END,
            '$.decision.batch', (SELECT batch FROM inbox_items WHERE question=q.id
                AND revision=json_extract(d.value,'$.decision.revision') ORDER BY rowid DESC LIMIT 1))
        ELSE coalesce(d.value, 'null') END AS details
FROM active_questions q LEFT JOIN question_review r ON r.question = q.id
LEFT JOIN question_details d ON d.question = q.id
LEFT JOIN decision_drafts s ON s.question=q.id AND s.agent=q.agent
    AND s.revision=json_extract(d.value,'$.decision.revision')
WHERE q.resolved IS NULL ORDER BY q.created DESC, q.id
