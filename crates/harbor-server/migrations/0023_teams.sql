-- Many teams on one server, each with a database of its own beside this one. A team is a
-- customer with its own staff, settings and clubs. These tables hold the list of teams and
-- nothing about their members. They are empty on an install that holds one, and in the
-- database of a team.

-- The databases. A team's database user has the same name, and can enter no other.
CREATE TABLE platform.team_database (
  name        text PRIMARY KEY CHECK (name ~ '^harbor_team_[0-9a-f]{16}$'),
  state       text NOT NULL CHECK (state IN ('making', 'template', 'ready', 'taken', 'ending')),
  -- the last database change in it
  version     bigint NOT NULL DEFAULT 0,
  -- why the last update of it stopped
  problem     text,
  bytes       bigint,
  measured_at timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX team_database_one_template ON platform.team_database (state) WHERE state = 'template';

CREATE TABLE platform.team (
  id            uuid PRIMARY KEY,
  name          text NOT NULL CHECK (name = btrim(name) AND length(name) BETWEEN 1 AND 100),
  country       char(2) NOT NULL CHECK (country ~ '^[A-Z]{2}$'),
  -- the part of its host name before the first dot
  address       text NOT NULL UNIQUE CHECK (address ~ '^[a-z0-9][a-z0-9-]{1,38}[a-z0-9]$' AND address !~ '--'),
  -- the address with letters that look alike made the same, so nobody can pose as another team
  looks_like    text NOT NULL UNIQUE,
  database      text UNIQUE REFERENCES platform.team_database (name),
  state         text NOT NULL DEFAULT 'making' CHECK (state IN ('making', 'open', 'closed')),
  owner_email   text NOT NULL,
  owner_name    text NOT NULL,
  -- the team's own password accounts, once there are any
  sign_in       jsonb,
  -- the question about them, until its answer is read
  asked         uuid,
  asked_at      timestamptz,
  problem       text,
  try_after     timestamptz NOT NULL DEFAULT now(),
  last_used_at  timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  opened_at     timestamptz,
  closed_at     timestamptz,
  CHECK (state = 'making' OR (database IS NOT NULL AND sign_in IS NOT NULL AND opened_at IS NOT NULL)),
  CHECK ((state = 'closed') = (closed_at IS NOT NULL))
);
CREATE INDEX team_owner ON platform.team (owner_email);

-- Which teams somebody can go to. An email is kept only as a hash.
CREATE TABLE platform.team_person (
  email_hash  text NOT NULL,
  team_id     uuid NOT NULL REFERENCES platform.team (id),
  PRIMARY KEY (email_hash, team_id)
);
CREATE INDEX team_person_team ON platform.team_person (team_id);

-- The front door: a link that proves an email, and the browser that used it.
CREATE TABLE platform.front_link (
  token_hash    text PRIMARY KEY,
  email         text NOT NULL,
  address_hash  text NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  expires_at    timestamptz NOT NULL,
  used_at       timestamptz
);
CREATE INDEX front_link_email ON platform.front_link (email, created_at);
CREATE INDEX front_link_address ON platform.front_link (address_hash, created_at);
CREATE TABLE platform.front_session (
  token_hash  text PRIMARY KEY,
  email       text NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  expires_at  timestamptz NOT NULL
);

-- Jobs being done for a team, and those that wait until it has fewer.
CREATE TABLE platform.team_job (
  key         text PRIMARY KEY,
  team_id     uuid NOT NULL REFERENCES platform.team (id),
  state       text NOT NULL CHECK (state IN ('waiting', 'running')),
  -- one still running after this was cut off
  until       timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK ((state = 'running') = (until IS NOT NULL))
);
CREATE INDEX team_job_team ON platform.team_job (team_id, state, created_at);

-- What whoever runs the server did to a team.
CREATE TABLE platform.team_log (
  id       uuid PRIMARY KEY,
  team_id  uuid NOT NULL REFERENCES platform.team (id),
  at       timestamptz NOT NULL DEFAULT now(),
  -- who said they did it
  by       text NOT NULL CHECK (by <> ''),
  did      text NOT NULL
);

-- ---------------------------------------------------- in the database of a team

-- Whoever runs the server is let in here, by an administrator and for a time.
ALTER TABLE platform.staff_user ADD COLUMN support boolean NOT NULL DEFAULT false;
CREATE UNIQUE INDEX staff_user_one_support ON platform.staff_user (support) WHERE support;
CREATE TABLE platform.help_grant (
  id             uuid PRIMARY KEY,
  staff_user_id  uuid NOT NULL REFERENCES platform.staff_user (id),
  permissions    text[] NOT NULL,
  made_by        jsonb NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  until          timestamptz NOT NULL,
  ended_at       timestamptz,
  CHECK (until > created_at AND until <= created_at + interval '3 days')
);
CREATE UNIQUE INDEX help_grant_one_open ON platform.help_grant ((true)) WHERE ended_at IS NULL;
