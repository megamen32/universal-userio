INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('fictional-owner','capability:read','1',0),('fictional-noread','capability:read','0',0)
 ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
 ('fictional-owner','yandex:owner','yandex','Fixture Yandex',1,0,'connector:fixture',1),
 ('fictional-owner','yandex:other','yandex','Other Yandex',1,0,'connector:other',1),
 ('fictional-owner','yandex:disabled','yandex','Disabled Yandex',1,0,'connector:disabled',0),
 ('fictional-owner','yandex:noread','yandex','Unreadable Yandex',0,0,'connector:noread',1),
 ('fictional-other','yandex:foreign','yandex','Foreign Yandex',1,0,'connector:foreign',1),
 ('fictional-noread','yandex:locked','yandex','Locked Yandex',1,0,'connector:locked',1);
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','yandex-chat','yandex-chat-key','yandex','yandex','Fixture room',NULL,'approve',1,'group','room-y','yandex:owner'),
 ('fictional-owner','yandex-bad-source','yandex-bad-source-key','yandex','yandex:owner','Fixture room',NULL,'approve',1,'group','room-y','yandex:owner'),
 ('fictional-owner','yandex-other','yandex-other-key','yandex','yandex','Other room',NULL,'approve',1,'group','room-other','yandex:other'),
 ('fictional-owner','yandex-disabled','yandex-disabled-key','yandex','yandex','Disabled room',NULL,'approve',1,'group','room-disabled','yandex:disabled'),
 ('fictional-owner','yandex-noread','yandex-noread-key','yandex','yandex','Unreadable room',NULL,'approve',1,'group','room-noread','yandex:noread'),
 ('fictional-other','yandex-foreign','yandex-foreign-key','yandex','yandex','Foreign room',NULL,'approve',1,'group','room-foreign','yandex:foreign'),
 ('fictional-noread','yandex-locked','yandex-locked-key','yandex','yandex','Locked room',NULL,'approve',1,'group','room-locked','yandex:locked');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (8101,'fictional-owner','yandex','same','yandex-chat','peer-1','first body','incoming',1,NULL,'','thread-1',NULL),
 (8102,'fictional-owner','yandex','yandex:owner|room-y:opaque','yandex-chat','peer-2','second body','incoming',2,NULL,'same','thread-1',2.5),
 (8103,'fictional-owner','yandex','out','yandex-chat','room-y','owner body','outgoing',2,NULL,'yandex:owner|room-y:opaque','thread-1',NULL),
 (8104,'fictional-owner','yandex','deleted','yandex-chat','peer-3','deleted body','incoming',3,4,'','',NULL),
 (8105,'fictional-other','yandex','same','yandex-foreign','foreign','unrelated','incoming',1,NULL,'','',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id,provider_ref) VALUES
 ('fictional-owner','yandex','yandex:owner|room-y:opaque',7,'document','text/plain','fixture.txt',5,'yandex-media','synthetic-provider-reference');
