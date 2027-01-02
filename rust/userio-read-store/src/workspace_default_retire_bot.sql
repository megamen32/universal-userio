UPDATE workspace_events SET eligible=0
    WHERE user_id=? AND EXISTS (SELECT 1 FROM messages m
        WHERE m.user_id=workspace_events.user_id
          AND m.source=workspace_events.source
          AND m.message_id=workspace_events.message_id
          AND m.sender_is_bot=1)
