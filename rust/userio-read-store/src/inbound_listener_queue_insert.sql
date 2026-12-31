INSERT INTO main.post_ingress_listener_queue
    (user_id,source,account_ref,message_id,conversation_id,created_at)
SELECT ?1,?2,?3,?4,?5,?6
WHERE ?7=1 AND ?8='incoming' COLLATE BINARY AND ?9=0
AND NOT EXISTS (
    SELECT 1 FROM main.user_preferences
    WHERE user_id=?1 COLLATE BINARY
      AND key=('ai_disabled_account:' || ?3) COLLATE BINARY
      AND value='1' COLLATE BINARY
)
