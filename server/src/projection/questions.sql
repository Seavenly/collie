SELECT q.id, q.agent, q.session, q.block, q.body, q.created, q.kind,
    (q.kind = 'question' AND q.event_key GLOB 'codex-async:*') AS async_question,
    CASE WHEN r.pr IS NULL THEN 'null' ELSE
        json_object('key', r.pr, 'file', r.file, 'find', r.needle)
    END AS review, coalesce(d.value, 'null') AS details
FROM active_questions q LEFT JOIN question_review r ON r.question = q.id
LEFT JOIN question_details d ON d.question = q.id
WHERE q.resolved IS NULL ORDER BY q.created DESC, q.id
