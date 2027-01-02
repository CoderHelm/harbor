-- When the invitation to a password account was last sent. The first password in it works for seven days.
-- Nothing is filled in for invitations from before, because nobody wrote their day down.
ALTER TABLE platform.staff_user ADD COLUMN invitation_asked uuid;
ALTER TABLE platform.staff_user ADD COLUMN invitation_sent_at timestamptz;
ALTER TABLE platform.staff_user ADD COLUMN invitation_after timestamptz;
ALTER TABLE platform.staff_user ADD COLUMN invitation_tries timestamptz[] NOT NULL DEFAULT '{}';
COMMENT ON COLUMN platform.staff_user.invitation_asked IS 'the question to the directory that sends the invitation. While it is also in asked, the answer has not been read';
COMMENT ON COLUMN platform.staff_user.invitation_sent_at IS 'empty when none went out, and when it is from before this was kept';
COMMENT ON COLUMN platform.staff_user.invitation_after IS 'when AWS sends email again, after it sent no more that day';
COMMENT ON COLUMN platform.staff_user.invitation_tries IS 'when somebody sent it again within the last hour';
