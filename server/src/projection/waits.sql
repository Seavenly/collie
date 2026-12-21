SELECT w.id, w.session, w.block, w.note, w.until, w.pr, w.condition, w.result, w.watch_error,
    w.calendar, w.link, l.label AS link_title,
    w.pr IS NOT NULL AND w.baseline IS NULL AS preparing,
    w.result IS NOT NULL AS ready
FROM active_waits w LEFT JOIN task_links l ON l.agent = w.agent AND l.url = w.link
ORDER BY w.until, w.id
