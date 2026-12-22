-- Staff sign-in: who may come in, how they prove it, what they may do, and at which clubs.

-- Wherever clubs are named, nothing means every club, those opened later included.
CREATE FUNCTION platform.clubs_exist() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.clubs IS NOT NULL AND (cardinality(NEW.clubs) = 0
    OR EXISTS (SELECT 1 FROM unnest(NEW.clubs) c WHERE NOT EXISTS (SELECT 1 FROM platform.club WHERE id = c))) THEN
    RAISE EXCEPTION 'name at least one club, and only clubs that exist' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END $$;

-- ------------------------------------------------------------------- roles

CREATE TABLE platform.role (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  name         text NOT NULL CHECK (name <> ''),
  about        text NOT NULL DEFAULT '',
  -- can do everything, whatever a later release adds
  everything   boolean NOT NULL DEFAULT false,
  permissions  text[] NOT NULL,
  version      int NOT NULL DEFAULT 1,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX role_name ON platform.role (lower(name));

INSERT INTO platform.role (name, about, everything, permissions) VALUES
  ('Administrator', 'Runs Harbor: staff, sign-in, keys, updates and everything else.', true, '{}'),
  ('Club manager', 'Runs a club day to day, its staff included.', false,
   '{people.read,people.write,memberships.read,memberships.write,billing.read,billing.write,billing.refund,schedule.read,schedule.write,bookings.write,desk.use,access.manage,documents.read,documents.write,messages.send,content.read,audit.read,staff.manage}'),
  ('Front desk', 'Greets members, checks them in, books and sells.', false,
   '{people.read,people.write,memberships.read,billing.read,schedule.read,bookings.write,desk.use,documents.read,documents.write,content.read}'),
  ('Member services', 'Looks after memberships, from joining to leaving.', false,
   '{people.read,people.write,memberships.read,memberships.write,billing.read,billing.write,schedule.read,bookings.write,documents.read,documents.write,messages.send,content.read}'),
  ('Finance', 'Follows the money: invoices, payments, refunds and unpaid balances.', false,
   '{people.read,memberships.read,billing.read,billing.write,billing.refund,documents.read,content.read,audit.read}'),
  ('Schedule manager', 'Builds the timetable and looks after bookings.', false,
   '{people.read,schedule.read,schedule.write,bookings.write,content.read,messages.send}'),
  ('Coach', 'Sees the classes they teach and who is booked, checks people in and takes cover.', false, '{schedule.own}'),
  ('Content editor', 'Writes plans, prices, policies and pages, for someone else to approve.', false, '{content.read,content.write}'),
  ('Content approver', 'Approves and publishes what editors write.', false, '{content.read,content.publish}'),
  ('Read only', 'Sees members, memberships, balances and the timetable, and changes nothing.', false,
   '{people.read,memberships.read,billing.read,schedule.read,documents.read,content.read}');

CREATE TABLE platform.role_grant (
  id             uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  staff_user_id  uuid NOT NULL REFERENCES platform.staff_user (id),
  role_id        uuid NOT NULL REFERENCES platform.role (id),
  clubs          uuid[],
  created_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (staff_user_id, role_id)
);
CREATE TRIGGER role_grant_clubs BEFORE INSERT OR UPDATE ON platform.role_grant FOR EACH ROW EXECUTE FUNCTION platform.clubs_exist();

-- Until this change, everyone who could sign in could do everything.
INSERT INTO platform.role_grant (staff_user_id, role_id)
  SELECT u.id, r.id FROM platform.staff_user u, platform.role r WHERE r.everything AND u.disabled_at IS NULL;

-- Someone who can do everything, everywhere, by their own name and not through a group.
CREATE VIEW platform.administrator AS
  SELECT DISTINCT u.id FROM platform.staff_user u JOIN platform.role_grant g ON g.staff_user_id = u.id JOIN platform.role r ON r.id = g.role_id
  WHERE r.everything AND g.clubs IS NULL AND u.disabled_at IS NULL;

CREATE FUNCTION platform.keep_an_administrator() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- One at a time, so two administrators cannot remove each other at the same moment.
  PERFORM pg_advisory_xact_lock(4611001);
  IF NOT EXISTS (SELECT 1 FROM platform.administrator) THEN
    RAISE EXCEPTION 'the last administrator cannot be removed' USING ERRCODE = 'HB001';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER role_grant_administrator AFTER UPDATE OR DELETE ON platform.role_grant
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.keep_an_administrator();
CREATE CONSTRAINT TRIGGER staff_user_administrator AFTER UPDATE OF disabled_at ON platform.staff_user
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.disabled_at IS NOT NULL) EXECUTE FUNCTION platform.keep_an_administrator();
CREATE CONSTRAINT TRIGGER role_administrator AFTER UPDATE OR DELETE ON platform.role
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (OLD.everything) EXECUTE FUNCTION platform.keep_an_administrator();

