INSERT INTO conversations VALUES
    ('fixture-owner','fixture-chat','telegram','telegram:one','peer-one','Owner chat','direct',12),
    ('fixture-owner','old','phone','phone:one','legacy-peer','Old row','direct',11),
    ('fixture-owner','middle','phone','phone:one','legacy-peer','Middle row','direct',10),
    ('fixture-owner','blocked','matrix','matrix:two','peer-two','Blocked chat','group',9),
    ('fixture-owner','a/b','telegram','','slash-peer','Slash ID','direct',8),
    ('fixture-owner','a%2Fb','telegram','','percent-peer','Percent ID','direct',7),
    ('fixture-owner','analysis-policy','telegram','','overlap-peer','Overlap ID','direct',6),
    ('foreign-owner','fixture-chat','telegram','telegram:one','foreign-peer','Foreign chat','group',999),
    ('foreign-owner','foreign-only','telegram','telegram:foreign','foreign-peer','Foreign only','direct',998);
INSERT INTO phone_conversation_aliases VALUES
    ('fixture-owner','old','fixture-chat'),
    ('fixture-owner','middle','fixture-chat'),
    ('fixture-owner','chain','middle'),
    ('foreign-owner','foreign-alias','fixture-chat');
INSERT INTO workspace_chat_rules VALUES
    ('fixture-owner','blocked','allow','explicit rule'),
    ('foreign-owner','fixture-chat','ignore','foreign rule');
INSERT INTO workspace_exclusions VALUES
    ('fixture-owner','blocked','legacy exclusion');
INSERT INTO workspace_policy_defaults VALUES
    ('fixture-owner','group',1),
    ('foreign-owner','direct',0);
INSERT INTO user_preferences VALUES
    ('fixture-owner','workspace_policy_revision','7',0),
    ('fixture-owner','ai_disabled_account:matrix:two','1',0),
    ('foreign-owner','workspace_policy_revision','999',0);
