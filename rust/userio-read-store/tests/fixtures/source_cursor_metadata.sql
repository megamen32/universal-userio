-- Fictional source/account metadata only. Recent IDs deliberately include
-- deleted/seen/outgoing and same-ID rows, as the legacy counter-read does.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at) VALUES
 ('owner-a','ma','ma','route','mail','fixture',1),
 ('owner-a','ga','ga','route','gmail','fixture',1),
 ('owner-a','ea','ea','route','email:fixture','fixture',1),
 ('owner-a','gc','gc','route','gmail:fixture','fixture',1),
 ('owner-a','upper','upper','route','GMAIL','fixture',1),
 ('owner-a','upper-colon','upper-colon','route','GMAIL:fixture','fixture',1),
 ('owner-a','mx','mx','route','matrix','fixture',1),
 ('owner-a','mxc','mxc','route','matrix:fixture','fixture',1),
 ('owner-a','plus','plus','route','source+plus','fixture',1),
 ('owner-a','slash','slash','route','source/with/slash','fixture',1),
 ('owner-a','unicode','unicode','route','источник','fixture',1),
 ('owner-a','percent','percent','route','literal%3A','fixture',1),
 ('owner-a','bad-percent','bad-percent','route','odd%ZZ','fixture',1),
 ('owner-a','invalid-utf8','invalid-utf8','route','�','fixture',1),
 ('owner-a','bulk','bulk','route','bulk','fixture',1),
 ('owner-b','ma','ma','route','mail','foreign',1),
 ('owner-b','foreign','foreign','route','matrix:fixture','foreign',1);
INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES ('owner-a','ma','ga');
INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('owner-a','source_cursor:mail','fixture-mail-cursor',1),
 ('owner-a','source_cursor:gmail','',1),
 ('owner-a','source_cursor:matrix','fixture-matrix-cursor',1),
 ('owner-a','source_cursor:source+plus','fixture-plus-cursor',1),
 ('owner-a','source_cursor:literal%3A','fixture-percent-cursor',1),
 ('owner-b','source_cursor:mail','foreign-cursor',1),
 ('owner-a','other_key','not-a-cursor',1);
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,deleted_at) VALUES
 ('owner-a','mail','same-id','ma','fixture','fictional','incoming',1,NULL,NULL),
 ('owner-a','gmail','same-id','ga','fixture','fictional','outgoing',2,2,NULL),
 ('owner-a','different-message-source','conversation-source','ea','fixture','fictional','incoming',3,3,NULL),
 ('owner-a','gmail:fixture','deleted','gc','fixture','fictional','incoming',4,NULL,5),
 ('owner-a','GMAIL:fixture','case-like','upper-colon','fixture','fictional','system',5,NULL,NULL),
 ('owner-a','GMAIL','uppercase','upper','fixture','fictional','incoming',6,NULL,NULL),
 ('owner-a','matrix','matrix-exact','mx','fixture','fictional','incoming',7,NULL,NULL),
 ('owner-a','matrix:fixture','matrix-prefixed','mxc','fixture','fictional','incoming',8,NULL,NULL),
 ('owner-a','source+plus','plus-id','plus','fixture','fictional','incoming',9,NULL,NULL),
 ('owner-a','source/with/slash','slash-id','slash','fixture','fictional','incoming',10,NULL,NULL),
 ('owner-a','источник','unicode-id','unicode','fixture','fictional','incoming',11,NULL,NULL),
 ('owner-a','literal%3A','percent-id','percent','fixture','fictional','incoming',12,NULL,NULL),
 ('owner-a','odd%ZZ','bad-percent-id','bad-percent','fixture','fictional','incoming',13,NULL,NULL),
 ('owner-a','�','replacement-id','invalid-utf8','fixture','fictional','incoming',14,NULL,NULL),
 ('owner-a','mail','orphan','foreign','fixture','fictional','incoming',999,NULL,NULL),
 ('owner-b','mail','foreign-mail','ma','foreign','fictional','incoming',1000,NULL,NULL),
 ('owner-b','matrix:fixture','foreign-matrix','foreign','foreign','fictional','incoming',1001,NULL,NULL);
WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<505)
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
 SELECT 'owner-a','bulk','bulk-'||i,'bulk','fixture','fictional','incoming',i FROM n;
