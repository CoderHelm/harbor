-- Which app a system is, for Harbor to read over the web by itself. The key is not here: only the function
-- outside the network holds it, and the address is made from the connector and never kept.
CREATE TABLE platform.app_connection (
  id          uuid PRIMARY KEY,
  feed_id     uuid NOT NULL UNIQUE REFERENCES platform.feed (id),
  -- the code in the list of connectors
  connector   text NOT NULL CHECK (connector ~ '^[a-z0-9-]{1,60}$'),
  -- what the club typed in besides the key
  settings    jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(settings) = 'object'),
  -- what the last trial found
  found       jsonb,
  -- read again and again, and not only when somebody asks
  keeps       boolean NOT NULL DEFAULT false,
  -- a key for passing on what people do in Harbor was given
  acts        boolean NOT NULL DEFAULT false,
  -- the question that has no answer yet, and whether it is a trial
  asked       uuid,
  asked_at    timestamptz,
  trial       boolean NOT NULL DEFAULT true,
  problem     text,
  read_at     timestamptz,
  -- the files of deliveries a team was left, until they are taken
  brought     text[] NOT NULL DEFAULT '{}',
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK ((asked IS NULL) = (asked_at IS NULL))
);
