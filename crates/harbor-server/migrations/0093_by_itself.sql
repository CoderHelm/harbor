-- The monthly billing run that starts by itself.

-- What a club decided about it. Without a row nobody has decided, and Harbor starts nothing. Not in billing.club_settings, which
-- the release before writes as well.
CREATE TABLE billing.by_itself (
  club_id       uuid PRIMARY KEY REFERENCES platform.club (id),
  -- on the club's own clock
  day           int NOT NULL DEFAULT 1 CHECK (day BETWEEN 1 AND 28),
  hour          int NOT NULL DEFAULT 6 CHECK (hour BETWEEN 0 AND 23),
  -- so far above last month, in percent, a run waits for a person
  limit_percent int NOT NULL DEFAULT 25 CHECK (limit_percent BETWEEN 1 AND 1000),
  -- a standing decision of a person
  bills         boolean NOT NULL,
  decided_by    jsonb NOT NULL,
  decided_at    timestamptz NOT NULL DEFAULT now(),
  -- the first day of the month to bill next
  month         date NOT NULL CHECK (extract(day FROM month) = 1),
  -- the hour for that month alone, when the club chose another day after its new hour had passed
  once_at       timestamptz,
  paused_by     jsonb,
  paused_at     timestamptz,
  -- why, when it was Harbor that paused it
  paused_why    text,
  -- when Harbor last looked at the payers a run set aside
  looked_at     timestamptz,
  -- the month for which it was said that something stands in the way of its run
  said_month    date,
  -- the newest month for which it was said that its day passed without a run
  said_late     date,
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (NOT bills OR decided_by ->> 'kind' = 'staff'),
  CHECK ((paused_by IS NULL) = (paused_at IS NULL))
);

-- The months Harbor bills by itself, a row for each time it was switched on. It stays when it is switched off, so that a month
-- nobody billed can still be found.
CREATE TABLE billing.by_itself_time (
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  from_month  date NOT NULL CHECK (extract(day FROM from_month) = 1),
  -- the first month it does not bill any more. Null while it is on
  until_month date CHECK (until_month >= from_month AND extract(day FROM until_month) = 1),
  PRIMARY KEY (club_id, from_month)
);
CREATE UNIQUE INDEX by_itself_now ON billing.by_itself_time (club_id) WHERE until_month IS NULL;

-- Whether Harbor's files hold what the runs of a club started and asked for. When they say something this database does not know, it
-- was put back to an earlier state. `told` is what a person was told about, and
-- `let_go` what they let go on.
CREATE TABLE billing.on_record (
  club_id uuid PRIMARY KEY REFERENCES platform.club (id),
  kept    boolean NOT NULL DEFAULT false,
  told    uuid,
  let_go  uuid
);

-- What a person said about an amount far above the usual one: the price of a plan, the price of a membership, or the bill of an
-- account. For a plan it holds for exactly this price, and otherwise for every amount up to it.
CREATE TABLE billing.confirmed (
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  about        uuid NOT NULL,
  amount_minor bigint NOT NULL,
  -- false when they said that it is wrong
  is_right     boolean NOT NULL,
  confirmed_by jsonb NOT NULL,
  confirmed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (club_id, about, amount_minor)
);

-- A run of the release before has none of this.
ALTER TABLE billing.run ADD COLUMN by_itself boolean NOT NULL DEFAULT false;
-- the run whose payers this one bills, because they were set aside
ALTER TABLE billing.run ADD COLUMN rest_of uuid REFERENCES billing.run (id);
ALTER TABLE billing.run ADD COLUMN due_at timestamptz;
-- why it did not start at its hour, a line for each reason
ALTER TABLE billing.run ADD COLUMN stopped text;
-- it started, and came to far less than last month
ALTER TABLE billing.run ADD COLUMN far_below text;
ALTER TABLE billing.run ADD COLUMN told_at timestamptz;
ALTER TABLE billing.run ADD COLUMN reminded_at timestamptz;

-- One a month for each club, whoever looks and however often.
CREATE UNIQUE INDEX run_by_itself ON billing.run (club_id, period_start) WHERE by_itself AND rest_of IS NULL AND started_at IS NOT NULL;
CREATE INDEX run_rest_of ON billing.run (rest_of) WHERE rest_of IS NOT NULL;

-- Prices that are far too high, with what they were and who changed them, and who said that the amount is right.
ALTER TABLE billing.run_item ADD COLUMN raised jsonb NOT NULL DEFAULT '[]';
ALTER TABLE billing.run_item ADD COLUMN confirmed_by jsonb;
ALTER TABLE billing.run_item ADD COLUMN confirmed_at timestamptz;
-- When somebody was told that a run has such prices, before its hour.
ALTER TABLE billing.run ADD COLUMN asked_at timestamptz;

-- Whether Harbor has yet to bill somebody since it last took over a club, or some of its people. A run in which nobody had to pay
-- shows nothing about that, so the next one still begins with a small group. Its payers end as `nothing`, `held` or `gone`.
CREATE OR REPLACE FUNCTION billing.first_run_due(club uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (
    SELECT 1 FROM (
      SELECT charge_from FROM platform.run_by WHERE club_id = club AND area = 'payments' AND charge_from IS NOT NULL
      UNION ALL SELECT charge_from FROM platform.person_here WHERE club_id = club AND ended_at IS NULL AND charge_from IS NOT NULL) x
    HAVING count(*) > 0 AND NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = club AND r.kind = 'bill' AND r.state = 'done' AND r.finished_at >= max(x.charge_from)
      AND EXISTS (SELECT 1 FROM billing.run_item i WHERE i.run_id = r.id AND i.state IN ('invoiced', 'charging', 'paid', 'pending', 'declined', 'unknown', 'billed')
        AND i.invoice_id IS NOT NULL AND i.total_minor > 0)))
$$;
-- Harbor asks this for every club each time it looks.
CREATE INDEX person_here_charged ON platform.person_here (club_id, charge_from) WHERE ended_at IS NULL AND charge_from IS NOT NULL;
