-- How members prove who they are, and what their tokens are tied to.

CREATE TABLE members.setting (
  only_one    boolean PRIMARY KEY DEFAULT true CHECK (only_one),
  -- whether members can sign in at all. Somebody at the club switches it on
  open        boolean NOT NULL DEFAULT false,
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
  CHECK (ended_why IN ('signed_out', 'reused', 'app_ended', 'by_member', 'by_staff', 'email_ended', 'email_objected', 'person_closed', 'person_merged', 'not_adult', 'right_ended',
    'code_failed', 'password_changed'));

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
  -- when somebody began to send it, how often that was tried, and when it had left
  taken_at     timestamptz,
  tries        int NOT NULL DEFAULT 0,
  told_at      timestamptz,
  object_hash  text UNIQUE,
  -- kept while there are tries left, so that a second one sends the same link
  object_token text,
  -- when somebody signed in with the new one
  proved_at    timestamptz,
  objected_at  timestamptz,
  settled_at   timestamptz,
  settled_by   jsonb,
  CHECK ((settled_at IS NULL) = (settled_by IS NULL))
);
CREATE INDEX email_change_person ON members.email_change (person_id, made_at);
CREATE INDEX email_change_untold ON members.email_change (made_at) WHERE told_at IS NULL;

-- Writes down that somebody has an email that the ones before it did not know of. An email that is itself in
-- doubt is not asked about the next one.
CREATE FUNCTION members.note_email(who uuid, new_one text, known text[]) RETURNS void LANGUAGE plpgsql VOLATILE AS $$
BEGIN
  IF lower(new_one) = ANY(known) THEN RETURN; END IF;
  known := ARRAY(SELECT DISTINCT k FROM unnest(known) k WHERE NOT EXISTS (
    SELECT 1 FROM members.email_change c WHERE c.person_id = who AND c.email = k AND c.objected_at IS NOT NULL AND c.settled_at IS NULL) ORDER BY k);
  IF cardinality(known) > 0 THEN
    INSERT INTO members.email_change (person_id, email, before) VALUES (who, lower(new_one), known);
  END IF;
END $$;

-- The emails somebody had until now, or else the last one that worked. What came in together is not older, and
-- one that an import brought and that waits for a person never worked.
CREATE FUNCTION members.emails_before(who uuid, leave_out uuid[], more text[]) RETURNS text[] LANGUAGE plpgsql STABLE AS $$
DECLARE
  known text[];
BEGIN
  SELECT coalesce(more, '{}') || coalesce(array_agg(lower(c.value)), '{}') INTO known FROM people.person_contact c
    WHERE c.person_id = who AND c.kind = 'email' AND c.id <> ALL(leave_out) AND c.created_at < now() AND (c.ended_at IS NULL OR c.ended_at >= now());
  IF cardinality(known) > 0 THEN RETURN known; END IF;
  RETURN ARRAY(SELECT lower(c.value) FROM people.person_contact c
    WHERE c.person_id = who AND c.kind = 'email' AND c.id <> ALL(leave_out) AND c.created_at < now() AND c.ended_at > c.created_at ORDER BY c.ended_at DESC LIMIT 1);
END $$;

CREATE FUNCTION members.email_added() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM members.note_email(NEW.person_id, NEW.value, members.emails_before(NEW.person_id, ARRAY[NEW.id], NULL));
  RETURN NULL;
END $$;
CREATE TRIGGER email_added AFTER INSERT ON people.person_contact
  FOR EACH ROW WHEN (NEW.kind = 'email' AND NEW.ended_at IS NULL) EXECUTE FUNCTION members.email_added();

-- Another value, another person, another kind, or one that was over: all of them give somebody an email they did
-- not have. Rows that change together are looked at together, so none passes as known because of another.
CREATE FUNCTION members.emails_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  r record;
  changed uuid[] := ARRAY(SELECT id FROM is_now);
