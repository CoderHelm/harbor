-- Who said that the current system no longer bills them, and which payers were on the list then. The confirmation
-- comes after it, with an export made since. One from before this change said both at once. The release before still does
-- while an update runs, so the program asks for the first one and no rule here.
ALTER TABLE platform.move_turn
  ADD COLUMN off_by     jsonb,
  ADD COLUMN off_at     timestamptz,
  ADD COLUMN off_payers uuid[] NOT NULL DEFAULT '{}';
UPDATE platform.move_turn SET off_by = confirmed_by, off_at = confirmed_at WHERE confirmed_at IS NOT NULL;

-- Somebody said that nobody was ever billed for a membership that began long ago. With another first day it is
-- another question.
CREATE TABLE platform.never_billed (
  id          uuid PRIMARY KEY,
  source      text NOT NULL,
  -- its number in the other system
  source_key  text NOT NULL,
  starts_on   date NOT NULL,
  batch_id    uuid NOT NULL REFERENCES platform.import_batch (id),
  -- as they signed it
  name        text NOT NULL CHECK (trim(name) <> ''),
  actor       jsonb NOT NULL,
  said_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (source, source_key, starts_on)
);
-- What the last check found to ask about.
ALTER TABLE platform.import_batch ADD COLUMN never_billed jsonb, ADD COLUMN other_currency jsonb;

-- Ways to pay are looked up and stored here before Harbor charges anybody with them, so staff may
-- always work on them. Only an import has to stop once Harbor runs the club's payments, and it always
-- did where no other system is named. The first import of such a club names the clubs it may still fill.
CREATE OR REPLACE FUNCTION platform.guard_method() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE a record; filling uuid[];
BEGIN
  PERFORM platform.steady();
  IF coalesce(current_setting('harbor.follows', true), '') = 'on' THEN
    filling := coalesce(nullif(current_setting('harbor.first_ways', true), ''), '{}')::uuid[];
    -- the payer it is taken from has a say as well
    FOR a IN SELECT club_id, person_id FROM billing.account WHERE id = NEW.account_id OR (TG_OP = 'UPDATE' AND id = OLD.account_id) LOOP
      PERFORM platform.guard(coalesce(platform.runner(a.club_id, 'payments', a.person_id), CASE WHEN a.club_id = ANY(filling) THEN 'there' ELSE 'here' END), 'payments');
    END LOOP;
  END IF;
  RETURN NEW;
END $$;

-- Clubs that were always run by Harbor and have no way to pay yet but those that this import brought itself.
CREATE FUNCTION platform.first_ways(batch uuid) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT coalesce(array_agg(c.id), '{}') FROM platform.club c
  WHERE NOT EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = c.id AND r.area = 'payments' AND r.activity_id IS NULL)
    AND NOT EXISTS (SELECT 1 FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = c.id
      AND NOT EXISTS (SELECT 1 FROM platform.import_record i WHERE i.target_id = m.id AND i.file = 'payment_methods' AND i.batch_id = batch))
$$;

-- Balances an import could not bring. A lost credit would charge its payer too much on the first day, and nobody
-- would ask for a lost debt, so each waits for a person.
CREATE TABLE platform.balance_out (
  id            uuid PRIMARY KEY,
  source        text NOT NULL,
  -- what the row says, whatever line it is on. The same row in the next export is the same question
  key           text NOT NULL,
  -- the last import that had it
  batch_id      uuid NOT NULL REFERENCES platform.import_batch (id),
  old_id        text NOT NULL,
  -- people or companies, and the number there. Null when the row names nobody
  payer_file    text,
  payer_key     text,
  club_key      text NOT NULL,
  currency      text NOT NULL,
  -- as it was sent. Below zero is credit, and null is one that cannot be read
  amount_text   text NOT NULL,
  amount_minor  bigint,
  file          text NOT NULL,
  line          bigint NOT NULL,
  -- what it has in common with others, and what is wrong with this one
  cause         text NOT NULL,
  why           text NOT NULL,
  decision      text CHECK (decision IN ('again', 'by_hand', 'left_out')),
  entered_minor bigint,
  reason        text,
  actor         jsonb,
  decided_at    timestamptz,
  -- a later import had it right, or not at all
  gone_at       timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (source, key),
  CHECK (num_nonnulls(decision, reason, actor, decided_at) IN (0, 4)),
  CHECK ((entered_minor IS NOT NULL) = (decision IS NOT DISTINCT FROM 'by_hand'))
);
CREATE INDEX balance_out_payer ON platform.balance_out (payer_file, payer_key) WHERE gone_at IS NULL;

