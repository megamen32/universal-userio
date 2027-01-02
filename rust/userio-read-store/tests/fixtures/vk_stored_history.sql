INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('fictional-owner','capability:read','1',0),('fictional-noread','capability:read','0',0)
 ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
 ('fictional-owner','vk:owner','vk','Fixture VK',1,0,'connector:fixture',1),
 ('fictional-owner','vk:other','vk','Other VK',1,0,'connector:other',1),
 ('fictional-owner','vk:disabled','vk','Disabled VK',1,0,'connector:disabled',0),
 ('fictional-owner','vk:noread','vk','Unreadable VK',0,0,'connector:noread',1),
 ('fictional-other','vk:foreign','vk','Foreign VK',1,0,'connector:foreign',1),
 ('fictional-noread','vk:locked','vk','Locked VK',1,0,'connector:locked',1);
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','vk-chat','vk-chat-key','vk','vk','Fixture room',NULL,'approve',1,'group','2000000001','vk:owner'),
 ('fictional-owner','vk-bad-prefix','vk-bad-prefix-key','vk','vk','Fixture room',NULL,'approve',1,'group','2000000002','vk:owner'),
 ('fictional-owner','vk-bad-id','vk-bad-id-key','vk','vk','Fixture room',NULL,'approve',1,'group','2000000003','vk:owner'),
 ('fictional-owner','vk-bad-source','vk-bad-source-key','vk','vk:owner','Fixture room',NULL,'approve',1,'group','2000000001','vk:owner'),
 ('fictional-owner','vk-other','vk-other-key','vk','vk','Other room',NULL,'approve',1,'group','room-other','vk:other'),
 ('fictional-owner','vk-disabled','vk-disabled-key','vk','vk','Disabled room',NULL,'approve',1,'group','room-disabled','vk:disabled'),
 ('fictional-owner','vk-noread','vk-noread-key','vk','vk','Unreadable room',NULL,'approve',1,'group','room-noread','vk:noread'),
 ('fictional-other','vk-foreign','vk-foreign-key','vk','vk','Foreign room',NULL,'approve',1,'group','2000000004','vk:foreign'),
 ('fictional-noread','vk-locked','vk-locked-key','vk','vk','Locked room',NULL,'approve',1,'group','room-locked','vk:locked');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (6101,'fictional-owner','vk','vk:owner|2000000001:101','vk-chat','peer-1','first body','incoming',1,NULL,'','thread-1',NULL),
 (6102,'fictional-owner','vk','vk:owner|2000000001:102','vk-chat','peer-2','second body','incoming',2,NULL,'101','thread-1',2.5),
 (6103,'fictional-owner','vk','vk:owner|2000000001:103','vk-chat','2000000001','owner body','outgoing',2,NULL,'102','thread-1',NULL),
 (6104,'fictional-owner','vk','vk:other|2000000002:104','vk-bad-prefix','peer-3','104 owner prefix','incoming',1,NULL,'','',NULL),
 (6105,'fictional-owner','vk','vk:owner|2000000003:01','vk-bad-id','peer-3','invalid provider identity','incoming',1,NULL,'','',NULL),
 (6106,'fictional-other','vk','vk:foreign|2000000004:105','vk-foreign','foreign','unrelated','incoming',1,NULL,'','',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id,provider_ref) VALUES
 ('fictional-owner','vk','vk:owner|2000000001:102',7,'document','text/plain','vk.txt',5,'vk-media','synthetic-105-provider-reference');