BEGIN
  FOR r IN SELECT n.person_id, n.value FROM is_now n JOIN was w USING (id)
    WHERE n.kind = 'email' AND n.ended_at IS NULL
      AND NOT (w.kind = 'email' AND w.ended_at IS NULL AND w.person_id = n.person_id AND lower(w.value) = lower(n.value))
    ORDER BY n.id
  LOOP
    PERFORM members.note_email(r.person_id, r.value, members.emails_before(r.person_id, changed, ARRAY(
      SELECT lower(w.value) FROM was w WHERE w.person_id = r.person_id AND w.kind = 'email' AND w.created_at < now() AND (w.ended_at IS NULL OR w.ended_at >= now()))));
  END LOOP;
  RETURN NULL;
END $$;
CREATE TRIGGER emails_changed AFTER UPDATE ON people.person_contact
  REFERENCING OLD TABLE AS was NEW TABLE AS is_now FOR EACH STATEMENT EXECUTE FUNCTION members.emails_changed();

-- Whether somebody still has an email that nobody has signed in with since it came.
CREATE FUNCTION members.email_waits(who uuid) RETURNS boolean LANGUAGE sql STABLE
  RETURN EXISTS (SELECT 1 FROM members.email_change c JOIN people.person_contact k ON k.person_id = c.person_id AND lower(k.value) = c.email
    WHERE c.person_id = who AND c.proved_at IS NULL AND c.settled_at IS NULL AND k.kind = 'email' AND k.ended_at IS NULL);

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

-- When somebody was last signed out everywhere. A sign-in that was under way then is not finished.
CREATE TABLE members.signed_out (
  person_id  uuid PRIMARY KEY REFERENCES people.person (id),
  at         timestamptz NOT NULL
);

-- All sign-ins of somebody but the visit they are doing this from.
CREATE FUNCTION members.end_others(who uuid, why text, this_visit uuid) RETURNS bigint LANGUAGE plpgsql VOLATILE AS $$
DECLARE
  n bigint;
BEGIN
  IF who IS NULL THEN RETURN 0; END IF;
  UPDATE members.session SET ended_at = now(), ended_why = why WHERE person_id = who AND ended_at IS NULL;
  GET DIAGNOSTICS n = ROW_COUNT;
  DELETE FROM members.visit WHERE person_id = who AND id IS DISTINCT FROM this_visit;
  INSERT INTO members.signed_out (person_id, at) VALUES (who, clock_timestamp()) ON CONFLICT (person_id) DO UPDATE SET at = excluded.at;
  -- What was set up by whoever should not have been in goes too.
  IF why IN ('email_objected', 'person_closed', 'person_merged', 'not_adult') THEN
    PERFORM members.forget_ways(who, NULL);
  END IF;
  RETURN n;
END $$;

CREATE OR REPLACE FUNCTION members.end_sessions(who uuid, why text) RETURNS bigint LANGUAGE sql VOLATILE
  RETURN members.end_others(who, why, NULL);

CREATE OR REPLACE FUNCTION members.email_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = OLD.person_id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = lower(OLD.value)) THEN
    RETURN NULL;
  END IF;
  UPDATE members.session SET ended_at = now(), ended_why = 'email_ended' WHERE person_id = OLD.person_id AND ended_at IS NULL AND email = lower(OLD.value);
  PERFORM members.forget_ways(OLD.person_id, lower(OLD.value));
  -- When it comes back, it may be somebody else's by then.
  DELETE FROM people.email_decision WHERE person_id = OLD.person_id AND email = lower(OLD.value);
  RETURN NULL;
END $$;

