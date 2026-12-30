-- Synthetic scale only, appended to the existing exact-composition fixture.
-- 500 messages per owner, colliding source/account/conversation/message IDs
-- across owners, half beta/half gamma, plus scoped routing metadata.
INSERT INTO conversations VALUES
 ('fixture-owner','bench-chat','telegram','Synthetic benchmark group','telegram:bench','90','group'),
 ('other-owner','bench-chat','telegram','Foreign benchmark group','telegram:bench','90','group');
INSERT INTO search_profiles VALUES
 ('fixture-owner','bench-chat','synthetic_benchmark','Synthetic','Benchmark',''),
 ('other-owner','bench-chat','foreign_benchmark','Foreign','Benchmark','');
WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<500)
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,deleted_at,direction,provider_thread_id,provider_reply_to)
SELECT 2000+i,'fixture-owner','telegram','telegram:bench|90:'||i,'bench-chat',
 CASE WHEN i%2=0 THEN 'Alpha beta sample' ELSE 'Alpha gamma sample' END,
 'Synthetic sender',i,NULL,'incoming','','' FROM n
UNION ALL
SELECT 3000+i,'other-owner','telegram','telegram:bench|90:'||i,'bench-chat',
 CASE WHEN i%2=0 THEN 'Alpha beta sample' ELSE 'Alpha gamma sample' END,
 'Foreign sender',i,NULL,'incoming','','' FROM n;
INSERT INTO search_documents(id,user_id,conversation_id,kind,message_rowid,text)
SELECT rowid+10000,user_id,conversation_id,'message',rowid,lower(body)||' '||lower(sender)
FROM messages WHERE rowid BETWEEN 2001 AND 3500;
INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents WHERE id>=12001;
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,provider_ref)
SELECT user_id,source,message_id,0,'telegram_routing','','',
 CASE WHEN user_id='fixture-owner'
 THEN '{"author_id":77,"author_name":"Synthetic Benchmark Author","reply_to_msg_id":31,"forum_topic":true}'
 ELSE '{"author_id":88,"author_name":"Foreign Benchmark Author","reply_to_msg_id":32,"forum_topic":true}' END
FROM messages WHERE rowid>=2001 AND rowid%17=0;
