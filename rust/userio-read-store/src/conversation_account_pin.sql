UPDATE conversations SET account_ref=?3
WHERE user_id=?1 AND id=?2
 AND NOT (source='phone' AND substr(peer_id,1,9)='phone:v1:' AND account_ref!=?3)
 AND (COALESCE(account_ref,'')=?3 OR NOT EXISTS (
     SELECT 1 FROM drafts WHERE user_id=?1 AND conversation_id=?2
     AND status IN ('proposed','sending','delivery_unknown')))
