-- Fictional owner and foreign-owner policy metadata only.
INSERT INTO conversations VALUES
 ('fixture-owner','c1','telegram','toy-a','toy-peer-1','Toy alpha','direct',10),
 ('fixture-owner','c2','telegram','toy-a','toy-peer-2','Toy beta','group',20),
 ('fixture-owner','c3','sms','toy-b','toy-peer-3','Toy alpha','direct',20),
 ('fixture-owner','c4','sms','toy-b','toy-peer-4','Toy gamma','unknown',5),
 ('fixture-owner','old-alias','telegram','toy-a','toy-old','Toy old','direct',99),
 ('foreign-owner','c2','telegram','toy-a','toy-peer-2','Foreign toy','group',1000);
INSERT INTO phone_conversation_aliases VALUES ('fixture-owner','old-alias','c1');
INSERT INTO workspace_chat_rules VALUES
 ('fixture-owner','c2','allow','toy allow'),
 ('fixture-owner','c3','allow',''),
 ('foreign-owner','c2','ignore','foreign rule');
INSERT INTO workspace_exclusions VALUES ('fixture-owner','c3','toy exclusion');
INSERT INTO workspace_policy_defaults VALUES ('fixture-owner','direct',0),('foreign-owner','direct',1);
INSERT INTO user_preferences VALUES
 ('fixture-owner','workspace_policy_revision','7',0),
 ('fixture-owner','ai_disabled_account:toy-b','1',0),
 ('foreign-owner','workspace_policy_revision','999',0);
