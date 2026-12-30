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

-- Retained statuses and exact ordering, including a scheduled approved draft.
INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt,delivery_state,delivery_attempts,sending_at,delivery_next_check_at,delivery_last_checked_at,delivery_reason,delivery_evidence_json)
 VALUES ('owner-a','fixture-scheduled','sms-detail','Scheduled draft','approved',2,NULL,'scheduled',2,1.25,3,2.25,'fixture reason','{"schedule":true}'),
 ('owner-a','fixture-uncertain','sms-detail','Uncertain draft','sending',3,'','unknown',1,2.5,NULL,3.0,'fixture uncertain','[1,false]'),
 ('owner-a','fixture-fresh','sms-detail','Fresh proposal','proposed',4000000000,NULL,'',0,NULL,NULL,NULL,'','{}'),
 ('owner-b','fixture-approved','sms-detail','Foreign same id','approved',2,'foreign-same-id','',0,NULL,NULL,NULL,'','{}'),
 ('owner-a','fixture-alias-row','history-alias','Noncanonical draft','approved',2,NULL,'',0,NULL,NULL,NULL,'','{}');
INSERT INTO draft_context_snapshots(user_id,draft_id,conversation_id,context_json) VALUES
 ('owner-a','fixture-tg-draft','tg%2Fdetail','{"source": "telegram", "message_id": "a", "body": "First", "received_at": 10.0, "fingerprint": "d23cd17ada0ce82dadeb4c9a0e46d4ee02e02220c1b45121bb04d9074bf42e9d"}'),
 ('owner-a','fixture-scheduled','sms-detail','{"source": "sms", "message_id": "missing-anchor", "body": "Earlier reply source", "received_at": 1.0, "fingerprint": "0000000000000000000000000000000000000000000000000000000000000000"}'),
 ('owner-b','fixture-approved','sms-detail','{"foreign":true}');
-- 21 events, newest 20 retained in the response, plus isolated foreign row.
WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<21)
INSERT INTO draft_delivery_reconciliation_events(event_id,user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json)
 SELECT i,'owner-a','fixture-scheduled',i,i%2,'sending','unknown','approved','scheduled','fixture','event '||i,'{"fictional":true}' FROM n;
INSERT INTO draft_delivery_reconciliation_events(event_id,user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json)
 VALUES (100,'owner-b','fixture-scheduled',100,1,'sending','unknown','approved','scheduled','foreign','foreign event','{}');

INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt)
 VALUES ('owner-a','fixture-tg-stale','tg%2Fdetail','Retained but stale','rejected',2,NULL);
INSERT INTO draft_context_snapshots(user_id,draft_id,conversation_id,context_json)
 VALUES ('owner-a','fixture-tg-stale','tg%2Fdetail','{"source": "telegram", "message_id": "a", "body": "Old text", "received_at": 10.0, "fingerprint": "0000000000000000000000000000000000000000000000000000000000000000"}');
