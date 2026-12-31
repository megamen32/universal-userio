WITH found(document_id) AS (
  SELECT t.id FROM search_fts f CROSS JOIN search_documents t ON t.id=f.rowid
  WHERE search_fts MATCH ?2 AND t.user_id=?1 COLLATE BINARY
    AND NOT EXISTS (SELECT 1 FROM json_each(?3) WHERE instr(t.text,value)<=0)
  {ATTACHMENT_ARM}
), scoped AS (
  SELECT d.id AS document_id,d.conversation_id,d.kind,d.message_rowid,m.message_id,
    m.body AS message_body,m.sender AS message_sender,m.source AS message_source,
    m.conversation_id AS message_conversation,m.received_at,m.deleted_at,c.updated_at
  FROM found CROSS JOIN search_documents d ON d.id=found.document_id
  CROSS JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
  LEFT JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
  WHERE d.user_id=?1 COLLATE BINARY AND c.user_id=?1 COLLATE BINARY
    AND NOT EXISTS(SELECT 1 FROM phone_conversation_aliases pa WHERE pa.user_id=c.user_id AND pa.old_id=c.id)
    AND (?4 IS NULL OR CASE
      WHEN ?4 IN ('mail','email','gmail') THEN (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
      WHEN ?4='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%')
      ELSE c.source=?4 END)
    AND (?5 IS NULL OR c.account_ref=?5 COLLATE BINARY)
), top AS (
  SELECT conversation_id,MAX(CASE WHEN kind='contact' THEN 1 ELSE 0 END) AS priority,
    CASE WHEN MAX(CASE WHEN kind='contact' THEN 1 ELSE 0 END)=1 THEN MAX(updated_at) ELSE MAX(received_at) END AS latest
  FROM scoped GROUP BY conversation_id ORDER BY priority DESC,latest DESC,conversation_id LIMIT ?6 OFFSET ?7
), ranked AS (
  SELECT scoped.*,ROW_NUMBER() OVER(PARTITION BY scoped.conversation_id
    ORDER BY (kind='contact') DESC,received_at DESC,document_id DESC) AS rn
  FROM scoped JOIN top ON top.conversation_id=scoped.conversation_id
)
SELECT r.document_id,r.kind,c.id,c.source,c.sender,c.identity_id,c.account_ref,c.updated_at,
  r.message_rowid,r.message_id,r.message_body,r.message_sender,r.message_source,r.message_conversation,r.received_at,r.deleted_at,
  latest.message_id,latest.body,latest.received_at,{DISPLAY}{CONTACT_NAME} AS display_name,
  c.sender||' '||COALESCE(c.identity_id,'')||' '||COALESCE(n.name,'')||' '||
    COALESCE(p.username,'')||' '||COALESCE(p.first_name,'')||' '||COALESCE(p.last_name,'')||' '||COALESCE(p.phone,'') AS contact_text,
  (SELECT COUNT(*) FROM messages u WHERE u.user_id=c.user_id AND u.conversation_id=c.id AND u.deleted_at IS NULL AND u.seen_at IS NULL)
FROM ranked r JOIN conversations c ON c.user_id=?1 COLLATE BINARY AND c.id=r.conversation_id
LEFT JOIN messages latest ON latest.rowid=(SELECT rowid FROM messages WHERE user_id=c.user_id AND conversation_id=c.id AND deleted_at IS NULL
  ORDER BY received_at DESC,rowid DESC LIMIT 1)
LEFT JOIN search_profiles p ON p.user_id=c.user_id AND p.conversation_id=c.id
LEFT JOIN contact_names n ON n.user_id=c.user_id AND n.source=c.source AND n.sender=
  CASE WHEN c.source IN ('max','phone','vk','yandex') AND c.account_ref!='' AND c.peer_id!='' THEN 'chat:'||c.account_ref||':'||c.peer_id ELSE c.sender END
WHERE r.rn=1 ORDER BY (r.kind='contact') DESC,CASE WHEN r.kind='contact' THEN c.updated_at ELSE r.received_at END DESC,c.id
