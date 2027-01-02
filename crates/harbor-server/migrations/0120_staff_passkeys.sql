-- Some directories cannot say when somebody last showed who they are. For the most serious actions their people use a
-- passkey of Harbor's own.
CREATE TABLE platform.staff_passkey (
  id            uuid PRIMARY KEY,
  staff_user_id uuid NOT NULL REFERENCES platform.staff_user (id) ON DELETE CASCADE,
  credential_id text NOT NULL UNIQUE,
  passkey       jsonb NOT NULL,
  -- where Harbor was open when it was made. A browser offers it nowhere else
  address       text NOT NULL,
  device        text NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  -- a day later when it was added without showing who it is, unless another administrator allows it before
  counts_from   timestamptz NOT NULL,
  allowed_by    jsonb,
  last_used_at  timestamptz
);
CREATE INDEX staff_passkey_staff ON platform.staff_passkey (staff_user_id);
CREATE INDEX staff_passkey_waiting ON platform.staff_passkey (counts_from);

-- Null when the way they came in did not say when they showed who they are. Nobody may be taken to have done so by leaving this out.
ALTER TABLE platform.staff_session ALTER COLUMN proved_at DROP NOT NULL, ALTER COLUMN proved_at DROP DEFAULT;
-- What a browser was asked for a passkey, until it answers.
ALTER TABLE platform.staff_session ADD COLUMN passkey_question jsonb;
-- Whether the directory said when this person signed in, the last time. Null until it is known.
ALTER TABLE platform.staff_identity ADD COLUMN says_when boolean;
