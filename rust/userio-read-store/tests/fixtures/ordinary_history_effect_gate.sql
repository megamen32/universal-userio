-- Fictional outgoing blank and attached messages cannot be edited; the
-- second eligible call is an independently observed absent recording.
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at) VALUES
 ('owner-a','telegram','fixture-blank','tg%2Fdetail','sender-tg','   ','outgoing',12,NULL,NULL,NULL,'',NULL),
 ('owner-a','telegram','fixture-attached','tg%2Fdetail','sender-tg','Attached outgoing','outgoing',13,NULL,NULL,NULL,'',NULL),
 ('owner-a','telegram','fixture-no-audio','tg%2Fdetail','sender-tg','Звонок завершён without recording','system',14,NULL,NULL,NULL,'',NULL);
INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,src,attachment_id,provider_ref,transcript,transcription_status,transcription_model,provider_media_id)
 VALUES ('owner-a','telegram','fixture-attached',0,'file','text/plain','fixture.txt',1,NULL,'fixture-attached-id',NULL,NULL,NULL,NULL,NULL);
