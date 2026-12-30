-- Fictional post-expiry stored history; only approved/rejected draft rows.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind,identity_id,response_mode) VALUES
 ('owner-a','tg%2Fdetail','tg','route-tg','telegram','sender-tg',10,'telegram:fixture','peer-tg','direct','fixture-identity','suggest'),
 ('owner-a','max-group','mx','route-max','max','group-sender',10,'max:fixture','group-peer','group',NULL,'approve'),
 ('owner-a','sms-detail','sms','route-sms','sms','sender-sms',10,'sms:fixture','peer-sms','direct',NULL,'approve'),
 ('owner-a','empty','empty','route-empty','telegram','empty-sender',10,'telegram:fixture','empty-peer','direct',NULL,'approve'),
 ('owner-a','phone','phone','route-phone','phone','caller',10,'phone:fixture','phone-peer','direct',NULL,'approve'),
 ('owner-b','tg%2Fdetail','tg','other-route','telegram','other-sender',10,'telegram:fixture','peer-tg','direct',NULL,'approve'),
 ('owner-b','sms-detail','sms','other-route','sms','sender-sms',10,'sms:fixture','peer-sms','direct',NULL,'approve'),
 ('owner-b','foreign-only','foreign','other-route','max','foreign-sender',10,'max:fixture','group-peer','group',NULL,'approve');
INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES
 ('owner-a','history-alias','tg%2Fdetail'),('owner-a','foreign','foreign-only'),('owner-a','chain','history-alias');
INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES
 ('owner-a','telegram','sender-tg','Old fixture name',0,10),
 ('owner-a','max','chat:max:fixture:group-peer','Fictional group',1,10),
 ('owner-a','max','member-a','Fictional Member',1,10),
 ('owner-b','max','member-b','Foreign Member',1,10),
 ('owner-b','telegram','other-sender','Foreign label',1,10);
INSERT INTO search_profiles(user_id,conversation_id,username,first_name,last_name,phone) VALUES
 ('owner-a','tg%2Fdetail','@@fixture','  First ',' Last  ','555-fictional'),
 ('owner-a','empty','@@empty','','',''),
 ('owner-b','tg%2Fdetail','foreign','Foreign','Person','');
INSERT INTO telegram_history_state(user_id,account_ref,peer_id,oldest_id,complete,fetched_count,updated_at) VALUES
 ('owner-a','telegram:fixture','peer-tg',9,1,123,10),
 ('owner-b','telegram:fixture','peer-tg',5,0,20,10);
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at) VALUES
 ('owner-a','telegram','b','tg%2Fdetail','sender-tg','Second','outgoing',10,11,12,0,'non-sms-private',NULL),
 ('owner-a','telegram','a','tg%2Fdetail','sender-tg','First','incoming',10,NULL,NULL,NULL,'',NULL),
 ('owner-a','telegram','deleted','tg%2Fdetail','sender-tg','Deleted','incoming',99,NULL,NULL,NULL,'',100),
 ('owner-b','telegram','a','tg%2Fdetail','other-sender','Foreign body','incoming',10,NULL,NULL,NULL,'',NULL),
 ('owner-a','max','m1','max-group','member-a','Group one','incoming',20,NULL,NULL,NULL,'',NULL),
 ('owner-a','max','m2','max-group','member-b','Group two','incoming',21,NULL,NULL,NULL,'',NULL),
 ('owner-a','sms','s1','sms-detail','sender-sms','Exact approved reply','outgoing',30,NULL,NULL,NULL,'fictional-receipt',NULL),
 ('owner-a','sms','s2','sms-detail','sender-sms','Different body','outgoing',31,NULL,NULL,NULL,'fictional-receipt',NULL),
 ('owner-a','sms','s3','sms-detail','sender-sms','Rejected reply','outgoing',32,NULL,NULL,NULL,'fictional-rejected',NULL),
 ('owner-a','sms','s-expired','sms-detail','sender-sms','Expired reply','outgoing',33,NULL,NULL,NULL,'fictional-expired',NULL),
 ('owner-a','sms','s4','sms-detail','sender-sms','Foreign reply','outgoing',33,NULL,NULL,NULL,'fictional-foreign',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,transcript,transcription_status,transcription_model,provider_media_id) VALUES
 ('owner-a','telegram','a',2,'file','text/plain','second.txt',4,'fixture-src-2','fixture-a2','fixture-provider-2',NULL,NULL,NULL,'fixture-media'),
 ('owner-a','telegram','a',0,'audio','audio/ogg','first.ogg',NULL,NULL,'fixture-a1',NULL,'Fictional transcript','complete','fixture-model',NULL),
 ('owner-b','telegram','a',0,'file','text/plain','foreign.txt',9,NULL,'foreign-attachment',NULL,NULL,NULL,NULL,NULL),
 ('owner-a','telegram','deleted',0,'file','text/plain','deleted.txt',1,NULL,'deleted-attachment',NULL,NULL,NULL,NULL,NULL);
INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
 ('owner-a','fixture-approved','sms-detail','Exact approved reply','approved',1,'fictional-receipt'),
 ('owner-a','fixture-rejected','sms-detail','Rejected reply','rejected',1,'fictional-rejected'),
 ('owner-a','fixture-expired','sms-detail','Expired reply','expired',1,'fictional-expired'),
 ('owner-b','fixture-foreign','sms-detail','Foreign reply','approved',1,'fictional-foreign');
