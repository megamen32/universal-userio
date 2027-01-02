SELECT a.user_id,a.address,a.conversation_id,c.source,c.account_ref
FROM main.contact_address_aliases a JOIN main.conversations c
 ON c.user_id=a.user_id AND c.id=a.conversation_id
WHERE a.user_id=?1 AND a.address=?2 AND a.conversation_id=?3
 AND c.source=?4 AND c.account_ref=?5 AND c.account_ref<>''
 AND (c.source='gmail' OR (substr(c.source,1,6)='gmail:' AND length(c.source)>6))
LIMIT 2
