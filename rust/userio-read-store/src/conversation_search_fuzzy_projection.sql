SELECT d.id,c.id,c.source,c.sender,c.identity_id,c.account_ref,c.updated_at,d.kind,m.message_id,m.body,m.received_at,
 COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
 NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),
 (SELECT name FROM contact_names n WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
 CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END)) AS display_name
FROM search_documents d JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
LEFT JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=c.user_id AND m.conversation_id=c.id AND m.source=c.source AND m.deleted_at IS NULL
LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
WHERE d.user_id=?1 AND d.id IN(SELECT value FROM json_each(?2))
AND ((d.kind='contact' AND d.message_rowid IS NULL) OR (d.kind='message' AND m.rowid IS NOT NULL))
