-- Fictional exact task scope plus mismatched/foreign decoys. No operations.
PRAGMA query_only=OFF;
INSERT INTO messages(user_id,source,message_id,conversation_id,body,received_at,direction,provider_reply_to)
 VALUES ('a','telegram','scoped-reply','saved','fixture scoped reply',25,'incoming','native-2');
INSERT INTO task_mandates VALUES
 ('a','good','task-a','actor-a','telegram:10','telegram',2),
 ('a','wrong-account','decoy-task','decoy-actor','telegram:999','telegram',2),
 ('b','foreign','foreign-task','foreign-actor','telegram:11','telegram',2),
 ('a','wrong-hash','decoy-hash-task','decoy-actor','telegram:11','telegram',2);
INSERT INTO task_mandate_operations VALUES
 ('a','good','op-a',2,'op-hash-a'),
 ('a','wrong-account','op-b',2,'op-hash-b'),
 ('b','foreign','op-c',2,'op-hash-c'),
 ('a','wrong-hash','op-d',2,'op-hash-d');
INSERT INTO task_contact_qualifications VALUES
 ('a','q-a','proj-a','contact-a','ns-a','rec-a','bind-a','telegram:10','telegram','saved'),
 ('a','q-b','proj-b','contact-b','ns-b','rec-b','bind-b','telegram:999','telegram','t-new'),
 ('b','q-c','proj-c','contact-c','ns-c','rec-c','bind-c','telegram:11','telegram','t-new'),
 ('a','q-d','proj-d','contact-d','ns-d','rec-d','bind-d','telegram:11','telegram','t-new');
INSERT INTO drafts VALUES ('a','d-a','saved'),('a','d-b','t-new'),('b','d-c','t-new'),('a','d-d','t-new');
INSERT INTO task_mandate_draft_claims VALUES
 ('a','good','op-a','q-a','d-a','op-hash-a','bind-a'),
 ('a','wrong-account','op-b','q-b','d-b','op-hash-b','bind-b'),
 ('b','foreign','op-c','q-c','d-c','op-hash-c','bind-c'),
 ('a','wrong-hash','op-d','q-d','d-d','wrong-operation-hash','bind-d');
PRAGMA query_only=ON;
