-- ONLY the owned read-only synthetic test fixture has this extraction table.
SELECT CASE WHEN length(CAST(e.extracted_text AS BLOB))<=?9 THEN e.extracted_text END,
       CASE WHEN length(CAST(a.text AS BLOB))<=?9 THEN a.text END
FROM search_documents d
JOIN messages m ON m.rowid=d.message_rowid AND m.user_id=d.user_id
JOIN conversations c ON c.user_id=d.user_id AND c.id=d.conversation_id
JOIN message_attachments ma ON ma.user_id=m.user_id AND ma.source=m.source AND ma.message_id=m.message_id
JOIN attachment_search_text a ON a.user_id=ma.user_id AND a.source=ma.source
 AND a.message_id=ma.message_id AND a.idx=ma.idx
JOIN fixture_live_attachment_text e ON e.user_id=ma.user_id AND e.source=ma.source
 AND e.message_id=ma.message_id AND e.idx=ma.idx
WHERE d.user_id=?1 AND m.user_id=?1 AND c.user_id=?1
 AND d.id=?2 AND d.message_rowid=?3 AND c.source=?4 AND m.source=c.source
 AND COALESCE(c.account_ref,'')=?5 AND c.id=?6 AND m.message_id=?7
 AND m.received_at IS ?8 AND m.conversation_id=c.id AND m.deleted_at IS NULL
 AND d.kind='message' AND NOT EXISTS (SELECT 1 FROM phone_conversation_aliases pa
 WHERE pa.user_id=c.user_id AND pa.old_id=c.id)
ORDER BY e.idx LIMIT ?10
