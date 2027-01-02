SELECT value FROM user_preferences
WHERE user_id=?1 AND key IN ('capability:send','send_enabled')
ORDER BY CASE key WHEN 'capability:send' THEN 0 ELSE 1 END LIMIT 1
