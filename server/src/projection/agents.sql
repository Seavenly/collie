SELECT a.rowid AS page_key, a.id, a.provider, a.session, a.block, a.title, a.cwd, a.archived_at, a.background_viewer,
    a.checkout_root, a.agent_id AS conversation, a.launch_stamp,
    a.worktree_stamp IS NOT NULL AND a.main_checkout IS NOT NULL AND NOT a.background_viewer
        AS archive_can_cleanup,
    EXISTS (SELECT 1 FROM agent_archive_hidden h WHERE h.agent = a.id) AS archive_hidden,
    EXISTS (SELECT 1 FROM task_cleanup_history c WHERE c.agent = a.id
        AND c.archived_at = a.archived_at) AS archive_has_cleanup,
    (SELECT json_object('attempt', id, 'archived_at', archived_at)
        FROM task_cleanup_history c WHERE c.agent = a.id AND c.has_holding_folder
        ORDER BY c.rowid DESC LIMIT 1) AS cleanup_recovery,
    EXISTS (SELECT 1 FROM task_cleanups c WHERE c.agent = a.id
        AND c.completed IS NULL) AS archive_cleaning,
    coalesce(a.ticket_at > ?, 0) AS starting, coalesce(p.phase, 'idle') AS phase,
    coalesce(p.revision, 0) AS phase_revision, p.changed_at AS phase_changed_at,
    CASE WHEN EXISTS (SELECT 1 FROM review_links WHERE agent = a.id AND pr = a.review_pr)
        THEN a.review_pr
        ELSE (SELECT t.pr FROM review_tasks t
            JOIN review_links l ON l.pr = t.pr AND l.agent = t.agent
            WHERE t.agent = a.id ORDER BY t.opened DESC LIMIT 1)
    END AS review_pr,
    CASE
    -- What the agent published itself, unless a turn brief is newer; then the
    -- brief, unless the last reply is newer than it (its own brief is coming).
    WHEN s.agent IS NOT NULL AND r.updated > s.updated
         AND (b.agent IS NULL OR r.updated > b.written) THEN json_object(
        'summary', r.summary, 'decisions', json_array(), 'updated', r.updated, 'source', 'reply',
        'handoff', json_object('summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated)
    )
    WHEN s.agent IS NOT NULL AND (b.agent IS NULL OR s.updated >= b.written) THEN json_object(
        'summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated
    )
    WHEN b.agent IS NOT NULL AND (r.agent IS NULL OR b.written >= r.updated) THEN json_patch(json_object(
        'summary', b.standing, 'decisions', json(b.decisions), 'updated', b.written,
        'source', 'brief'
    ), json_object(
        'handoff', CASE WHEN s.agent IS NOT NULL THEN json_object(
            'summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated
        ) END
    ))
    WHEN s.agent IS NOT NULL THEN json_object(
        'summary', s.summary, 'decisions', json(s.decisions), 'updated', s.updated
    )
    WHEN r.agent IS NOT NULL THEN json_object(
        'summary', r.summary, 'decisions', json_array(), 'updated', r.updated, 'source', 'reply'
    )
    ELSE 'null'
END AS standing,
    CASE WHEN a.provider = 'codex' AND a.archived_at IS NULL AND p.phase IN ('working', 'done') THEN (
        SELECT json_object('started', count(*), 'returned', sum(returned),
                           'children', json_group_array(json_object('id', child, 'returned', returned)))
        FROM (
            SELECT child, min(returned) AS returned FROM codex_subagents
            WHERE conversation = a.agent_id AND parent_turn = p.turn GROUP BY child ORDER BY child
        ) HAVING count(*) > 0
    ) END AS delegation,
    CASE WHEN a.archived_at IS NULL THEN (
        SELECT json_group_array(json_object('id', id, 'kind', kind, 'body', body, 'created', created))
        FROM (
            SELECT id, kind, body, created FROM task_notes
            WHERE (agent, session, block) = (a.id, a.session, a.block)
            ORDER BY created DESC, rowid DESC LIMIT 6
        )
    ) ELSE '[]' END AS recent_notes,
    CASE WHEN a.archived_at IS NULL THEN (
        SELECT json_group_array(json_object(
            'id', id, 'kind', kind, 'body', body, 'resolved', resolved, 'answer', answer
        ))
        FROM (
            SELECT q.id, q.kind, q.resolved, answer.body AS answer,
                CASE WHEN length(q.body) > 512 THEN substr(q.body, 1, 511) || '…'
                    ELSE q.body END AS body
            FROM questions q LEFT JOIN question_answers answer ON answer.question = q.id
            WHERE (q.agent, q.session, q.block) = (a.id, a.session, a.block) AND q.resolved IS NOT NULL
            ORDER BY q.resolved DESC, q.rowid DESC LIMIT 6
        )
    ) ELSE '[]' END AS closed_requests
FROM agent_sessions a LEFT JOIN agent_activity p ON p.agent = a.id
LEFT JOIN agent_standing s ON s.agent = a.id
LEFT JOIN turn_briefs b ON b.agent = a.id
LEFT JOIN agent_last_reply r ON r.agent = a.id
