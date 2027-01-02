-- What a club of many thousands needs to find somebody.

-- The number the club gives a member of staff, where it gives one.
ALTER TABLE platform.staff_user ADD COLUMN number text CHECK (number <> '');
CREATE UNIQUE INDEX staff_user_number ON platform.staff_user (lower(number));

-- Whether the last sign in showed a second step. Nothing when the directory did not say.
ALTER TABLE platform.staff_identity ADD COLUMN two_step boolean;
UPDATE platform.staff_identity i SET two_step = true
  WHERE provider_id IS NULL OR EXISTS (SELECT 1 FROM platform.sign_in_provider p WHERE p.id = i.provider_id AND p.proof_claim IS NOT NULL);

CREATE INDEX role_grant_role ON platform.role_grant (role_id);
CREATE INDEX instructor_club_club ON bookings.instructor_club (club_id) WHERE live;
CREATE INDEX staff_session_seen ON platform.staff_session (staff_user_id, last_seen_at DESC);

-- Every role a member of staff holds: given by name, or by a directory group through one of their ways in.
CREATE VIEW platform.staff_role AS
  SELECT g.staff_user_id, NULL::uuid AS identity_id, g.role_id, g.clubs FROM platform.role_grant g
  UNION ALL
  SELECT i.staff_user_id, i.id, g.role_id, g.clubs FROM platform.staff_identity i
  JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL
  JOIN platform.group_rule g ON g.provider_id = p.id AND g.group_value = ANY(i.groups);
