UNION
SELECT d.id FROM attachment_search_fts f
CROSS JOIN attachment_search_text a ON a.rowid=f.rowid
CROSS JOIN message_attachments ma ON ma.user_id=a.user_id AND ma.source=a.source AND ma.message_id=a.message_id AND ma.idx=a.idx
CROSS JOIN messages m ON m.user_id=a.user_id AND m.source=a.source AND m.message_id=a.message_id
CROSS JOIN search_documents d ON d.user_id=m.user_id AND d.message_rowid=m.rowid
WHERE attachment_search_fts MATCH ?2 AND a.user_id=?1 COLLATE BINARY
  AND m.user_id=?1 COLLATE BINARY AND d.user_id=?1 COLLATE BINARY
  AND NOT EXISTS(SELECT 1 FROM json_each(?3) WHERE instr(a.text,value)<=0)
