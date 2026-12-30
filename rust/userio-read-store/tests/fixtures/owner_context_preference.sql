CREATE TABLE user_preferences (
    user_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,key)
);
INSERT INTO user_preferences VALUES
    ('fixture-a', 'context_message_count', '٢١', 0),
    ('fixture-a', 'context_token_budget', '8_000', 0),
    ('fixture-a', 'context_max_message_count', '1', 0),
    ('fixture-a', 'context_max_token_budget', '3', 0),
    ('fixture-a', 'summary_token_budget', '63', 0),
    ('fixture-a', 'summary_retention_days', '4000', 0),
    ('fixture-a', 'summary_cache_channels', '{"telegram":false,"gmail":true,"custom":true,"vk":1}', 0),
    ('fixture-a', 'summary_cache_conversation_kinds', '{"direct":false,"group":true,"other":null}', 0),
    ('fixture-b', 'context_message_count', '-5', 0),
    ('fixture-b', 'context_token_budget', '+ 5', 0),
    ('fixture-b', 'context_max_message_count', '9999999999999999999999999', 0),
    ('fixture-b', 'context_max_token_budget', '0', 0),
    ('fixture-b', 'summary_token_budget', ' +٤٠٩٧ ', 0),
    ('fixture-b', 'summary_retention_days', '-1', 0),
    ('fixture-b', 'summary_cache_channels', '[]', 0),
    ('fixture-b', 'summary_cache_conversation_kinds', 'not json', 0),
    ('fixture-legacy', 'summary_cache_channels', '{"telegram":false,"unused":NaN}', 0),
    ('fixture-a', 'unrelated', '{"fixture_marker":true}', 0);
INSERT INTO user_preferences VALUES
    ('fixture-wire', 'summary_cache_channels', '{"z":true,"gmail":true,"я":false,"telegram":false,"a":true}', 0),
    ('fixture-wire', 'summary_cache_conversation_kinds', '{"😀":true,"group":true,"escaped\u0020key":false,"direct":false}', 0),
    ('fixture-wire-duplicate', 'summary_cache_channels', '{"z":true,"\u007a":false}', 0);
