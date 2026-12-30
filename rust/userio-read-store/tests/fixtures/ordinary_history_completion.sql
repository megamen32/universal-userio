-- Extra fictional source row eligible for the existing call-audio effect.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind,identity_id,response_mode)
 VALUES ('owner-a','matrix-audio','matrix-audio','route-matrix','matrix:fixture','fixture-caller',10,'matrix:fixture','matrix-peer','direct',NULL,'approve');
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at)
 VALUES ('owner-a','matrix:fixture','matrixcall-archive-fixture','matrix-audio','fixture-caller','Запись входящего звонка Matrix','system',10,NULL,NULL,NULL,'',NULL);

-- Same admitted Telegram page also needs its independent edit and draft facts.
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at)
 VALUES ('owner-a','telegram','fixture-call','tg%2Fdetail','sender-tg','Звонок завершён: fixture','system',11,NULL,NULL,NULL,'',NULL);
INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt)
 VALUES ('owner-a','fixture-tg-draft','tg%2Fdetail','Kept reply','approved',1,NULL);
