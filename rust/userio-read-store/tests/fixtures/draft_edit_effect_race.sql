CREATE TRIGGER fixture_status_race BEFORE UPDATE OF body ON drafts
WHEN NEW.user_id='owner-a' AND NEW.id='fixture-draft'
BEGIN
    UPDATE drafts SET status='sending' WHERE user_id=NEW.user_id AND id=NEW.id;
    SELECT RAISE(IGNORE);
END;