-- ----------------------------------------------------------------- sign-in

-- One row: how long a sign-in lasts.
CREATE TABLE platform.sign_in_setting (
  one             boolean PRIMARY KEY DEFAULT true CHECK (one),
  idle_minutes    int NOT NULL DEFAULT 30 CHECK (idle_minutes BETWEEN 5 AND 240),
  session_hours   int NOT NULL DEFAULT 12 CHECK (session_hours BETWEEN 1 AND 12),
  -- when the person named at install came in. It works once
  first_admin_at  timestamptz,
  version         int NOT NULL DEFAULT 1
);
INSERT INTO platform.sign_in_setting DEFAULT VALUES;

-- A company directory staff sign in with. Its secret is never here.
CREATE TABLE platform.sign_in_provider (
  id                   uuid PRIMARY KEY,
  kind                 text NOT NULL CHECK (kind IN ('microsoft', 'okta', 'google', 'openid')),
  name                 text NOT NULL CHECK (name <> ''),
  issuer               text NOT NULL,
  client_id            text NOT NULL,
  -- where people come back to: this install's own address
  address              text NOT NULL,
  -- the email domains people may have
  domains              text[] NOT NULL CHECK (cardinality(domains) > 0),
  groups_claim         text,
  -- proof of a second step that must be in what the provider sends
  proof_claim          text CHECK (proof_claim IN ('amr', 'acr')),
  proof_values         text[] NOT NULL DEFAULT '{}',
  authorize_url        text,
  scopes               text NOT NULL DEFAULT 'openid',
  -- the question last sent out about it, until its answer is read
  asked                uuid,
  problem              text,
  checked_at           timestamptz,
  tried_at             timestamptz,
  trial                jsonb,
  on_at                timestamptz,
  removed_at           timestamptz,
  version              int NOT NULL DEFAULT 1,
  created_at           timestamptz NOT NULL DEFAULT now(),
  updated_at           timestamptz NOT NULL DEFAULT now(),
  -- nobody meets a provider that has not signed someone in first
  CHECK (on_at IS NULL OR (checked_at IS NOT NULL AND tried_at IS NOT NULL AND removed_at IS NULL)),
  CHECK ((proof_claim IS NULL) = (cardinality(proof_values) = 0))
);
CREATE UNIQUE INDEX sign_in_provider_issuer ON platform.sign_in_provider (issuer, client_id) WHERE removed_at IS NULL;

-- What being in a directory group gives.
CREATE TABLE platform.group_rule (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id  uuid NOT NULL REFERENCES platform.sign_in_provider (id),
  group_value  text NOT NULL CHECK (group_value <> ''),
  -- what people call it, when the directory sends only an id
  label        text NOT NULL DEFAULT '',
  role_id      uuid NOT NULL REFERENCES platform.role (id),
  clubs        uuid[],
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider_id, group_value, role_id)
);
CREATE TRIGGER group_rule_clubs BEFORE INSERT OR UPDATE ON platform.group_rule FOR EACH ROW EXECUTE FUNCTION platform.clubs_exist();