-- Whose an email is, as a person at the club decided. One that a key, a feed or the member brought has no row here, and
-- until it has one, nobody acts for somebody else with it.
CREATE TABLE people.email_decision (
  person_id   uuid NOT NULL REFERENCES people.person (id),
  email       text NOT NULL CHECK (email = lower(email)),
  decided_by  jsonb NOT NULL,
  decided_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (person_id, email)
);
-- Emails that are here already: decided only where somebody at the club added the person with it and it is as it was then.
-- What files, a key, a feed or a script brought, and what nobody can tell, is not.
INSERT INTO people.email_decision (person_id, email, decided_by, decided_at)
  SELECT DISTINCT ON (c.person_id, lower(c.value)) c.person_id, lower(c.value), l.actor, l.occurred_at FROM people.person_contact c
    JOIN platform.audit_log l ON l.person_id = c.person_id AND l.action = 'person.created' AND l.occurred_at = c.created_at
    WHERE c.kind = 'email' AND c.ended_at IS NULL AND c.version = 1 AND l.actor ->> 'kind' = 'staff'
      AND NOT EXISTS (SELECT 1 FROM people.person_merge m WHERE m.kept_id = c.person_id)
    ORDER BY c.person_id, lower(c.value), l.occurred_at DESC;

-- A right over a child is looked at in every request, so losing one ends nothing else. The adult may have another child.
DROP TRIGGER right_ends ON people.relationship;

-- Rights that nobody at the club gave open nothing for whoever holds them until a person confirms them. Whatever writes a tie
-- has to say that a person did, so one that says nothing leaves it unconfirmed.
ALTER TABLE people.relationship ADD COLUMN confirmed boolean NOT NULL DEFAULT false;
-- What may be done here with a tie. At a club that another system runs, one that its files have is changed there and nowhere
-- else. One that they never had, or have no more, can end here, since nobody could end it otherwise. While a change made in
-- Harbor is kept beside the files, that one has to be settled first.
CREATE FUNCTION people.tie_here(tie people.relationship) RETURNS text LANGUAGE sql STABLE
  RETURN CASE WHEN platform.person_runner(tie.to_person_id, 'people') IS DISTINCT FROM 'there' THEN 'change'
    WHEN EXISTS (SELECT 1 FROM platform.import_record r JOIN platform.move m ON m.source = r.source AND m.state IN ('preparing', 'switched')
      JOIN people.person p ON p.id = tie.to_person_id
      WHERE r.file = 'relationships' AND r.target_id = tie.id AND r.gone_at IS NULL
        AND (m.club_id = p.home_club_id OR p.home_club_id IS NULL AND m.club_id IN (SELECT a.club_id FROM billing.account a WHERE a.person_id = p.id))) THEN CASE WHEN EXISTS (
        SELECT 1 FROM platform.move_change c JOIN platform.move m ON m.id = c.move_id AND m.state = 'preparing'
        WHERE c.file = 'relationships' AND c.harbor_id = tie.id AND c.kind = 'changed' AND c.state IN ('open', 'harbor')) THEN 'settle' ELSE 'nothing' END
    ELSE 'end' END;
-- Whether somebody confirmed a tie is Harbor's own, whoever runs the members of the club. Only what the tie says is guarded.
CREATE FUNCTION people.guard_tie() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM platform.steady();
  IF TG_OP = 'UPDATE' AND NEW.rights = '{}' AND (NEW.from_person_id, NEW.to_person_id, NEW.kind) = (OLD.from_person_id, OLD.to_person_id, OLD.kind)
    AND coalesce(current_setting('harbor.follows', true), '') <> 'on' AND people.tie_here(OLD) = 'end' THEN
    RETURN NEW;
  END IF;
  PERFORM platform.guard(platform.person_runner(NEW.to_person_id, 'people'), 'people');
  RETURN NEW;
END $$;
DROP TRIGGER relationship_run_by ON people.relationship;
CREATE TRIGGER relationship_run_by BEFORE INSERT OR UPDATE OF from_person_id, to_person_id, kind, rights, starts_on, ends_on ON people.relationship
  FOR EACH ROW EXECUTE FUNCTION people.guard_tie();
-- A program from before this can run over the same database and gives more rights without a word about them. So a tie that
-- becomes more than what somebody confirmed waits again, until a statement of its own says that a person stands behind it.
-- Another first day gives more only while the one before is still to come.
CREATE FUNCTION people.waits_again() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.confirmed := false;
  RETURN NEW;
