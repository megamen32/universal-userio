-- Synthetic diagnostic virtual chat only. Same data for legacy and Rust.
CREATE TABLE IF NOT EXISTS diagnostic_chats(
 user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, request_id TEXT NOT NULL,
 actor_ref TEXT NOT NULL, title TEXT NOT NULL, create_hash TEXT NOT NULL,
 PRIMARY KEY(user_id,conversation_id), UNIQUE(user_id,request_id));
CREATE TABLE IF NOT EXISTS diagnostic_chat_requests(
 user_id TEXT NOT NULL, conversation_id TEXT NOT NULL, request_id TEXT NOT NULL,
 input_hash TEXT NOT NULL, message_id TEXT NOT NULL,
 PRIMARY KEY(user_id,conversation_id,request_id));
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,account_ref,conversation_kind,peer_id) VALUES
 ('fictional-other-owner','fixture-virtual','fixture-own','diagnostic','diagnostic','fixture-sender',NULL,'approve',1,'diagnostic','unknown','fixture-virtual'),
 ('fictional-configured-owner','fixture-virtual','fixture-foreign','diagnostic','diagnostic','foreign-sender',NULL,'approve',1,'diagnostic','unknown','fixture-virtual'),
 ('fictional-configured-owner','fixture-foreign-only','fixture-foreign-only','diagnostic','diagnostic','foreign-sender',NULL,'approve',1,'diagnostic','unknown','fixture-foreign-only'),
 ('fictional-other-owner','fixture-ordinary','fixture-ordinary','route','telegram','ordinary-sender',NULL,'approve',1,'telegram:fixture','direct','fixture-peer');
INSERT INTO diagnostic_chats VALUES
 ('fictional-other-owner','fixture-virtual','fixture-own-id','opaque-fixture-actor','Virtual fixture title','fixture-hash'),
 ('fictional-configured-owner','fixture-virtual','fixture-foreign-id','foreign-actor','Foreign title','fixture-foreign-hash'),
 ('fictional-configured-owner','fixture-foreign-only','fixture-foreign-only-id','foreign-actor','Foreign title','fixture-foreign-hash');
INSERT INTO contact_names(user_id,source,sender,name,updated_at,is_explicit) VALUES
 ('fictional-other-owner','diagnostic','fixture-sender','Virtual display',1,1);
WITH RECURSIVE seq(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM seq WHERE i<202)
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,sender_is_bot,edited_at,provider_reply_to,provider_thread_id,provider_read,deleted_at,outbox_receipt)
 SELECT 'fictional-other-owner','diagnostic',printf('fixture-message-%03d',999-i),'fixture-virtual','fixture-sender',printf('Fixture virtual body %d',i),
 CASE WHEN i%2=0 THEN 'incoming' ELSE 'outgoing' END,CAST(i/2 AS REAL),NULL,0,NULL,'','',NULL,
 CASE WHEN i=202 THEN 900.0 ELSE NULL END,'' FROM seq;
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
 ('fictional-configured-owner','diagnostic','fixture-message-998','fixture-virtual','foreign-sender','foreign-body',900),
 ('fictional-other-owner','telegram','fixture-ordinary','fixture-ordinary','ordinary-sender','ordinary-body',900);
