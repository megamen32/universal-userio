INSERT OR REPLACE INTO main.contact_address_aliases(user_id,address,conversation_id)
SELECT ?1,?2,id FROM main.conversations
WHERE user_id=?1 AND id=?3 AND source=?4 AND account_ref=?5 AND account_ref<>''
 AND (source='gmail' OR (substr(source,1,6)='gmail:' AND length(source)>6))
