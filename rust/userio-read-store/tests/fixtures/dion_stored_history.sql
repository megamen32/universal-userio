INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('fictional-owner','capability:read','1',0),('fictional-noread','capability:read','0',0)
 ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
 ('fictional-owner','dion:owner','dion','Fixture DION',1,0,'connector:fixture',1),
 ('fictional-owner','dion:other','dion','Other DION',1,0,'connector:other',1),
 ('fictional-owner','dion:disabled','dion','Disabled DION',1,0,'connector:disabled',0),
 ('fictional-owner','dion:noread','dion','Unreadable DION',0,0,'connector:noread',1),
 ('fictional-other','dion:foreign','dion','Foreign DION',1,0,'connector:foreign',1),
 ('fictional-noread','dion:locked','dion','Locked DION',1,0,'connector:locked',1);
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','dion-chat','dion-chat-key','dion','dion','Fixture room',NULL,'approve',1,'group','room-a','dion:owner'),
 ('fictional-owner','dion-bad-prefix','dion-bad-prefix-key','dion','dion','Fixture room',NULL,'approve',1,'group','room-b','dion:owner'),
 ('fictional-owner','dion-bad-id','dion-bad-id-key','dion','dion','Fixture room',NULL,'approve',1,'group','room-c','dion:owner'),
 ('fictional-owner','dion-bad-source','dion-bad-source-key','dion','dion:owner','Fixture room',NULL,'approve',1,'group','room-a','dion:owner'),
 ('fictional-owner','dion-other','dion-other-key','dion','dion','Other room',NULL,'approve',1,'group','room-other','dion:other'),
 ('fictional-owner','dion-disabled','dion-disabled-key','dion','dion','Disabled room',NULL,'approve',1,'group','room-disabled','dion:disabled'),
 ('fictional-owner','dion-noread','dion-noread-key','dion','dion','Unreadable room',NULL,'approve',1,'group','room-noread','dion:noread'),
 ('fictional-other','dion-foreign','dion-foreign-key','dion','dion','Foreign room',NULL,'approve',1,'group','room-foreign','dion:foreign'),
 ('fictional-noread','dion-locked','dion-locked-key','dion','dion','Locked room',NULL,'approve',1,'group','room-locked','dion:locked');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (6101,'fictional-owner','dion','dion:owner|room-a:first-1','dion-chat','peer-1','first body','incoming',1,NULL,'','thread-1',NULL),
 (6102,'fictional-owner','dion','dion:owner|room-a:second_2','dion-chat','peer-2','second body','incoming',2,NULL,'first-1','thread-1',2.5),
 (6103,'fictional-owner','dion','dion:owner|room-a:own-3','dion-chat','room-a','owner body','outgoing',2,NULL,'second_2','thread-1',NULL),
 (6104,'fictional-owner','dion','dion:other|room-b:wrong','dion-bad-prefix','peer-3','wrong owner prefix','incoming',1,NULL,'','',NULL),
 (6105,'fictional-owner','dion','dion:owner|room-c:bad.id','dion-bad-id','peer-3','invalid provider identity','incoming',1,NULL,'','',NULL),
 (6106,'fictional-other','dion','dion:foreign|room-foreign:private','dion-foreign','foreign','unrelated','incoming',1,NULL,'','',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id,provider_ref) VALUES
 ('fictional-owner','dion','dion:owner|room-a:second_2',7,'document','text/plain','dion.txt',5,'dion-media','synthetic-private-provider-reference');