END $$;
CREATE TRIGGER relationship_grows BEFORE UPDATE ON people.relationship FOR EACH ROW
  WHEN (NEW.confirmed AND (NOT NEW.rights <@ OLD.rights OR NEW.from_person_id <> OLD.from_person_id OR NEW.to_person_id <> OLD.to_person_id
    OR OLD.starts_on > members.day(NULL) AND coalesce(NEW.starts_on, '-infinity') < OLD.starts_on OR coalesce(NEW.ends_on, 'infinity') > coalesce(OLD.ends_on, 'infinity')))
  EXECUTE FUNCTION people.waits_again();
-- Of those that are here already, only what somebody at the club gave and that is as it was then.
UPDATE people.relationship t SET confirmed = true WHERE rights <> '{}' AND version = 1 AND EXISTS (SELECT 1 FROM platform.audit_log l
  WHERE l.person_id = t.to_person_id AND l.action = 'relationship.added' AND l.subject_id = t.id AND l.occurred_at = t.created_at AND l.actor ->> 'kind' = 'staff');

CREATE INDEX relationship_unconfirmed ON people.relationship (id) WHERE NOT confirmed AND rights <> '{}';

-- At the front desk such a right opens nothing either: no account to charge.
CREATE OR REPLACE FUNCTION desk.payers(person uuid, today date) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT array_agg(DISTINCT id) FROM (
    SELECT person AS id
    UNION SELECT from_person_id FROM people.relationship WHERE to_person_id = person AND 'pay_for' = ANY(rights) AND confirmed
      AND (starts_on IS NULL OR starts_on <= today) AND (ends_on IS NULL OR ends_on >= today)
    UNION SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
      WHERE mp.person_id = person AND m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= today)) x
$$;

-- The emails somebody can sign in with, the main one first, and whether a person decided that they are theirs.
CREATE FUNCTION people.emails_of(who uuid) RETURNS TABLE (email text, decided boolean) LANGUAGE sql STABLE AS $$
  SELECT lower(c.value), bool_or(d.person_id IS NOT NULL) FROM people.person_contact c
    LEFT JOIN people.email_decision d ON d.person_id = c.person_id AND d.email = lower(c.value)
    WHERE c.person_id = who AND c.kind = 'email' AND c.ended_at IS NULL GROUP BY 1 ORDER BY bool_or(c.is_primary) DESC, 1
$$;
CREATE FUNCTION people.undecided_emails(who uuid) RETURNS text[] LANGUAGE sql STABLE
  RETURN ARRAY(SELECT e.email FROM people.emails_of(who) e WHERE NOT e.decided);

-- Whether these ways of proving who somebody is are enough for money. A code to a mailbox that other adults read
-- is not, once there is something better that is switched on. Nor is a password from another system.
CREATE FUNCTION members.strong(who uuid, with_email text, ways text[]) RETURNS boolean LANGUAGE sql STABLE
  RETURN ways && ARRAY['passkey', 'password', 'provider', 'own'] OR ('email' = ANY(ways) AND NOT (
    EXISTS (SELECT 1 FROM people.person_contact c JOIN people.person p ON p.id = c.person_id
      WHERE c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = with_email AND c.person_id <> who AND people.is_adult(p))
    AND EXISTS (SELECT 1 FROM members.setting s WHERE (s.passkeys AND EXISTS (SELECT 1 FROM members.passkey k WHERE k.person_id = who))
      OR (s.password <> 'off' AND EXISTS (SELECT 1 FROM members.password w WHERE w.person_id = who)))));

-- Nobody signs in as somebody whose old email objected, until staff have settled it.
CREATE OR REPLACE FUNCTION people.kept_out(who uuid) RETURNS boolean LANGUAGE sql STABLE
  RETURN EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = who AND 'sign_in' = ANY(b.scope) AND b.lifted_at IS NULL
    AND b.starts_on <= members.day(b.club_id) AND (b.ends_on IS NULL OR b.ends_on >= members.day(b.club_id)))
  OR EXISTS (SELECT 1 FROM members.email_change c WHERE c.person_id = who AND c.objected_at IS NOT NULL AND c.settled_at IS NULL);

