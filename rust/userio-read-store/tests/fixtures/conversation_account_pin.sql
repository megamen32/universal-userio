CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,PRIMARY KEY(user_id,id));
CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));
CREATE TABLE drafts(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,status TEXT NOT NULL);
INSERT INTO conversations VALUES
 ('owner-a','normal','telegram','account-old','peer'),
 ('owner-a','pending','telegram','account-old','peer'),
 ('owner-a','sending','telegram','account-old','peer'),
 ('owner-a','unknown','telegram','account-old','peer'),
 ('owner-a','approved','telegram','account-old','peer'),
 ('owner-a','locked-phone','phone','account-old','phone:v1:peer'),
 ('owner-a','other-phone','phone','account-old','other-peer'),
 ('owner-a','hop-two','telegram','account-second','peer'),
 ('owner-a','same-id','telegram','account-old','peer'),
 ('owner-b','normal','telegram','foreign-account','peer'),
 ('owner-b','foreign-only','telegram','foreign-account','peer'),
 ('owner-b','same-id','telegram','foreign-account','peer');
INSERT INTO phone_conversation_aliases VALUES
 ('owner-a','old','normal'),
 ('owner-a','normal','hop-two'),
 ('owner-a','missing-alias','absent'),
 ('owner-a','foreign-alias','foreign-only'),
 ('owner-b','old','foreign-only');
INSERT INTO drafts VALUES
 ('owner-a','pending','proposed'),
 ('owner-a','sending','sending'),
 ('owner-a','unknown','delivery_unknown'),
 ('owner-a','approved','approved'),
 ('owner-b','same-id','proposed');
