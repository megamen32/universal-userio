-- Fictional exact MAX receipt; no send/provider/auth operations.
PRAGMA query_only=OFF;
ALTER TABLE task_mandate_operations ADD COLUMN operation_json TEXT;
ALTER TABLE task_mandate_operations ADD COLUMN status TEXT;
ALTER TABLE task_contact_qualifications ADD COLUMN peer_id TEXT;
ALTER TABLE drafts ADD COLUMN body TEXT;
ALTER TABLE drafts ADD COLUMN status TEXT;
ALTER TABLE drafts ADD COLUMN delivery_state TEXT;
ALTER TABLE drafts ADD COLUMN outbox_receipt TEXT;
INSERT INTO conversations VALUES ('a','max-chat','max','fictional',NULL,99,'max:fixture','200'),('b','max-chat','max','foreign',NULL,99,'max:fixture','200');
INSERT INTO messages(user_id,source,message_id,conversation_id,body,received_at,direction,provider_reply_to) VALUES ('a','max','max:fixture|200:92001','max-chat','Фиктивный ответ 😀
line',90,'outgoing',NULL),('a','max','max:fixture|200:92002','max-chat','fixture inbound',99,'incoming','92001'),('b','max','max:fixture|200:92001','max-chat','foreign body',999,'outgoing',NULL);
INSERT INTO task_mandates VALUES ('a','m-max','task-max','actor-max','max:fixture','max',2),('b','m-max','foreign-task','foreign-actor','max:fixture','max',2);
INSERT INTO task_mandate_operations VALUES ('a','m-max','fixture-operation-0001',2,'0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','{"account_ref":"max:fixture","actor_id":"actor-max","attachment_sha256":[],"catalog_binding_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","channel":"max","content_sha256":"d7c2c7bea0b6828982f1b5fb3cd8acc8a2e42d3d365b858dc3856315bda9bf2c","conversation_id":"max-chat","endpoint_id":"endpoint-max","mandate_version":2,"operation_id":"fixture-operation-0001","purpose":"Фиктивная цель 😀\nline","qualification_id":"q-max","recipient_id":"200","task_id":"task-max"}','reserved'),('b','m-max','fixture-operation-0001',2,'0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','{"account_ref":"max:fixture","actor_id":"actor-max","attachment_sha256":[],"catalog_binding_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","channel":"max","content_sha256":"d7c2c7bea0b6828982f1b5fb3cd8acc8a2e42d3d365b858dc3856315bda9bf2c","conversation_id":"max-chat","endpoint_id":"endpoint-max","mandate_version":2,"operation_id":"fixture-operation-0001","purpose":"Фиктивная цель 😀\nline","qualification_id":"q-max","recipient_id":"200","task_id":"task-max"}','reserved');
INSERT INTO task_contact_qualifications VALUES ('a','q-max','project-max','contact-max','namespace-max','source-max','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','max:fixture','max','max-chat','200'),('b','q-max','foreign-project','foreign-contact','foreign-ns','foreign-source','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','max:fixture','max','max-chat','200');
INSERT INTO drafts VALUES ('a','draft-max','max-chat','Фиктивный ответ 😀
line','approved','delivered','92001'),('b','draft-max','max-chat','foreign body','approved','delivered','92001');
INSERT INTO task_mandate_draft_claims VALUES ('a','m-max','fixture-operation-0001','q-max','draft-max','0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'),('b','m-max','fixture-operation-0001','q-max','draft-max','0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa');
PRAGMA query_only=ON;