-- Sign-ins that nothing has ended. Somebody who is kept out has them still, and they work again after that.
CREATE VIEW members.kept_sign_in AS
  SELECT s.id AS session_id, s.person_id, s.app_id, s.key_point, least(s.expires_at, s.idle_until) AS live_until, people.may_sign_in(p) AS works
  FROM members.session s JOIN members.app a ON a.id = s.app_id JOIN people.person p ON p.id = s.person_id
  WHERE s.ended_at IS NULL AND s.code_used_at IS NOT NULL AND s.idle_until IS NOT NULL AND least(s.expires_at, s.idle_until) > now() AND a.ended_at IS NULL;
-- Those that work now, for whatever else stands on one. A row goes in the same transaction as what it stood on.
CREATE VIEW members.live_sign_in AS SELECT session_id, person_id, app_id, key_point, live_until FROM members.kept_sign_in WHERE works;

-- What says how old somebody is when there is neither a birth date nor a word of staff has a column of its own, so
-- that what a change would make of them can be worked out before it is made.
CREATE OR REPLACE VIEW people.adult_now AS
  SELECT p.id AS person_id,
    CASE WHEN p.birth_date IS NOT NULL THEN people.adult_on(p.birth_date) <= members.day(p.home_club_id)
      WHEN p.adult_said IS NOT NULL THEN p.adult_said
      ELSE s.looks_adult
    END AS adult,
    members.day_begins(people.adult_on(p.birth_date), p.home_club_id) AS adult_from,
    s.looks_adult
  FROM people.person p
    CROSS JOIN LATERAL (SELECT NOT EXISTS (SELECT 1 FROM people.relationship r WHERE r.to_person_id = p.id AND r.kind IN ('guardian', 'caregiver'))
       AND NOT EXISTS (SELECT 1 FROM people.household_member h WHERE h.person_id = p.id AND h.role = 'child')
       AND (p.category IS NULL OR p.category !~* '\m(child|children|kids?|juniors?|youths?|teens?|minors?|infants?|bab(y|ies)|toddlers?)\M') AS looks_adult) s;
CREATE FUNCTION people.adult_with(who uuid, born date, said boolean) RETURNS boolean LANGUAGE sql STABLE
  RETURN CASE WHEN born IS NOT NULL THEN people.of_age(born) WHEN said IS NOT NULL THEN said
    ELSE (SELECT a.looks_adult FROM people.adult_now a WHERE a.person_id = who) END;

-- Whether somebody can sign in, or could if staff did not keep them out.
CREATE FUNCTION people.could_sign_in(who people.person) RETURNS boolean LANGUAGE sql STABLE
  RETURN (who).status = 'active' AND people.is_adult(who)
    AND EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = (who).id AND c.kind = 'email' AND c.ended_at IS NULL);

-- Those somebody holds rights over, now or from a later day.
CREATE FUNCTION people.acts_for(who uuid) RETURNS uuid[] LANGUAGE sql STABLE
  RETURN ARRAY(SELECT DISTINCT to_person_id FROM people.relationship
    WHERE from_person_id = who AND rights <> '{}' AND (ends_on IS NULL OR ends_on >= members.day(NULL)));

-- Those who hold rights over somebody, now or from a later day.
CREATE FUNCTION people.held_by(who uuid) RETURNS uuid[] LANGUAGE sql STABLE
  RETURN ARRAY(SELECT DISTINCT from_person_id FROM people.relationship
    WHERE to_person_id = who AND rights <> '{}' AND (ends_on IS NULL OR ends_on >= members.day(NULL)));

