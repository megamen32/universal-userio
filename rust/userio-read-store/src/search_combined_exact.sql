WITH found(document_id) AS (
  SELECT t.id
  FROM search_fts f CROSS JOIN search_documents t ON t.id=f.rowid
  WHERE search_fts MATCH ?2 AND t.user_id=?1
    AND NOT EXISTS (SELECT 1 FROM json_each(?3) WHERE instr(t.text,value)<=0)
  UNION
  SELECT d.id
  FROM attachment_search_fts f
  CROSS JOIN attachment_search_text a ON a.rowid=f.rowid
  CROSS JOIN message_attachments ma ON ma.user_id=a.user_id AND ma.source=a.source
    AND ma.message_id=a.message_id AND ma.idx=a.idx
  CROSS JOIN messages m ON m.user_id=a.user_id AND m.source=a.source AND m.message_id=a.message_id
  CROSS JOIN search_documents d ON d.message_rowid=m.rowid AND d.user_id=m.user_id
  WHERE attachment_search_fts MATCH ?2
    AND a.user_id=?1 AND m.user_id=?1 AND d.user_id=?1
    AND NOT EXISTS (SELECT 1 FROM json_each(?3) WHERE instr(a.text,value)<=0)
)
SELECT d.id,c.id,d.message_rowid,m.message_id,m.received_at,c.source,c.account_ref
FROM found
CROSS JOIN search_documents d ON d.id=found.document_id
CROSS JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
CROSS JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
WHERE d.user_id=?1 AND m.user_id=?1 AND c.user_id=?1
  AND d.kind='message' AND m.deleted_at IS NULL
  AND m.conversation_id=c.id AND m.source=c.source
  AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases pa
      WHERE pa.user_id=c.user_id AND pa.old_id=c.id)
  AND (?4 IS NULL OR CASE
    WHEN ?4 IN ('mail','email','gmail') THEN
      (c.source IN ('mail','email','gmail') OR c.source LIKE 'gmail:%' OR c.source LIKE 'email:%')
    WHEN ?4='matrix' THEN (c.source='matrix' OR c.source LIKE 'matrix:%')
    ELSE c.source=?4 END)
  AND (?5 IS NULL OR c.account_ref=?5)
  AND (?6 IS NULL OR c.id IN (SELECT value FROM json_each(?6)))
  AND (?7 IS NULL OR (
    d.id=json_extract(?7,'$[0]') AND c.id=json_extract(?7,'$[1]')
    AND m.rowid=json_extract(?7,'$[2]') AND m.message_id=json_extract(?7,'$[3]')
    AND m.received_at IS json_extract(?7,'$[4]') AND c.source=json_extract(?7,'$[5]')
    AND c.account_ref=json_extract(?7,'$[6]')))
ORDER BY m.received_at DESC,d.id DESC LIMIT ?8 OFFSET ?9
