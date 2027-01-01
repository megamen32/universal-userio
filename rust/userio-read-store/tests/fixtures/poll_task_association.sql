CREATE TABLE task_mandate_draft_claims(user_id TEXT,draft_id TEXT,mandate_id TEXT,operation_id TEXT,qualification_id TEXT,operation_hash TEXT,binding_hash TEXT);
CREATE TABLE task_mandates(user_id TEXT,id TEXT,task_id TEXT,actor_id TEXT,account_ref TEXT,channel TEXT,version INTEGER);
CREATE TABLE task_mandate_operations(user_id TEXT,mandate_id TEXT,operation_id TEXT,mandate_version INTEGER,operation_hash TEXT);
CREATE TABLE task_contact_qualifications(user_id TEXT,id TEXT,project_id TEXT,catalog_contact_id TEXT,catalog_namespace TEXT,catalog_record_id TEXT,binding_hash TEXT,account_ref TEXT,provider TEXT,conversation_id TEXT);
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT);
