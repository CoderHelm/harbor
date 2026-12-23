-- Before a question that can move money leaves, a mark is kept beside the files, outside the database. A database
-- that was put back to an earlier time does not know the last mark, and takes no payment until a person says so.
CREATE TABLE billing.mark (
  id         uuid PRIMARY KEY,
  made_at    timestamptz NOT NULL DEFAULT now(),
  -- when it was kept beside the files. One that never was is worth nothing
  placed_at  timestamptz
);
CREATE INDEX mark_placed ON billing.mark (placed_at) WHERE placed_at IS NOT NULL;
ALTER TABLE billing.provider_ask ADD COLUMN mark_id uuid REFERENCES billing.mark (id);

CREATE TABLE billing.put_back (
  id          uuid PRIMARY KEY,
  -- older: payments left after this time. elsewhere: the files are not the ones it was used with
  why         text NOT NULL CHECK (why IN ('older', 'elsewhere')),
  found_at    timestamptz NOT NULL DEFAULT now(),
  -- the last mark that was looked at, and whether everything up to it could be read
  mark_id     uuid,
  all_known   boolean NOT NULL DEFAULT false,
  -- this database is from before the first mark of all, and what was asked before that is on no list
  before_first  boolean NOT NULL DEFAULT false,
  went_on_at  timestamptz,
  went_on_by  jsonb,
  CHECK ((went_on_at IS NULL) = (went_on_by IS NULL))
);
CREATE UNIQUE INDEX put_back_open ON billing.put_back ((true)) WHERE went_on_at IS NULL;

-- What was asked of a provider after the time this database is from.
CREATE TABLE billing.put_back_ask (
  -- the payment or refund it was about
  id           uuid PRIMARY KEY,
  put_back_id  uuid NOT NULL REFERENCES billing.put_back (id),
  asked        jsonb NOT NULL,
  asked_at     timestamptz NOT NULL,
  -- waiting: it comes onto the list after another one of the same payer. listed: it is among the payments.
  -- by_hand: something it needs is not in this database, so only a person can look at it
  state        text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'listed', 'by_hand'))
);
CREATE INDEX put_back_ask_waiting ON billing.put_back_ask (asked_at) WHERE state = 'waiting';

CREATE FUNCTION billing.is_put_back() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.put_back WHERE went_on_at IS NULL)
$$;
