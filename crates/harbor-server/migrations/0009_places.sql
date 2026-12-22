-- Databases beside this one on the same server, each holding one visitor's copy of the demo.
-- Empty on every install that is not a demo. The name is made by the program and never by a caller.
CREATE TABLE platform.place (
  name text PRIMARY KEY CHECK (name ~ '^harbor_demo_[0-9a-f]{16}$'),
  state text NOT NULL CHECK (state IN ('making', 'template', 'spare', 'taken', 'ending')),
  -- the day its invented data was made for
  made_on date NOT NULL,
  -- the invented staff a visitor can be
  staff jsonb NOT NULL DEFAULT '[]',
  token_hash text UNIQUE,
  address_hash text,
  ends_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (state <> 'taken' OR (token_hash IS NOT NULL AND address_hash IS NOT NULL AND ends_at IS NOT NULL))
);
CREATE UNIQUE INDEX place_one_template ON platform.place (state) WHERE state = 'template';
CREATE INDEX place_ending ON platform.place (state, ends_at);
