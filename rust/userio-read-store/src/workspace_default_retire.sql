UPDATE workspace_events SET eligible=0
    WHERE user_id=? AND conversation_id IN (
        SELECT c.id FROM conversations c
        LEFT JOIN workspace_chat_rules r
          ON r.user_id=c.user_id AND r.conversation_id=c.id
        LEFT JOIN workspace_exclusions x
          ON x.user_id=c.user_id AND x.conversation_id=c.id
        WHERE c.user_id=? AND c.conversation_kind=?
          AND (x.conversation_id IS NOT NULL OR r.action='ignore'
            OR (COALESCE(r.action,'inherit')='inherit' AND ?=0))
    )
