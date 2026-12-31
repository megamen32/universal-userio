-- Synthetic same-owner canonical MAX reply and foreign exact-id decoy. No live provider.
INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
 ('fictional-other-owner','max-chat','own','route','max','Own max',99,'max:fixture','200'),
 ('fictional-configured-owner','max-chat','foreign','route','max','Foreign max',999,'max:fixture','200');
INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction,provider_reply_to,provider_read) VALUES
 ('fictional-other-owner','max','max:fixture|200:92001','max-chat','Own sender','Фиктивный ответ 😀
line',90,'outgoing','',0),
 ('fictional-other-owner','max','max:fixture|200:92002','max-chat','Own sender','fixture inbound',99,'incoming','92001',0),
 ('fictional-configured-owner','max','max:fixture|200:92001','max-chat','Foreign sender','foreign body',999,'outgoing','',0);
INSERT INTO task_mandates(user_id,id,issuer_user_id,task_id,actor_id,account_ref,channel,recipient_ids_json,purpose,max_sends,version,policy_hash,created_at,expires_at) VALUES
 ('fictional-other-owner','m-max','fictional-other-owner','task-max','actor-max','max:fixture','max','[]','toy',1,2,'hash',1,99),
 ('fictional-configured-owner','m-max','fictional-configured-owner','foreign-task','foreign-actor','max:fixture','max','[]','toy',1,2,'hash',1,99);
INSERT INTO task_mandate_operations(user_id,mandate_id,operation_id,mandate_version,operation_hash,operation_json,status,created_at) VALUES
 ('fictional-other-owner','m-max','fixture-operation-0001',2,'0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','{"account_ref":"max:fixture","actor_id":"actor-max","attachment_sha256":[],"catalog_binding_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","channel":"max","content_sha256":"d7c2c7bea0b6828982f1b5fb3cd8acc8a2e42d3d365b858dc3856315bda9bf2c","conversation_id":"max-chat","endpoint_id":"endpoint-max","mandate_version":2,"operation_id":"fixture-operation-0001","purpose":"Фиктивная цель 😀\nline","qualification_id":"q-max","recipient_id":"200","task_id":"task-max"}','reserved',1),
 ('fictional-configured-owner','m-max','fixture-operation-0001',2,'0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','{"account_ref":"max:fixture","actor_id":"actor-max","attachment_sha256":[],"catalog_binding_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","channel":"max","content_sha256":"d7c2c7bea0b6828982f1b5fb3cd8acc8a2e42d3d365b858dc3856315bda9bf2c","conversation_id":"max-chat","endpoint_id":"endpoint-max","mandate_version":2,"operation_id":"fixture-operation-0001","purpose":"Фиктивная цель 😀\nline","qualification_id":"q-max","recipient_id":"200","task_id":"task-max"}','reserved',1);
INSERT INTO task_contact_identity_bindings(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_hash,created_at) VALUES
 ('fictional-other-owner','bind','task-max','actor-max','project-max','namespace-max','source-max','contact-max','max','max:fixture','200','user','endpoint-max','max-chat','identity-hash',1);
INSERT INTO task_contact_qualifications(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,catalog_revision,contact_version,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_binding_id,binding_hash,expires_at,created_at) VALUES
 ('fictional-other-owner','q-max','task-max','actor-max','project-max','namespace-max','source-max','contact-max','rev','v','max','max:fixture','200','user','endpoint-max','max-chat','bind','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',99,1);
INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,outbox_receipt) VALUES
 ('fictional-other-owner','draft-max','max-chat','Фиктивный ответ 😀
line','approved',1,'delivered','92001');
INSERT INTO task_mandate_draft_claims(user_id,draft_id,mandate_id,operation_id,qualification_id,operation_hash,binding_hash,created_at) VALUES
 ('fictional-other-owner','draft-max','m-max','fixture-operation-0001','q-max','0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1);
INSERT INTO task_contact_identity_bindings(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_hash,created_at) VALUES
 ('fictional-configured-owner','bind','foreign-task','foreign-actor','foreign-project','foreign-ns','foreign-source','foreign-contact','max','max:fixture','200','user','endpoint-max','max-chat','identity-hash',1);
INSERT INTO task_contact_qualifications(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,catalog_revision,contact_version,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_binding_id,binding_hash,expires_at,created_at) VALUES
 ('fictional-configured-owner','q-max','foreign-task','foreign-actor','foreign-project','foreign-ns','foreign-source','foreign-contact','rev','v','max','max:fixture','200','user','endpoint-max','max-chat','bind','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',99,1);
INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,delivery_state,outbox_receipt) VALUES
 ('fictional-configured-owner','draft-max','max-chat','foreign body','approved',1,'delivered','92001');
INSERT INTO task_mandate_draft_claims(user_id,draft_id,mandate_id,operation_id,qualification_id,operation_hash,binding_hash,created_at) VALUES
 ('fictional-configured-owner','draft-max','m-max','fixture-operation-0001','q-max','0a2a189e86d8b0d176c3c910dd750401372402b103d3ab227355847fce61c3df','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1);
