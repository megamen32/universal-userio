INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
 ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0),
 ('fictional-noread','capability:read','0',0)
 ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
 ('fictional-owner','matrix:fixture','matrix','Fixture Matrix',1,0,'fixture-only',1),
 ('fictional-owner','matrix:other','matrix','Fixture other Matrix',1,0,'fixture-only',1),
 ('fictional-owner','matrix:disabled','matrix','Fixture disabled Matrix',1,0,'fixture-only',0),
 ('fictional-owner','matrix:no-account-read','matrix','Fixture unreadable Matrix',0,0,'fixture-only',1),
 ('fictional-owner','sms:fixture','sms','Fixture SMS',1,0,'fixture-only',1),
 ('fictional-owner','whatsapp:fixture','whatsapp','Fixture WA',1,0,'fixture-only',1),
 ('fictional-other','matrix:foreign','matrix','Synthetic foreign Matrix',1,0,'fixture-only',1),
 ('fictional-noread','matrix:locked','matrix','Synthetic locked Matrix',1,0,'fixture-only',1);
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
 ('fictional-owner','matrix-chat','matrix-key','matrix','matrix','Fixture room',NULL,'approve',1,'group','!fixture:example.invalid','matrix:fixture'),
 ('fictional-owner','alias-source-chat','matrix-alias-key','matrix','matrix:fixture','Fixture room',NULL,'approve',1,'group','!fixture:example.invalid','matrix:fixture'),
 ('fictional-owner','wrong-account-chat','matrix-other-key','matrix','matrix','Other room',NULL,'approve',1,'group','!other:example.invalid','matrix:other'),
 ('fictional-owner','disabled-chat','matrix-disabled-key','matrix','matrix','Fixture room',NULL,'approve',1,'group','!fixture:example.invalid','matrix:disabled'),
 ('fictional-owner','noread-chat','matrix-noread-key','matrix','matrix','Fixture room',NULL,'approve',1,'group','!fixture:example.invalid','matrix:no-account-read'),
 ('fictional-other','foreign-chat','matrix-foreign-key','matrix','matrix','Foreign room',NULL,'approve',1,'group','!foreign:example.invalid','matrix:foreign'),
 ('fictional-noread','locked-chat','matrix-locked-key','matrix','matrix','Locked room',NULL,'approve',1,'group','!locked:example.invalid','matrix:locked'),
 ('fictional-owner','sms-chat','matrix-fixture-sms-key','sms','sms','+70000000000',NULL,'approve',1,'direct','+70000000000','sms:fixture'),
 ('fictional-owner','wa-chat','matrix-fixture-wa-key','whatsapp','whatsapp','fixture-wa',NULL,'approve',1,'direct','fixture-wa','whatsapp:fixture');
INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at,provider_reply_to,provider_thread_id,edited_at) VALUES
 (5001,'fictional-owner','matrix','!fixture:example.invalid:$first','matrix-chat','@first:example.invalid','first body','incoming',1,NULL,'','$thread',NULL),
 (5002,'fictional-owner','matrix','!fixture:example.invalid:$second','matrix-chat','@second:example.invalid','second body','incoming',2,NULL,'$first','$thread',2.5),
 (5003,'fictional-owner','matrix','!fixture:example.invalid:$self','matrix-chat','@self:example.invalid','owner body','outgoing',2,NULL,'$second','$thread',NULL),
 (5004,'fictional-owner','matrix','!fixture:example.invalid:$deleted','matrix-chat','@second:example.invalid','deleted body','incoming',3,4,'','',NULL),
 (5005,'fictional-other','matrix','$foreign','foreign-chat','@foreign:example.invalid','foreign body','incoming',4,NULL,'','',NULL),
 (5006,'fictional-owner','sms','sms-fixture','sms-chat','+70000000000','sms body','incoming',1,NULL,'','',NULL),
 (5007,'fictional-owner','whatsapp','wa-fixture','wa-chat','fixture-wa','wa body','incoming',1,NULL,'','',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id,provider_ref) VALUES
 ('fictional-owner','matrix','!fixture:example.invalid:$second',7,'document','text/plain','fixture.txt',4,'fixture-media','synthetic-private-provider-reference');
