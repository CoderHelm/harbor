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
  -- the last thing in the log of this database at that time
  knows_until   timestamptz,
  went_on_at  timestamptz,
  went_on_by  jsonb,
  CHECK ((went_on_at IS NULL) = (went_on_by IS NULL))
);
CREATE UNIQUE INDEX put_back_open ON billing.put_back ((true)) WHERE went_on_at IS NULL;

-- What was asked of a provider after the time this database is from, and what had no answer yet at that time.
CREATE TABLE billing.put_back_ask (
  -- the payment or refund it was about
  id           uuid PRIMARY KEY,
  put_back_id  uuid NOT NULL REFERENCES billing.put_back (id),
  asked        jsonb NOT NULL,
  asked_at     timestamptz NOT NULL,
  -- this database knew it, and not what became of it
  was_open     boolean NOT NULL DEFAULT false,
  -- waiting: it comes onto the list after another one of the same payer. listed: it is among the payments.
  -- by_hand: something it needs is not in this database, so only a person can look at it
  state        text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'listed', 'by_hand')),
  -- what a person found out about one that is by_hand: whether the money moved
  outcome      text CHECK (outcome IN ('done', 'not_done')),
  provider_ref text,
  reason       text,
  decided_at   timestamptz,
  decided_by   jsonb,
  CHECK ((outcome IS NULL) = (decided_at IS NULL) AND (outcome IS NULL) = (decided_by IS NULL) AND (outcome IS NULL) = (reason IS NULL))
);
CREATE INDEX put_back_ask_waiting ON billing.put_back_ask (asked_at) WHERE state <> 'listed';

CREATE FUNCTION billing.is_put_back() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.put_back WHERE went_on_at IS NULL)
$$;

-- A payer with a payment that is not on the list yet is charged for nothing else, the same as with an open one.
CREATE FUNCTION billing.waits_for_list() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.put_back_ask k WHERE k.state <> 'listed' AND k.outcome IS NULL AND (k.asked ->> 'account_id')::uuid = NEW.account_id AND k.asked ->> 'refund_of' IS NULL)
    AND NOT EXISTS (SELECT 1 FROM billing.put_back_ask WHERE id = NEW.id) THEN
    RETURN NULL;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER waits_for_list BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (false AND NEW.state IN ('sent', 'unknown', 'pending')) EXECUTE FUNCTION billing.waits_for_list();

-- As before, and what was asked for before the database was put back can always be written down, also for a payer
-- whom Harbor does not charge at that earlier time. It is only looked for and never sent.
CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' IN ('desk', 'history') OR r ->> 'cause' = 'link' AND r ->> 'state' = 'paid') THEN
    RETURN NEW;
  END IF;
  IF TG_TABLE_NAME = 'payment' AND r ->> 'state' = 'unknown' AND EXISTS (SELECT 1 FROM billing.put_back_ask WHERE id = NEW.id) THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
  SELECT person_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF NOT platform.may_charge(NEW.club_id, payer) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

-- Harbor's own reference for the payment, when a line of a payout names it.
ALTER TABLE billing.payout_line ADD COLUMN reference uuid;