-- Others on the memberships somebody pays for.
CREATE FUNCTION people.pays_for(who uuid) RETURNS uuid[] LANGUAGE sql STABLE
  RETURN ARRAY(SELECT DISTINCT mp.person_id FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id
      JOIN memberships.membership_person mp ON mp.membership_id = m.id
    WHERE a.person_id = who AND m.state <> 'ended' AND mp.person_id <> who AND (mp.ends_on IS NULL OR mp.ends_on >= members.day(m.club_id)));

-- Whether a key, a feed or a script brought somebody's record, an email of theirs or a right they hold, as far as Harbor
-- still knows. Only the last import of a row is known.
CREATE FUNCTION people.from_a_program(who uuid) RETURNS boolean LANGUAGE sql STABLE
  RETURN EXISTS (SELECT 1 FROM platform.audit_log l WHERE l.person_id = who AND l.actor ->> 'kind' IN ('key', 'command') AND (l.action = 'person.created'
      OR l.action = 'relationship.added' AND l.subject_id IN (SELECT t.id FROM people.relationship t WHERE t.from_person_id = who)))
    OR EXISTS (SELECT 1 FROM platform.import_record r JOIN platform.import_batch b ON b.id = r.batch_id
      WHERE (b.started_by ->> 'kind' <> 'staff' OR b.feed_id IS NOT NULL) AND r.target_id IN (
        SELECT c.id FROM people.person_contact c WHERE c.person_id = who AND c.kind = 'email' AND c.ended_at IS NULL
        UNION ALL SELECT t.id FROM people.relationship t WHERE t.from_person_id = who));

-- An import takes nothing away from somebody whose club Harbor runs, also not by giving the row to somebody else.
CREATE FUNCTION platform.guard_whose_it_was() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF coalesce(current_setting('harbor.follows', true), '') = 'on' THEN
    PERFORM platform.steady();
    PERFORM platform.guard(platform.person_runner((to_jsonb(OLD) ->> TG_ARGV[0])::uuid, 'people'), 'people');
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER person_contact_was_run_by BEFORE UPDATE ON people.person_contact
  FOR EACH ROW WHEN (OLD.person_id <> NEW.person_id) EXECUTE FUNCTION platform.guard_whose_it_was('person_id');
CREATE TRIGGER household_member_was_run_by BEFORE UPDATE ON people.household_member
  FOR EACH ROW WHEN (OLD.person_id <> NEW.person_id) EXECUTE FUNCTION platform.guard_whose_it_was('person_id');
CREATE TRIGGER relationship_was_run_by BEFORE UPDATE ON people.relationship
  FOR EACH ROW WHEN (OLD.to_person_id <> NEW.to_person_id) EXECUTE FUNCTION platform.guard_whose_it_was('to_person_id');

-- Whoever brings files in decides about the rights, emails and birth dates in them only right after signing in, and only
-- when they look after people at every club. Otherwise, as with a key, the rest is loaded and these wait for such a person.
ALTER TABLE platform.import_batch
  -- who decided, when it was whoever brought them
  ADD COLUMN decided_by jsonb,
  -- who said last what the columns are
  ADD COLUMN mapped_by jsonb;
-- what each file was when it was checked
ALTER TABLE platform.import_file ADD COLUMN hash text;
CREATE TABLE platform.import_ask (
  id          uuid PRIMARY KEY,
  batch_id    uuid NOT NULL REFERENCES platform.import_batch (id),
  -- a tie, a person, or a person's email
  file        text NOT NULL CHECK (file IN ('relationships', 'people', 'contacts')),
  target_id   uuid NOT NULL,
  -- what stands until somebody decides, and what the files say
  stands      jsonb NOT NULL,
  wants       jsonb NOT NULL,
  settled_at  timestamptz,
  settled_by  jsonb,
  CHECK ((settled_at IS NULL) = (settled_by IS NULL))
);
CREATE UNIQUE INDEX import_ask_open ON platform.import_ask (target_id) WHERE settled_at IS NULL;
CREATE INDEX import_ask_batch ON platform.import_ask (batch_id, id) WHERE settled_at IS NULL;
