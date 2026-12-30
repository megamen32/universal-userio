CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,outbox_receipt TEXT,media_ids TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE vk_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT,native_ref TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,draft_id));
CREATE TABLE max_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT,native_attachment TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,draft_id));
INSERT INTO conversations VALUES ('fictional-owner','canonical','account'),('fictional-owner','other','account'),('foreign','canonical','foreign-account');
INSERT INTO phone_conversation_aliases VALUES ('fictional-owner','alias','canonical'),('foreign','alias','other');
INSERT INTO drafts VALUES ('fictional-owner','draft','canonical','fictional body','delivery_unknown',NULL,'["direct"]'),
 ('fictional-owner','wrong-chat','other','unrelated','approved','unrelated-receipt','[]'),
 ('foreign','missing','canonical','foreign body','approved','foreign-receipt','[]');
INSERT INTO vk_web_files(user_id,draft_id,upload_id) VALUES ('fictional-owner','draft','vk'),('foreign','draft','unrelated');
INSERT INTO max_web_files(user_id,draft_id,upload_id) VALUES ('fictional-owner','draft','max');
INSERT INTO drafts VALUES ('fictional-owner','draft_web_fd5c7a7a152fca8e2e6f388bc8856ff7c016d0f6824fe16d58c1954a12b39090','canonical','fictional sent','approved','fixture-receipt','[]');
