SELECT 1 FROM workspace_events
    WHERE user_id=? AND (eligible IS NULL OR eligible<>0) AND EXISTS (SELECT 1 FROM messages m
        WHERE m.user_id=workspace_events.user_id
          AND m.source=workspace_events.source
          AND m.message_id=workspace_events.message_id
          AND m.sender_is_bot=1) LIMIT 1
