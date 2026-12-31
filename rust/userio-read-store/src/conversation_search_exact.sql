WITH found(id) AS (
 SELECT t.id FROM search_fts f CROSS JOIN search_documents t ON t.id=f.rowid
 WHERE search_fts MATCH ?2 AND t.user_id=?1
 AND t.kind IN ('contact','message')
 AND NOT EXISTS(SELECT 1 FROM json_each(?3) WHERE instr(t.text,value)<=0)
 UNION
 SELECT t.id FROM attachment_search_fts f CROSS JOIN attachment_search_text a ON a.rowid=f.rowid
 CROSS JOIN messages x ON x.user_id=a.user_id AND x.source=a.source AND x.message_id=a.message_id
 CROSS JOIN search_documents t ON t.message_rowid=x.rowid AND t.user_id=x.user_id
 WHERE ?8=1 AND attachment_search_fts MATCH ?2 AND a.user_id=?1
 AND NOT EXISTS(SELECT 1 FROM json_each(?3) WHERE instr(a.text,value)<=0)
), scoped AS (
 SELECT d.id,d.conversation_id,d.kind,d.message_rowid,m.received_at,c.updated_at
 FROM found CROSS JOIN search_documents d ON d.id=found.id
 JOIN conversations c ON c.id=d.conversation_id AND c.user_id=d.user_id
 LEFT JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id AND m.conversation_id=c.id AND m.source=c.source AND m.deleted_at IS NULL
 WHERE d.user_id=?1 AND c.user_id=?1
 AND ((d.kind='contact' AND d.message_rowid IS NULL) OR (d.kind='message' AND m.rowid IS NOT NULL))
 AND NOT EXISTS(SELECT 1 FROM phone_conversation_aliases a WHERE a.user_id=c.user_id AND a.old_id=c.id)
 AND (?4 IS NULL OR CASE WHEN ?4 IN ('mail','email','gmail') THEN
       (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
       WHEN ?4='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%')
       ELSE c.source=?4 END)
 AND (?5 IS NULL OR c.account_ref=?5)
), top_chat AS (
 SELECT conversation_id,MAX(CASE WHEN kind='contact' THEN 1 ELSE 0 END) AS priority,
 CASE WHEN MAX(CASE WHEN kind='contact' THEN 1 ELSE 0 END)=1 THEN MAX(updated_at) ELSE MAX(received_at) END AS latest
 FROM scoped GROUP BY conversation_id ORDER BY priority DESC,latest DESC,conversation_id LIMIT ?6 OFFSET ?7
), ranked AS (
 SELECT scoped.*,ROW_NUMBER() OVER(PARTITION BY scoped.conversation_id
 ORDER BY (kind='contact') DESC,received_at DESC,id DESC) AS rn
 FROM scoped JOIN top_chat USING(conversation_id)
)
SELECT c.id,c.source,c.sender,c.identity_id,c.account_ref,c.updated_at,r.kind,m.message_id,m.body,m.received_at,
 COALESCE(NULLIF((SELECT name FROM contact_names x WHERE x.user_id=c.user_id AND x.source=c.source AND x.sender=c.sender AND x.is_explicit=1),''),
 NULLIF(trim(COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')),''),NULLIF('@'||p.username,'@'),NULLIF(p.phone,''),
 (SELECT name FROM contact_names n WHERE n.user_id=c.user_id AND n.source=c.source AND n.sender=
 CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END)) AS display_name
FROM ranked r JOIN conversations c ON c.user_id=?1 AND c.id=r.conversation_id
LEFT JOIN messages m ON m.rowid=r.message_rowid AND m.user_id=c.user_id AND m.conversation_id=c.id AND m.source=c.source
LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
WHERE r.rn=1
ORDER BY (r.kind='contact') DESC,CASE WHEN r.kind='contact' THEN c.updated_at ELSE m.received_at END DESC,c.id
