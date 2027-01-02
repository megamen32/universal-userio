CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,account_ref TEXT NOT NULL,PRIMARY KEY(user_id,id));
CREATE TABLE contact_address_aliases(user_id TEXT NOT NULL,address TEXT NOT NULL,conversation_id TEXT NOT NULL,PRIMARY KEY(user_id,address));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));
INSERT INTO conversations VALUES
 ('owner-a','contact','gmail','gmail:default'),
 ('owner-a','other-contact','gmail:work','gmail:work'),
 ('owner-a','non-mail','local','local:default'),
 ('owner-b','contact','gmail','gmail:default'),
 ('owner-b','foreign-only','gmail','gmail:default');
INSERT INTO contact_address_aliases VALUES
 ('owner-b','ｓtrasse@example.test','foreign-only');
