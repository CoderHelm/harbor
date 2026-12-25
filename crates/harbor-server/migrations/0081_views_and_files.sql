-- A list with its filters under a name, for one person or for everybody who may see the list.
CREATE TABLE platform.list_view (
  id         uuid PRIMARY KEY,
  list       text NOT NULL,
  name       text NOT NULL CHECK (name = btrim(name) AND char_length(name) BETWEEN 1 AND 60),
  shared     boolean NOT NULL DEFAULT false,
  query      text NOT NULL CHECK (char_length(query) <= 4000),
  made_by    uuid NOT NULL REFERENCES platform.staff_user (id),
  version    int NOT NULL DEFAULT 1,
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX list_view_name ON platform.list_view (made_by, list, lower(name));
CREATE INDEX list_view_shared ON platform.list_view (list) WHERE shared;

-- Longer work that somebody asked for on a page and waits for.
CREATE TABLE platform.long_job (
  id              uuid PRIMARY KEY,
  kind            text NOT NULL CHECK (kind IN ('export')),
  name            text NOT NULL,
  asked_by        uuid NOT NULL REFERENCES platform.staff_user (id),
  -- The way they had signed in, whose groups give them roles.
  identity_id     uuid,
  ask             jsonb NOT NULL,
  state           text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'running', 'done', 'failed')),
  done            bigint NOT NULL DEFAULT 0,
  total           bigint,
  -- Goes up each time it begins, so that one that was thought dead cannot go on beside the next.
  tries           int NOT NULL DEFAULT 0,
  beat_at         timestamptz NOT NULL DEFAULT now(),
  problem         text,
  -- The clubs the file is about. Null is every club.
  clubs           uuid[],
  -- The permissions somebody needs at them to open it.
  rights          text[] NOT NULL DEFAULT '{}',
  clubs_left_out  bigint NOT NULL DEFAULT 0,
  object_key      text,
  size_bytes      bigint,
  created_at      timestamptz NOT NULL DEFAULT now(),
  started_at      timestamptz,
  finished_at     timestamptz,
  fetched_at      timestamptz,
  file_removed_at timestamptz,
  -- Taken off the page by whoever asked.
  put_away_at     timestamptz,
  CHECK ((state IN ('done', 'failed')) = (finished_at IS NOT NULL)),
  CHECK ((state = 'failed') = (problem IS NOT NULL))
);
CREATE INDEX long_job_mine ON platform.long_job (asked_by, created_at);
CREATE INDEX long_job_open ON platform.long_job (beat_at) WHERE state IN ('waiting', 'running');
-- When a copy of everything was last fetched, and with which key.
CREATE INDEX audit_log_copies ON platform.audit_log ((actor ->> 'id'), occurred_at) WHERE action = 'export.fetched';

-- Whoever runs a club needs its lists in a spreadsheet. Where nobody works yet the role begins with that. Everywhere else somebody is asked.
UPDATE platform.role SET permissions = permissions || '{export.read}'
WHERE name = 'Club manager' AND NOT everything AND NOT 'export.read' = ANY(permissions) AND NOT EXISTS (SELECT 1 FROM platform.staff_user);
UPDATE platform.role SET offered = offered || '{export.read}', version = version + 1, updated_at = now()
WHERE name = 'Club manager' AND NOT everything AND NOT 'export.read' = ANY(permissions);
