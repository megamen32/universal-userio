DELETE FROM workspace_chat_rules
    WHERE user_id=? AND conversation_id=? AND action='ignore'
