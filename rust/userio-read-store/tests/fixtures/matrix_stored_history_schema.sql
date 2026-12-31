CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,can_reply INTEGER,credential_ref TEXT,enabled INTEGER,PRIMARY KEY(user_id,id));
CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,conversation_kind TEXT,peer_id TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL,provider_reply_to TEXT,provider_thread_id TEXT,edited_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,attachment_id TEXT,provider_ref TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
