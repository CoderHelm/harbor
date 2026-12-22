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
  ended_why        text CHECK (ended_why IN ('signed_out', 'reused', 'app_ended', 'by_member')),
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

CREATE FUNCTION people.of_age(born date) RETURNS boolean LANGUAGE sql STABLE
  RETURN born <= current_date - interval '18 years';

-- Whether somebody is an adult. The birth date decides. Records from other systems often have none, and a
-- child there often has a parent's email, so without a date anything that says child is enough to say no,
-- also when it is over: a tie that has ended does not say how old somebody is.
CREATE FUNCTION people.is_adult(who people.person) RETURNS boolean LANGUAGE sql STABLE
  RETURN CASE WHEN (who).birth_date IS NOT NULL THEN people.of_age((who).birth_date)
    ELSE NOT EXISTS (SELECT 1 FROM people.relationship r WHERE r.to_person_id = (who).id AND r.kind IN ('guardian', 'caregiver'))
     AND NOT EXISTS (SELECT 1 FROM people.household_member h WHERE h.person_id = (who).id AND h.role = 'child')
     AND coalesce((who).category, '') !~* '\m(child|children|kids?|juniors?|youths?|teens?|minors?|infants?|bab(y|ies)|toddlers?)\M'
    END;