-- Whether the last load of all rows kept that list. False for imports from before there was one.
ALTER TABLE platform.import_batch ADD COLUMN balances_kept boolean NOT NULL DEFAULT false;

-- Each one with whom and what it is about here, and whether it still waits. One that is to be loaded again waits
-- until it is, and one entered by hand waits again when that amount is no longer what Harbor has.
CREATE VIEW platform.balance_waits AS
  SELECT b.*, c.id AS club_id, CASE WHEN b.payer_file = 'people' THEN p.target_id END AS person_id, CASE WHEN b.payer_file = 'companies' THEN p.target_id END AS company_id,
    o.amount_minor AS harbor_minor,
    b.decision IS NULL OR b.decision = 'again' OR b.decision = 'by_hand' AND o.amount_minor IS DISTINCT FROM b.entered_minor AS open
  FROM platform.balance_out b
  LEFT JOIN platform.import_record r ON r.source = b.source AND r.file = 'clubs' AND r.source_key = b.club_key LEFT JOIN platform.club c ON c.id = r.target_id
  LEFT JOIN platform.import_record p ON p.source = b.source AND p.file = b.payer_file AND p.source_key = b.payer_key
  LEFT JOIN billing.account a ON a.club_id = c.id AND a.currency = c.currency AND (b.payer_file = 'people' AND a.person_id = p.target_id OR b.payer_file = 'companies' AND a.company_id = p.target_id)
  LEFT JOIN billing.opening_balance o ON o.account_id = a.id
  WHERE b.gone_at IS NULL;

-- Whether a payer may have credit that did not come in and that nobody has decided about.
CREATE FUNCTION platform.credit_waits(club uuid, person uuid, company uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.balance_waits w WHERE w.open AND (w.club_id = $1 OR w.club_id IS NULL) AND (w.person_id = $2 OR w.company_id = $3)
    AND (w.amount_minor < 0 OR w.amount_minor IS NULL))
$$;

-- Three questions about who bills a payer at a club, each with everything the one before it asks.
-- 1. Is it Harbor, now or later? Yes from the switch on, also while nobody has confirmed it, and no in a rehearsal.
-- Imports ask it before they change a day already billed or add a membership, because the other two can say no for a
-- while and then yes.
CREATE FUNCTION platform.billed_by_harbor(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.person_here h JOIN platform.move_turn t ON t.id = h.turn_id
      WHERE h.person_id = person AND h.club_id = club AND h.ended_at IS NULL AND h.since IS NOT NULL AND NOT t.rehearsal)
    OR coalesce((SELECT runner = 'here' FROM platform.run_by WHERE club_id = club AND area = 'payments'), true)
      AND NOT EXISTS (SELECT 1 FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id
        WHERE m.club_id = club AND t.what = 'club' AND t.rehearsal AND t.state IN ('switching', 'switched', 'returning'))
$$;

-- 2. Has a person confirmed it, so that the current system no longer does? Asked by whatever hands a bill, a refund or a
-- dispute to one of the two systems.
CREATE FUNCTION platform.harbor_began(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT CASE
    WHEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND since IS NOT NULL)
      THEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND charge_from <= now())
    ELSE coalesce((SELECT runner = 'here' AND charge_from IS NOT NULL AND charge_from <= now() FROM platform.run_by WHERE club_id = club AND area = 'payments'), true)
  END
$$;

-- 3. May it take money at this moment? Asked right before every bill and every charge. A reason to wait belongs here and
-- in neither of the others.
CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT platform.harbor_began(club, person) AND NOT platform.credit_waits(club, person, NULL)
$$;

-- As before, with a reason for what waits because of credit.
CREATE OR REPLACE FUNCTION platform.why_not_charged(club uuid, person uuid, happened_at timestamptz) RETURNS text LANGUAGE sql STABLE AS $$
  WITH ours AS (
    SELECT t.switched_at, t.returned_at, t.confirmed_at <= happened_at AS charged
    FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id
    WHERE m.club_id = club AND NOT t.rehearsal AND t.switched_at IS NOT NULL AND (t.returned_at IS NULL OR happened_at <= t.returned_at)
      AND (t.what = 'club' OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = t.id AND h.person_id = person AND h.club_id = club)))
  SELECT CASE
    WHEN platform.may_charge_for(club, person, happened_at) THEN NULL
    WHEN platform.credit_waits(club, person, NULL) THEN 'credit_waits'
    WHEN EXISTS (SELECT 1 FROM ours WHERE charged AND returned_at IS NOT NULL) THEN 'went_back'
    WHEN platform.harbor_began(club, person) OR EXISTS (SELECT 1 FROM ours WHERE switched_at <= happened_at) THEN 'before_harbor'
    ELSE 'theirs'
  END
$$;
