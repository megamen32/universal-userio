INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','phone-chat','phone-key','route','phone','fixture phone',NULL,'approve',4,'direct','44','phone:fixture'),
 ('fictional-owner','phone-ordinary','phone-ordinary-key','route','phone','fixture ordinary',NULL,'approve',2,'direct','45','phone:fixture'),
 ('fictional-owner','phone-unverified-archive','phone-archive-key','route','phone','fixture archive',NULL,'approve',6,'direct','46','phone:fixture');
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
 ('fictional-owner','phone','phone-a','phone-chat','fixture phone','ordinary older','incoming',1),
 ('fictional-owner','phone','phone-b','phone-chat','fixture phone','ordinary newer','incoming',2),
 ('fictional-owner','phone','phone-c','phone-chat','fixture phone','Звонок завершён','system',3),
 ('fictional-owner','phone','phone-d','phone-chat','fixture phone','anchor','incoming',4),
 ('fictional-owner','phone','phone-ordinary-a','phone-ordinary','fixture ordinary','ordinary text','incoming',2),
 ('fictional-owner','phone','agentcall-archive-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','phone-unverified-archive','aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','Звонок завершён','system',5),
 ('fictional-owner','phone','phone-archive-anchor','phone-unverified-archive','fixture archive','anchor','incoming',6);
-- An actual plausible archive event with invalid custody. Native must refuse
-- this claim before any filesystem observation, not guess recording absence.
INSERT INTO settings(key,value) VALUES ('agentcall_archive_owner_v1:aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa','invalid-fixture-claim');
