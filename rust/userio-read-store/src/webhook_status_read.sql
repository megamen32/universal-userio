SELECT enabled,endpoint,include_message_text,
       CASE WHEN typeof(secret_ref)='text' THEN CASE WHEN secret_ref<>'' THEN 1 ELSE 0 END ELSE NULL END,
       last_attempt_at,last_success_at,last_error
FROM main.user_webhook_settings WHERE user_id=?1 COLLATE BINARY LIMIT 2
