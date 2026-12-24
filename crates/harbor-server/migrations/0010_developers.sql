-- Websites and apps of a club's own, and members signing in through them.
CREATE SCHEMA members;

-- One website or phone app the club lets in.
CREATE TABLE members.app (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  -- Publishable: it is in the source of the site, opens only public data, and is kept as it is.
  key         text NOT NULL UNIQUE CHECK (key LIKE 'hbp\_%'),
  origins     text[] NOT NULL DEFAULT '{}' CHECK (array_position(origins, '*') IS NULL),
  redirects   text[] NOT NULL DEFAULT '{}',
  -- what it may ask a member for
  scopes      text[] NOT NULL CHECK (scopes <@ ARRAY['profile', 'bookings', 'membership', 'documents', 'billing']),
  -- the clubs it shows. Nothing means every club
  clubs       uuid[] CHECK (cardinality(clubs) > 0),
  may_join    boolean NOT NULL DEFAULT false,
  ended_at    timestamptz,
  made_by     jsonb NOT NULL,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX app_origins ON members.app USING gin (origins) WHERE ended_at IS NULL;

-- One visit to the sign-in page, from the app's address to the way back.
CREATE TABLE members.attempt (
  id               uuid PRIMARY KEY,
  app_id           uuid NOT NULL REFERENCES members.app (id),
  redirect         text NOT NULL,
  state            text NOT NULL,
  challenge        text NOT NULL,
  scopes           text[] NOT NULL,
  -- the browser that began it, and the only one that can finish it
  browser_hash     text NOT NULL,
  email            text,
  code_hash        text,
  code_expires_at  timestamptz,
  tries            int NOT NULL DEFAULT 0 CHECK (tries <= 5),
  proven_at        timestamptz,
  ended_at         timestamptz,
  expires_at       timestamptz NOT NULL,
  created_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX attempt_browser ON members.attempt (browser_hash);

-- A member signed in through one app, on one device.
CREATE TABLE members.session (
  id               uuid PRIMARY KEY,
  app_id           uuid NOT NULL REFERENCES members.app (id),
  person_id        uuid NOT NULL REFERENCES people.person (id),
  -- the one that was proven. The sign-in lasts only as long as the person has it
  email            text NOT NULL,
  scopes           text[] NOT NULL,
  device           text NOT NULL DEFAULT '',
  -- the code that the app turns into tokens, once
  code_hash        text NOT NULL UNIQUE,
  code_expires_at  timestamptz NOT NULL,
  code_used_at     timestamptz,
  redirect         text NOT NULL,
  challenge        text NOT NULL,
  last_used_at     timestamptz,
  expires_at       timestamptz NOT NULL,
  ended_at         timestamptz,
  ended_why        text CHECK (ended_why IN ('signed_out', 'reused', 'app_ended', 'by_member', 'by_staff', 'email_ended', 'person_closed', 'person_merged', 'not_adult', 'right_ended')),
  created_at       timestamptz NOT NULL DEFAULT now(),
  CHECK ((ended_at IS NULL) = (ended_why IS NULL))
);
CREATE INDEX session_person ON members.session (person_id) WHERE ended_at IS NULL;

-- A used refresh token stays as long as its session, to notice a second use of it.
CREATE TABLE members.token (
  hash        text PRIMARY KEY,
  session_id  uuid NOT NULL REFERENCES members.session (id),
  kind        text NOT NULL CHECK (kind IN ('access', 'refresh')),
  expires_at  timestamptz NOT NULL,
  used_at     timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX token_session ON members.token (session_id);

-- Requests counted by minute or hour. Losing them in a crash harms nobody.
CREATE UNLOGGED TABLE members.rate (
  bucket     text NOT NULL,
  starts_at  timestamptz NOT NULL,
  n          int NOT NULL,
  PRIMARY KEY (bucket, starts_at)
);

-- Signing in looks people up by their whole email.
CREATE INDEX person_contact_email ON people.person_contact (lower(value)) WHERE kind = 'email' AND ended_at IS NULL;

-- The day somebody turns 18. For a birth on February 29 that is March 1.
CREATE FUNCTION people.adult_on(born date) RETURNS date LANGUAGE sql IMMUTABLE
  RETURN (born - 1 + interval '18 years')::date + 1;
-- A birthday begins at midnight in the club. For somebody without a home club it begins when the day has come at every
-- club, so nobody is taken for an adult too early.
CREATE FUNCTION people.last_zone() RETURNS text LANGUAGE sql STABLE
  RETURN coalesce((SELECT c.time_zone FROM platform.club c ORDER BY now() AT TIME ZONE c.time_zone LIMIT 1), 'UTC');
CREATE FUNCTION people.of_age(born date) RETURNS boolean LANGUAGE sql STABLE
  RETURN people.adult_on(born) <= (now() AT TIME ZONE people.last_zone())::date;

-- What staff say about somebody without a birth date. Who said it, when and how they know is in the audit log.
ALTER TABLE people.person ADD COLUMN adult_said boolean;

-- Whether somebody is an adult. The birth date decides, and without one what staff said. Records from other
-- systems often have neither, and a child there often has a parent's email, so then anything that says child
-- is enough to say no, also when it is over: a tie that has ended does not say how old somebody is.
-- The rule is written here only: as a view, so counting a whole club is one pass, and as a function for one person.
CREATE VIEW people.adult_now AS
  SELECT p.id AS person_id,
    CASE WHEN p.birth_date IS NOT NULL THEN people.adult_on(p.birth_date) <= (now() AT TIME ZONE z.zone)::date
      WHEN p.adult_said IS NOT NULL THEN p.adult_said
      ELSE NOT EXISTS (SELECT 1 FROM people.relationship r WHERE r.to_person_id = p.id AND r.kind IN ('guardian', 'caregiver'))
       AND NOT EXISTS (SELECT 1 FROM people.household_member h WHERE h.person_id = p.id AND h.role = 'child')
       AND (p.category IS NULL OR p.category !~* '\m(child|children|kids?|juniors?|youths?|teens?|minors?|infants?|bab(y|ies)|toddlers?)\M')
    END AS adult,
    -- the moment the birthday begins, when there is a birth date
    people.adult_on(p.birth_date)::timestamp AT TIME ZONE z.zone AS adult_from
  FROM people.person p LEFT JOIN platform.club h ON h.id = p.home_club_id
    CROSS JOIN LATERAL (SELECT coalesce(h.time_zone, (SELECT people.last_zone())) AS zone) z;
CREATE FUNCTION people.is_adult(who people.person) RETURNS boolean LANGUAGE sql STABLE
  RETURN (SELECT a.adult FROM people.adult_now a WHERE a.person_id = (who).id);

-- The day it is at a club. For no club in particular it is the earliest day at any of them.
CREATE FUNCTION members.day(at_club uuid) RETURNS date LANGUAGE sql STABLE
  RETURN (SELECT coalesce(min((now() AT TIME ZONE c.time_zone)::date), current_date) FROM platform.club c WHERE at_club IS NULL OR c.id = at_club);

-- Whether staff have stopped this person from signing in. There is one sign-in for every club, so one club is enough.
CREATE FUNCTION people.kept_out(who uuid) RETURNS boolean LANGUAGE sql STABLE
  RETURN EXISTS (SELECT 1 FROM people.block b WHERE b.person_id = who AND 'sign_in' = ANY(b.scope) AND b.lifted_at IS NULL
    AND b.starts_on <= members.day(b.club_id) AND (b.ends_on IS NULL OR b.ends_on >= members.day(b.club_id)));
CREATE FUNCTION people.may_sign_in(who people.person) RETURNS boolean LANGUAGE sql STABLE
  RETURN (who).status = 'active' AND people.is_adult(who) AND NOT people.kept_out((who).id);

-- Ends every sign-in of one person and says how many there were. No token of an ended sign-in works.
CREATE FUNCTION members.end_sessions(who uuid, why text) RETURNS bigint LANGUAGE sql VOLATILE AS $$
  WITH ended AS (UPDATE members.session SET ended_at = now(), ended_why = why WHERE person_id = who AND ended_at IS NULL RETURNING 1)
  SELECT count(*) FROM ended;
$$;

-- What a sign-in stood on can be taken away at the desk, by an import or by making two records one. The
-- tables themselves end the sign-in, so it happens in the same transaction whoever makes the change.
CREATE FUNCTION members.email_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE members.session s SET ended_at = now(), ended_why = 'email_ended'
  WHERE s.person_id = OLD.person_id AND s.ended_at IS NULL AND s.email = lower(OLD.value)
    AND NOT EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = s.person_id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = s.email);
  RETURN NULL;
END $$;
CREATE TRIGGER email_ends AFTER UPDATE OR DELETE ON people.person_contact
  FOR EACH ROW WHEN (OLD.kind = 'email' AND OLD.ended_at IS NULL) EXECUTE FUNCTION members.email_ends();

-- The column that says which record a person went into comes with another migration, so it is read by its name.
CREATE FUNCTION members.person_ends() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  into_whom text := to_jsonb(NEW) ->> 'merged_into';
BEGIN
  IF into_whom IS DISTINCT FROM to_jsonb(OLD) ->> 'merged_into' THEN
    PERFORM members.end_sessions(p, 'person_merged') FROM unnest(ARRAY[NEW.id, into_whom::uuid]) p;
  ELSIF NEW.status <> 'active' AND OLD.status = 'active' THEN
    PERFORM members.end_sessions(NEW.id, 'person_closed');
  ELSIF EXISTS (SELECT 1 FROM members.session WHERE person_id = NEW.id AND ended_at IS NULL) AND NOT people.is_adult(NEW) THEN
    PERFORM members.end_sessions(NEW.id, 'not_adult');
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER person_ends AFTER UPDATE ON people.person FOR EACH ROW EXECUTE FUNCTION members.person_ends();

-- A right that runs out by its own date needs nothing here, since every request looks at the date.
CREATE FUNCTION members.right_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF NEW.from_person_id = OLD.from_person_id AND NEW.to_person_id = OLD.to_person_id AND OLD.rights <@ NEW.rights
      AND (NEW.starts_on IS NULL OR NEW.starts_on <= members.day(NULL)) AND (NEW.ends_on IS NULL OR NEW.ends_on >= members.day(NULL)) THEN
      RETURN NULL;
    END IF;
  END IF;
  PERFORM members.end_sessions(OLD.from_person_id, 'right_ended');
  RETURN NULL;
END $$;
CREATE TRIGGER right_ends AFTER UPDATE OR DELETE ON people.relationship
  FOR EACH ROW WHEN (OLD.rights <> '{}' AND (OLD.starts_on IS NULL OR OLD.starts_on <= members.day(NULL)) AND (OLD.ends_on IS NULL OR OLD.ends_on >= members.day(NULL)))
  EXECUTE FUNCTION members.right_ends();
