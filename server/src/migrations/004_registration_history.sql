-- Historical registrations belong to the immutable account ID.
ALTER TABLE invitation_registrations
    DROP CONSTRAINT IF EXISTS invitation_registrations_username_key;
CREATE INDEX IF NOT EXISTS invitation_registrations_username
    ON invitation_registrations(username);
