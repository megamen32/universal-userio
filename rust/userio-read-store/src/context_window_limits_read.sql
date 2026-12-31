SELECT key,value FROM main.user_preferences
WHERE user_id=?1 AND key IN (
 'context_message_count','context_token_budget',
 'context_max_message_count','context_max_token_budget'
)