-- The one way somebody was asked to come in the first time: 'password', or a provider's id. Cleared when they do.
ALTER TABLE platform.staff_user ADD COLUMN invited_to text;
UPDATE platform.staff_user SET invited_to = 'password';
-- a question about their password account, until its answer is read
ALTER TABLE platform.staff_user ADD COLUMN asked uuid;
ALTER TABLE platform.staff_user ADD COLUMN problem text;

-- Who someone is to a directory. The issuer and its own id for them say who it is, and never the email.
CREATE TABLE platform.staff_identity (
  id               uuid PRIMARY KEY,
  staff_user_id    uuid NOT NULL REFERENCES platform.staff_user (id),
  -- nothing for the password accounts of this install
  provider_id      uuid REFERENCES platform.sign_in_provider (id),
  issuer           text NOT NULL,
  subject          text NOT NULL,
  email            text NOT NULL,
  groups           text[] NOT NULL DEFAULT '{}',
  -- the pass for asking the directory again, sealed so that this database cannot open it
  sealed           text,
  checked_at       timestamptz NOT NULL DEFAULT now(),
  asked            uuid,
  asked_at         timestamptz,
  last_sign_in_at  timestamptz NOT NULL DEFAULT now(),
  created_at       timestamptz NOT NULL DEFAULT now(),
  UNIQUE (issuer, subject)
);
CREATE INDEX staff_identity_staff ON platform.staff_identity (staff_user_id);

-- One trip to a sign-in page and back.
CREATE TABLE platform.sign_in_attempt (
  id            uuid PRIMARY KEY,
  state_hash    text NOT NULL UNIQUE,
  -- the browser that began it, and the only one that can finish it
  browser_hash  text NOT NULL,
  provider_id   uuid REFERENCES platform.sign_in_provider (id),
  purpose       text NOT NULL CHECK (purpose IN ('sign_in', 'again', 'try', 'link')),
  session_id    uuid,
  address       text NOT NULL,
  nonce         text NOT NULL,
  verifier      text NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  expires_at    timestamptz NOT NULL,
  returned_at   timestamptz,
  finished_at   timestamptz
);

ALTER TABLE platform.staff_session ADD COLUMN id uuid NOT NULL DEFAULT gen_random_uuid() UNIQUE;
ALTER TABLE platform.staff_session ADD COLUMN identity_id uuid REFERENCES platform.staff_identity (id);
ALTER TABLE platform.staff_session ADD COLUMN device text NOT NULL DEFAULT '';
ALTER TABLE platform.staff_session ADD COLUMN last_seen_at timestamptz NOT NULL DEFAULT now();
-- when the person last proved who they are
ALTER TABLE platform.staff_session ADD COLUMN proved_at timestamptz NOT NULL DEFAULT now();
ALTER TABLE platform.staff_session ADD COLUMN locked_at timestamptz;
CREATE INDEX staff_session_staff ON platform.staff_session (staff_user_id) WHERE ended_at IS NULL;

-- -------------------------------------------------------------------- keys

ALTER TABLE platform.api_key ADD COLUMN clubs uuid[];
ALTER TABLE platform.api_key ADD COLUMN made_by jsonb;
ALTER TABLE platform.api_key ADD COLUMN last_used_at timestamptz;
CREATE TRIGGER api_key_clubs BEFORE INSERT OR UPDATE OF clubs ON platform.api_key FOR EACH ROW EXECUTE FUNCTION platform.clubs_exist();

-- ------------------------------------------------------------------- reach

-- Whether a person has anything to do with these clubs. Null is every club, and then everyone does.
CREATE FUNCTION people.at_clubs(who uuid, clubs uuid[]) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT clubs IS NULL
    OR EXISTS (SELECT 1 FROM people.person WHERE id = who AND home_club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM billing.account WHERE person_id = who AND club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         WHERE mp.person_id = who AND m.club_id = ANY(clubs))
$$;
