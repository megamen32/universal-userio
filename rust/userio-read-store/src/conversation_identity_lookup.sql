SELECT id,source,account_ref,peer_id FROM conversations
WHERE user_id=?1 AND id=COALESCE(
    (SELECT canonical_id FROM phone_conversation_aliases
     WHERE user_id=?1 AND old_id=?2), ?2)
