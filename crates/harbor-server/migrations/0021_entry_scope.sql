-- An app may ask a member for their entry code, which opens doors.
ALTER TABLE members.app DROP CONSTRAINT app_scopes_check;
ALTER TABLE members.app ADD CONSTRAINT app_scopes_check
  CHECK (scopes <@ ARRAY['profile', 'bookings', 'membership', 'documents', 'billing', 'entry']);
