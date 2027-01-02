CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE draft_context_snapshots(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,
 conversation_id TEXT NOT NULL,context_json TEXT NOT NULL,PRIMARY KEY(user_id,draft_id));
INSERT INTO drafts VALUES ('owner-a','same','chat-a'),('owner-b','same','chat-b'),
 ('owner-a','second','chat-a');
INSERT INTO draft_context_snapshots VALUES ('owner-b','same','chat-b','{"body":"fictional foreign"}');
