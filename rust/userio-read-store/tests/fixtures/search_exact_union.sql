-- Fictional mixed hit sets: two document IDs hit both arms, two body-only,
-- two attachment-only, and a NULL ordering boundary.
UPDATE messages SET body='needle gamma' WHERE rowid IN (11,12,14,19);
UPDATE search_documents SET text='needle gamma' WHERE id IN (101,102,104,109);
UPDATE search_fts SET text='needle gamma' WHERE rowid IN (101,102,104,109);
INSERT INTO messages(rowid,user_id,conversation_id,message_id,body,received_at,deleted_at,direction,provider_thread_id,provider_reply_to,source)
VALUES(20,'fixture-a','same','m20','needle gamma',NULL,NULL,'in','','','telegram');
INSERT INTO search_documents VALUES(113,'fixture-a','same',20,'message','needle gamma');
INSERT INTO search_fts(rowid,text) VALUES(113,'needle gamma');
