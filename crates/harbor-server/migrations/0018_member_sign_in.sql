-- How members prove who they are, and what their tokens are tied to.

CREATE TABLE members.setting (
  only_one    boolean PRIMARY KEY DEFAULT true CHECK (only_one),
  -- Harbor's own address, such as https://harbor.example.com. Proofs, passkeys and links are made for it,
  -- so it is saved here and never read from a request.
  address     text CHECK (address ~ '^https?://[^/]+$'),
  passkeys    boolean NOT NULL DEFAULT true,
  -- off, enough by itself, or followed by a code
  password    text NOT NULL DEFAULT 'off' CHECK (password IN ('off', 'alone', 'with_code')),
  -- whether a password may be shown once to the system the club comes from
  old_password boolean NOT NULL DEFAULT false,
  -- signs the values that go into proofs and says nothing else
  proof_key   text NOT NULL,
  version     int NOT NULL DEFAULT 1,
  updated_at  timestamptz NOT NULL DEFAULT now()
);
INSERT INTO members.setting (proof_key) VALUES (replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', ''));

ALTER TABLE members.app
  -- another company that runs it, which members are told by name
  ADD COLUMN run_by text CHECK (run_by <> ''),
  -- whether its tokens have to be tied to a key
  ADD COLUMN needs_key boolean NOT NULL DEFAULT false,
  -- only for an app with a server of its own. The one before works for a day, so it can be changed without a gap
  ADD COLUMN secret_hash text,
  ADD COLUMN old_secret_hash text,
  ADD COLUMN old_secret_until timestamptz;

ALTER TABLE members.attempt
  -- without an app it leads to Harbor's own page about signing in
  ALTER COLUMN app_id DROP NOT NULL,
  -- the key the app said it would use, so a code that is caught cannot be tied to another one
  ADD COLUMN key_print text,
  -- who it is, once that is proven, and how they proved it
  ADD COLUMN person_id uuid REFERENCES people.person (id),
  ADD COLUMN ways text[] NOT NULL DEFAULT '{}',
  -- whose password was right, when a code has to follow
  ADD COLUMN password_of uuid REFERENCES people.person (id),
  -- a provider's account that nobody has yet. Whoever proves an email in this attempt gets it
  ADD COLUMN found jsonb,
  -- what the browser was asked to sign with a passkey
  ADD COLUMN asked jsonb,
  ADD COLUMN offered boolean NOT NULL DEFAULT false;

ALTER TABLE members.session
  ADD COLUMN key_print text,
  -- the key itself, as the 65 bytes of its point. It never changes for a sign-in
  ADD COLUMN key_point bytea CHECK (octet_length(key_point) = 65),
  ADD COLUMN proved_at timestamptz NOT NULL DEFAULT now(),
  ADD COLUMN ways text[] NOT NULL DEFAULT '{email}',
  -- when the newest refresh token runs out
  ADD COLUMN idle_until timestamptz,
  ADD CHECK ((key_print IS NULL) = (key_point IS NULL) OR code_used_at IS NULL);
UPDATE members.session s SET idle_until = (SELECT max(t.expires_at) FROM members.token t WHERE t.session_id = s.id AND t.kind = 'refresh');
ALTER TABLE members.session DROP CONSTRAINT session_ended_why_check, ADD CONSTRAINT session_ended_why_check
  CHECK (ended_why IN ('signed_out', 'reused', 'app_ended', 'by_member', 'by_staff', 'email_ended', 'email_objected', 'person_closed', 'person_merged', 'not_adult', 'right_ended'));

-- The token that took the place of this one. A used token without it was given up.
ALTER TABLE members.token ADD COLUMN replaced_by text;

-- Proofs seen in the last minutes, so that none works twice.
CREATE UNLOGGED TABLE members.proof_used (
  hash        text PRIMARY KEY,
  expires_at  timestamptz NOT NULL
);
CREATE INDEX proof_used_expires ON members.proof_used (expires_at);

-- Another email for somebody who had one. That is how an account is taken over at a desk, so the
-- email before it is told, and can object.
CREATE TABLE members.email_change (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  person_id    uuid NOT NULL REFERENCES people.person (id),
  email        text NOT NULL,
  -- those that are told
  before       text[] NOT NULL CHECK (cardinality(before) > 0),
  made_at      timestamptz NOT NULL DEFAULT now(),
  told_at      timestamptz,
  object_hash  text UNIQUE,
  -- when somebody signed in with the new one
  proved_at    timestamptz,
  objected_at  timestamptz,
  settled_at   timestamptz,
  settled_by   jsonb,
  CHECK ((settled_at IS NULL) = (settled_by IS NULL))
);
CREATE INDEX email_change_person ON members.email_change (person_id, made_at);
CREATE INDEX email_change_untold ON members.email_change (made_at) WHERE told_at IS NULL;

CREATE FUNCTION members.email_changes() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  known text[];
BEGIN
  IF TG_OP = 'UPDATE' THEN
    -- Making two records one moves an email that was known already.
    IF NEW.person_id <> OLD.person_id OR lower(NEW.value) = lower(OLD.value) THEN RETURN NULL; END IF;
  END IF;
  -- The ones that worked until now, or else the last that did. What came in together with this one is not older.
  SELECT array_agg(DISTINCT lower(c.value)) INTO known FROM people.person_contact c
    WHERE c.person_id = NEW.person_id AND c.kind = 'email' AND c.id <> NEW.id AND c.created_at < now() AND (c.ended_at IS NULL OR c.ended_at >= now());
  IF TG_OP = 'UPDATE' AND OLD.created_at < now() THEN
    known := known || lower(OLD.value);
  END IF;
  IF known IS NULL THEN
    SELECT ARRAY[lower(c.value)] INTO known FROM people.person_contact c
      WHERE c.person_id = NEW.person_id AND c.kind = 'email' AND c.id <> NEW.id AND c.created_at < now() ORDER BY c.ended_at DESC LIMIT 1;
  END IF;
  known := array_remove(known, lower(NEW.value));
  IF cardinality(known) > 0 THEN
    INSERT INTO members.email_change (person_id, email, before) VALUES (NEW.person_id, lower(NEW.value), known);
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER email_added AFTER INSERT ON people.person_contact
  FOR EACH ROW WHEN (NEW.kind = 'email' AND NEW.ended_at IS NULL) EXECUTE FUNCTION members.email_changes();
CREATE TRIGGER email_changed AFTER UPDATE ON people.person_contact
  FOR EACH ROW WHEN (NEW.kind = 'email' AND NEW.ended_at IS NULL AND OLD.kind = 'email') EXECUTE FUNCTION members.email_changes();

-- What a member can sign in with besides a code. Each stands on the email it was made with, and goes with it.

-- What a passkey knows somebody by. It says nothing about them.
CREATE TABLE members.handle (
  person_id   uuid PRIMARY KEY REFERENCES people.person (id),
  handle      uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
  -- when a passkey was last offered to them
  offered_at  timestamptz
);

CREATE TABLE members.passkey (
  id             uuid PRIMARY KEY,
  person_id      uuid NOT NULL REFERENCES people.person (id),
  email          text NOT NULL,
  credential_id  text NOT NULL UNIQUE,
  -- the public key and its counter
  passkey        jsonb NOT NULL,
  device         text NOT NULL DEFAULT '',
  created_at     timestamptz NOT NULL DEFAULT now(),
  last_used_at   timestamptz
);
CREATE INDEX passkey_person ON members.passkey (person_id);

CREATE TABLE members.password (
  person_id   uuid PRIMARY KEY REFERENCES people.person (id),
  email       text NOT NULL,
  hash        text NOT NULL CHECK (hash LIKE '$argon2id$%'),
  changed_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX password_email ON members.password (email);

-- How often the system the club comes from was asked about somebody, and whether it said yes.
CREATE TABLE members.old_password (
  person_id   uuid PRIMARY KEY REFERENCES people.person (id),
  tries       int NOT NULL DEFAULT 1,
  worked_at   timestamptz
);

-- Another company's sign-in that members may use. Its secret is kept by the directory function.
CREATE TABLE members.provider (
  id             uuid PRIMARY KEY,
  name           text NOT NULL CHECK (name <> ''),
  issuer         text NOT NULL,
  client_id      text NOT NULL,
  -- the question that is out, and what came of it
  asked          uuid,
  problem        text,
  authorize_url  text,
  removed_at     timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE members.trip (
  id            uuid PRIMARY KEY,
  attempt_id    uuid NOT NULL REFERENCES members.attempt (id) ON DELETE CASCADE,
  provider_id   uuid NOT NULL REFERENCES members.provider (id),
  state_hash    text NOT NULL UNIQUE,
  browser_hash  text NOT NULL,
  nonce         text NOT NULL,
  verifier      text NOT NULL,
  back_to       text NOT NULL,
  returned_at   timestamptz,
  finished_at   timestamptz,
  expires_at    timestamptz NOT NULL
);
CREATE INDEX trip_attempt ON members.trip (attempt_id);

-- A club's own sign-in, whose signed tokens one of its servers may turn into a sign-in here.
CREATE TABLE members.own_sign_in (
  app_id    uuid PRIMARY KEY REFERENCES members.app (id),
  issuer    text NOT NULL,
  audience  text NOT NULL,
  -- public keys only
  keys      jsonb NOT NULL
);

-- An account somewhere else that is this person: at a provider, or in a club's own sign-in.
CREATE TABLE members.identity (
  id           uuid PRIMARY KEY,
  person_id    uuid NOT NULL REFERENCES people.person (id),
  email        text NOT NULL,
  provider_id  uuid REFERENCES members.provider (id),
  app_id       uuid REFERENCES members.app (id),
  issuer       text NOT NULL,
  subject      text NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(provider_id, app_id) = 1),
  UNIQUE NULLS NOT DISTINCT (provider_id, app_id, issuer, subject)
);
CREATE INDEX identity_person ON members.identity (person_id);

-- What a member let another company's app do.
CREATE TABLE members.consent (
  person_id  uuid NOT NULL REFERENCES people.person (id),
  app_id     uuid NOT NULL REFERENCES members.app (id),
  scopes     text[] NOT NULL,
  agreed_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (person_id, app_id)
);

-- Somebody on Harbor's own page about signing in. It is short, since that page can let others in.
CREATE TABLE members.visit (
  id          uuid PRIMARY KEY,
  token_hash  text NOT NULL UNIQUE,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  email       text NOT NULL,
  -- whether the way they came in is good enough to change the others
  strong      boolean NOT NULL,
  asked       jsonb,
  expires_at  timestamptz NOT NULL
);

-- Everything that lets somebody back in without a code.
CREATE FUNCTION members.forget_ways(who uuid, only_email text) RETURNS void LANGUAGE sql VOLATILE AS $$
  DELETE FROM members.passkey WHERE person_id = who AND email = coalesce(only_email, email);
  DELETE FROM members.password WHERE person_id = who AND email = coalesce(only_email, email);
  DELETE FROM members.identity WHERE person_id = who AND email = coalesce(only_email, email);
  DELETE FROM members.visit WHERE person_id = who AND email = coalesce(only_email, email);
$$;

CREATE OR REPLACE FUNCTION members.end_sessions(who uuid, why text) RETURNS bigint LANGUAGE plpgsql VOLATILE AS $$
DECLARE
  n bigint;
BEGIN
  UPDATE members.session SET ended_at = now(), ended_why = why WHERE person_id = who AND ended_at IS NULL;
  GET DIAGNOSTICS n = ROW_COUNT;
  DELETE FROM members.visit WHERE person_id = who;
  -- What was set up by whoever should not have been in goes too.
  IF why IN ('email_objected', 'person_closed', 'person_merged', 'not_adult') THEN
    PERFORM members.forget_ways(who, NULL);
  END IF;
  RETURN n;
END $$;

CREATE OR REPLACE FUNCTION members.email_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = OLD.person_id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = lower(OLD.value)) THEN
    RETURN NULL;
  END IF;
  UPDATE members.session SET ended_at = now(), ended_why = 'email_ended' WHERE person_id = OLD.person_id AND ended_at IS NULL AND email = lower(OLD.value);
  PERFORM members.forget_ways(OLD.person_id, lower(OLD.value));
  RETURN NULL;
END $$;

-- A right over a child is looked at in every request, so losing one ends nothing else. The adult may have another child.
DROP TRIGGER right_ends ON people.relationship;
DROP FUNCTION members.right_ends();

-- Whether these ways of proving who somebody is are enough for money. A code to a mailbox that other adults read
-- is not, once there is something better. Nor is a password from another system.
CREATE FUNCTION members.strong(who uuid, with_email text, ways text[]) RETURNS boolean LANGUAGE sql STABLE
  RETURN ways && ARRAY['passkey', 'password', 'provider', 'own'] OR ('email' = ANY(ways) AND NOT (
    EXISTS (SELECT 1 FROM people.person_contact c JOIN people.person p ON p.id = c.person_id
      WHERE c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = with_email AND c.person_id <> who AND people.is_adult(p))
    AND (EXISTS (SELECT 1 FROM members.passkey k WHERE k.person_id = who) OR EXISTS (SELECT 1 FROM members.password w WHERE w.person_id = who))));

-- Nobody signs in as somebody whose old email objected, until staff have settled it.
CREATE OR REPLACE FUNCTION people.kept_out(who uuid) RETURNS boolean LANGUAGE sql STABLE
  RETURN EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = who AND 'sign_in' = ANY(b.scope) AND b.lifted_at IS NULL
    AND (now() AT TIME ZONE people.last_zone())::date BETWEEN b.starts_on AND coalesce(b.ends_on, 'infinity'))
  OR EXISTS (SELECT 1 FROM members.email_change c WHERE c.person_id = who AND c.objected_at IS NOT NULL AND c.settled_at IS NULL);

-- Sign-ins that work now, for whatever else stands on one. A row goes in the same transaction as what it stood on.
CREATE VIEW members.live_sign_in AS
  SELECT s.id AS session_id, s.person_id, s.app_id, s.key_point, least(s.expires_at, s.idle_until) AS live_until
  FROM members.session s JOIN members.app a ON a.id = s.app_id JOIN people.person p ON p.id = s.person_id
  WHERE s.ended_at IS NULL AND s.code_used_at IS NOT NULL AND least(s.expires_at, s.idle_until) > now() AND a.ended_at IS NULL AND people.may_sign_in(p);
