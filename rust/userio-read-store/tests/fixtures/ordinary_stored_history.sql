-- Synthetic shared Python Store and Rust selection rows.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at) VALUES
 ('owner-a','raw%2Fid','a','a','telegram','fixture',10),
 ('owner-a','phone','b','b','phone','fixture',10),
 ('owner-a','empty','c','c','sms','fixture',10),
 ('owner-b','raw%2Fid','a','a','telegram','fixture',10),
 ('owner-b','other-only','b','b','telegram','fixture',10);
INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES
 ('owner-a','alias','raw%2Fid'),
 ('owner-a','foreign','other-only'),
 ('owner-a','chain','alias');
-- Oldest insertion has lexically largest ID, but must be excluded before
-- the presentation sort. Deleted and other-owner rows must not count.
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
 VALUES ('owner-a','telegram','z-old','raw%2Fid','fixture','old insertion',10);
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<200)
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
 SELECT 'owner-a','telegram',printf('m%03d',i),'raw%2Fid','fixture',printf('m%03d',i),10 FROM seq;
UPDATE messages SET direction='outgoing',seen_at=11,edited_at=12,provider_read=0
 WHERE user_id='owner-a' AND message_id='m200';
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,deleted_at)
 VALUES ('owner-a','telegram','deleted','raw%2Fid','fixture','deleted',99,100);
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
 VALUES ('owner-b','telegram','m200','raw%2Fid','fixture','other',10),
 ('owner-b','telegram','only','other-only','fixture','foreign',10);
