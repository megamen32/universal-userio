SELECT id,name,created_at,revoked_at,expires_at,
       COALESCE(scope,'full_access') AS scope,
       CASE WHEN scope IN ('scoped_messenger','messenger_actions','telegram_admin')
            THEN account_refs ELSE NULL END AS account_refs
FROM api_tokens
WHERE user_id=?1 AND kind='personal' AND name<>''
ORDER BY created_at DESC
