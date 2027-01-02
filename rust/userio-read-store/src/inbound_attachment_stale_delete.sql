DELETE FROM main.message_attachments WHERE user_id=?1 COLLATE BINARY AND source='max' COLLATE BINARY AND message_id=?2 COLLATE BINARY AND idx=?3
