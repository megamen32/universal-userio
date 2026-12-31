SELECT user_id,id,provider,enabled
FROM main.provider_accounts WHERE provider IN ('chatgpt','sms') ORDER BY user_id,id
