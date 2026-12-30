CREATE TRIGGER fixture_deferred_commit_failure AFTER UPDATE OF body ON drafts
WHEN NEW.user_id='owner-a' AND NEW.id='fixture-draft'
BEGIN
    INSERT INTO fixture_child VALUES (999);
END;
