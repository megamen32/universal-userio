-- Owned synthetic extension of the primary list fixture.
PRAGMA query_only=OFF;
ALTER TABLE messages ADD COLUMN sender TEXT DEFAULT 'fixture sender';
ALTER TABLE messages ADD COLUMN edited_at REAL;
ALTER TABLE messages ADD COLUMN provider_reply_to TEXT;
ALTER TABLE messages ADD COLUMN provider_thread_id TEXT;
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT);
CREATE TABLE task_mandate_draft_claims(user_id TEXT,mandate_id TEXT,operation_id TEXT,qualification_id TEXT,draft_id TEXT,operation_hash TEXT,binding_hash TEXT);
CREATE TABLE task_mandates(user_id TEXT,id TEXT,task_id TEXT,actor_id TEXT,account_ref TEXT,channel TEXT,version INTEGER);
CREATE TABLE task_mandate_operations(user_id TEXT,mandate_id TEXT,operation_id TEXT,mandate_version INTEGER,operation_hash TEXT);
CREATE TABLE task_contact_qualifications(user_id TEXT,id TEXT,project_id TEXT,catalog_contact_id TEXT,catalog_namespace TEXT,catalog_record_id TEXT,binding_hash TEXT,account_ref TEXT,provider TEXT,conversation_id TEXT);
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT);
INSERT INTO messages(user_id,source,message_id,conversation_id,body,received_at,direction,provider_reply_to)
 VALUES ('a','telegram','reply-positive','t-new','fixture reply',40,'incoming','native-1'),
        ('a','mail','duplicate','mail','fixture mail',35,'incoming',NULL),
        ('a','gmail:fixture','duplicate','gmail','fixture same provider id',34,'incoming',NULL);
PRAGMA query_only=ON;
