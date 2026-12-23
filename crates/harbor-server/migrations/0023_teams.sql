-- Many teams on one server, each with a database of its own beside this one. A team is a
-- customer with its own staff, settings and clubs. These tables hold the list of teams and
-- nothing about their members. They are empty on an install that holds one, and in the
-- database of a team.

-- The databases. A team's database user has the same name, and can enter no other.
CREATE TABLE platform.team_database (
  name        text PRIMARY KEY CHECK (name ~ '^harbor_team_[0-9a-f]{16}$'),
  state       text NOT NULL CHECK (state IN ('making', 'template', 'ready', 'taken', 'loading', 'kept', 'ending')),
  -- how many database changes it has
  version     bigint NOT NULL DEFAULT 0,
  -- why the last update of it stopped
  problem     text,
  bytes       bigint,
  -- when one that a restore replaced is thrown away
  ends_at     timestamptz CHECK ((state = 'kept') = (ends_at IS NOT NULL) OR state = 'ending'),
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
  state         text NOT NULL DEFAULT 'making' CHECK (state IN ('making', 'open', 'closed', 'ending')),
  owner_email   text NOT NULL,
  owner_name    text NOT NULL,
  -- the team's own password accounts, once there are any
  sign_in       jsonb,
  -- the question about them, until its answer is read
  asked         uuid,
  asked_at      timestamptz,
  problem       text,
  try_after     timestamptz NOT NULL DEFAULT now(),
  -- when the next copy of it is due
  copy_after    timestamptz NOT NULL DEFAULT now(),
  last_used_at  timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  opened_at     timestamptz,
  closed_at     timestamptz,
  -- the terms whoever made it agreed to, and a hash of where that was
  terms         text,
  made_from     text NOT NULL DEFAULT '',
  -- the clubs and people in it are invented by Harbor
  invented      boolean NOT NULL DEFAULT false,
  -- when to look again whether somebody uses it, and when its owner was told that nobody does
  quiet_after   timestamptz NOT NULL DEFAULT now() + interval '23 days',
  warned_at     timestamptz,
  -- when a closed team is thrown away, and who closed it. Empty when whoever runs the server did
  ends_at       timestamptz,
  ended_by      text,
  CHECK (state IN ('making', 'ending') OR (database IS NOT NULL AND sign_in IS NOT NULL AND opened_at IS NOT NULL)),
  CHECK (state = 'ending' OR (state = 'closed') = (closed_at IS NOT NULL)),
  CHECK (ends_at IS NULL OR state IN ('closed', 'ending'))
);
CREATE INDEX team_owner ON platform.team (owner_email);
CREATE INDEX team_made_from ON platform.team (made_from, created_at);

-- What is left of a team that was thrown away. Its address is never given to another.
CREATE TABLE platform.team_gone (
  id          uuid PRIMARY KEY,
  name        text NOT NULL,
  address     text NOT NULL,
  looks_like  text NOT NULL UNIQUE,
  opened_at   timestamptz NOT NULL,
  ended_by    text NOT NULL,
  ended_at    timestamptz NOT NULL DEFAULT now()
);

-- Who may make a team while sign up is closed.
CREATE TABLE platform.team_invite (
  email_hash  text PRIMARY KEY,
  by          text NOT NULL CHECK (by <> ''),
  created_at  timestamptz NOT NULL DEFAULT now()
);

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
  -- set for a code that is typed in. The page that asked holds the other half
  code_hash     text,
  tries         int NOT NULL DEFAULT 0,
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

-- Whole copies of a team's database in the file store, and the keys of the pictures they need.
CREATE TABLE platform.team_copy (
  id              uuid PRIMARY KEY,
  team_id         uuid NOT NULL REFERENCES platform.team (id),
  version         bigint NOT NULL,
  made_at         timestamptz NOT NULL,
  rows            bigint NOT NULL,
  bytes           bigint NOT NULL,
  pictures        text[] NOT NULL,
  -- when it was last put back into an empty database and found whole
  proved_at       timestamptz,
  proved_seconds  int
);
CREATE INDEX team_copy_team ON platform.team_copy (team_id, made_at);

-- Putting one team back, or trying whether that would work.
CREATE TABLE platform.team_restore (
  id        uuid PRIMARY KEY,
  team_id   uuid NOT NULL REFERENCES platform.team (id),
  -- a copy, a database that was replaced, the address of another server, `invented` or `empty`
  source    text NOT NULL,
  practice  boolean NOT NULL,
  by        text NOT NULL,
  state     text NOT NULL DEFAULT 'asked' CHECK (state IN ('asked', 'loading', 'done', 'failed')),
  tries     int NOT NULL DEFAULT 0,
  -- the database the team had before
  replaced  text,
  problem   text,
  asked_at  timestamptz NOT NULL DEFAULT now(),
  ended_at  timestamptz
);
CREATE INDEX team_restore_team ON platform.team_restore (team_id, asked_at);
CREATE UNIQUE INDEX team_restore_one_open ON platform.team_restore (team_id) WHERE state IN ('asked', 'loading') AND NOT practice;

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
