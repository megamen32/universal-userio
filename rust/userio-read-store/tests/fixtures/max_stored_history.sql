INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('fictional-owner','capability:read','1',0),('fictional-noread','capability:read','0',0)
 ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
 ('fictional-owner','max:owner','max','Fixture MAX',1,0,'connector:fixture',1),
 ('fictional-owner','max:other','max','Other MAX',1,0,'connector:other',1),
 ('fictional-owner','max:disabled','max','Disabled MAX',1,0,'connector:disabled',0),
 ('fictional-owner','max:noread','max','Unreadable MAX',0,0,'connector:noread',1),
 ('fictional-other','max:foreign','max','Foreign MAX',1,0,'connector:foreign',1),
 ('fictional-noread','max:locked','max','Locked MAX',1,0,'connector:locked',1);
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','max-chat','max-chat-key','max','max','Fixture room',NULL,'approve',1,'group','-2000000001','max:owner'),
 ('fictional-owner','max-bad-prefix','max-bad-prefix-key','max','max','Fixture room',NULL,'approve',1,'group','2000000002','max:owner'),
 ('fictional-owner','max-bad-id','max-bad-id-key','max','max','Fixture room',NULL,'approve',1,'group','2000000003','max:owner'),
 ('fictional-owner','max-bad-source','max-bad-source-key','max','max:owner','Fixture room',NULL,'approve',1,'group','-2000000001','max:owner'),
 ('fictional-owner','max-other','max-other-key','max','max','Other room',NULL,'approve',1,'group','room-other','max:other'),
 ('fictional-owner','max-disabled','max-disabled-key','max','max','Disabled room',NULL,'approve',1,'group','room-disabled','max:disabled'),
 ('fictional-owner','max-noread','max-noread-key','max','max','Unreadable room',NULL,'approve',1,'group','room-noread','max:noread'),
 ('fictional-other','max-foreign','max-foreign-key','max','max','Foreign room',NULL,'approve',1,'group','2000000004','max:foreign'),
 ('fictional-noread','max-locked','max-locked-key','max','max','Locked room',NULL,'approve',1,'group','room-locked','max:locked');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (6101,'fictional-owner','max','max:owner|-2000000001:101','max-chat','peer-1','first body','incoming',1,NULL,'','thread-1',NULL),
 (6102,'fictional-owner','max','max--2000000001-102','max-chat','peer-2','second body','incoming',2,NULL,'101','thread-1',2.5),
 (6103,'fictional-owner','max','max:owner|-2000000001:103','max-chat','-2000000001','owner body','outgoing',2,NULL,'102','thread-1',NULL),
 (6104,'fictional-owner','max','max:other|2000000002:104','max-bad-prefix','peer-3','104 owner prefix','incoming',1,NULL,'','',NULL),
 (6105,'fictional-owner','max','max:owner|2000000003:01','max-bad-id','peer-3','invalid provider identity','incoming',1,NULL,'','',NULL),
 (6106,'fictional-other','max','max:foreign|2000000004:105','max-foreign','foreign','unrelated','incoming',1,NULL,'','',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id,provider_ref) VALUES
 ('fictional-owner','max','max--2000000001-102',7,'document','text/plain','max.txt',5,'max-media','synthetic-105-provider-reference');

INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','max-bad-peer','max-bad-peer-key','max','max','Fixture room',NULL,'approve',1,'group','-2000000009','max:owner'),
 ('fictional-owner','max-bad-legacy-id','max-bad-legacy-id-key','max','max','Fixture room',NULL,'approve',1,'group','-2000000010','max:owner');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (6107,'fictional-owner','max','max--2000000089-104','max-bad-peer','peer-3','wrong provider peer','incoming',1,NULL,'','',NULL),
 (6108,'fictional-owner','max','max--2000000010-01','max-bad-legacy-id','peer-3','invalid legacy identity','incoming',1,NULL,'','',NULL);
