INSERT INTO agent_sessions (
    id, provider, agent_id, session, block, cwd, title, main_checkout, checkout_root, checkout_identity,
    worktree_stamp, review_pr, background_viewer, launch_stamp
) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
ON CONFLICT(provider, agent_id) DO UPDATE SET
    window_position = CASE WHEN (agent_sessions.session, agent_sessions.block)
        = (excluded.session, excluded.block) THEN agent_sessions.window_position END,
    session = excluded.session, block = excluded.block, cwd = excluded.cwd,
    main_checkout = CASE WHEN agent_sessions.cwd = excluded.cwd
        THEN coalesce(excluded.main_checkout, agent_sessions.main_checkout)
        ELSE excluded.main_checkout END,
    checkout_root = CASE WHEN agent_sessions.cwd = excluded.cwd
        THEN coalesce(excluded.checkout_root, agent_sessions.checkout_root)
        ELSE excluded.checkout_root END,
    checkout_identity = CASE WHEN agent_sessions.cwd = excluded.cwd
        THEN coalesce(excluded.checkout_identity, agent_sessions.checkout_identity)
        ELSE excluded.checkout_identity END,
    worktree_stamp = CASE WHEN excluded.checkout_root IS NULL AND agent_sessions.cwd = excluded.cwd
        THEN agent_sessions.worktree_stamp ELSE excluded.worktree_stamp END,
    title = CASE WHEN agent_sessions.title_user_set OR agent_sessions.title_auto
        THEN agent_sessions.title ELSE excluded.title END,
    review_pr = coalesce(excluded.review_pr, agent_sessions.review_pr),
    background_viewer = excluded.background_viewer, launch_stamp = excluded.launch_stamp,
    archived_at = NULL, resume_ticket = NULL, ticket_at = NULL
RETURNING id
