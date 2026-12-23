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

-- As before, and not while credit of theirs waits.
CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT CASE
    WHEN platform.credit_waits(club, person, NULL) THEN false
    WHEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND since IS NOT NULL)
      THEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND charge_from <= now())
    ELSE coalesce((SELECT runner = 'here' AND charge_from IS NOT NULL AND charge_from <= now() FROM platform.run_by WHERE club_id = club AND area = 'payments'), true)
  END
$$;

CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer record; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND r ->> 'how' NOT IN ('card', 'bank') THEN
    RETURN NEW;
  END IF;
  IF TG_TABLE_NAME = 'invoice' AND platform.import_open(NEW.club_id) THEN
    RAISE EXCEPTION 'an import into this club is not finished' USING ERRCODE = 'HB015';
  END IF;
  PERFORM platform.steady();
  SELECT person_id, company_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF platform.credit_waits(NEW.club_id, payer.person_id, payer.company_id) THEN
    RAISE EXCEPTION 'credit of this payer did not come in' USING ERRCODE = 'HB027';
  END IF;
  IF NOT platform.may_charge(NEW.club_id, payer.person_id) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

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
    WHEN platform.may_charge(club, person) OR EXISTS (SELECT 1 FROM ours WHERE switched_at <= happened_at) THEN 'before_harbor'
    ELSE 'theirs'
  END
$$;
