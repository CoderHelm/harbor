-- Where the money is, from above: the lines of the books with what is behind each, and their sums by day.

-- A line says itself what it was for, so that the newest of a kind are found without reading the others, and which
-- club it is about. An opening balance has no club_id, and gets the one of its payer here.
ALTER TABLE billing.ledger_entry ADD COLUMN kind text, ADD COLUMN about_club_id uuid REFERENCES platform.club (id);
CREATE FUNCTION billing.line_says_its_kind() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.kind := coalesce((SELECT kind FROM billing.ledger_txn WHERE id = NEW.txn_id), 'opening');
  NEW.about_club_id := coalesce(NEW.club_id, (SELECT club_id FROM billing.account WHERE id = NEW.account_id));
  RETURN NEW;
END $$;
CREATE TRIGGER ledger_entry_kind BEFORE INSERT ON billing.ledger_entry FOR EACH ROW EXECUTE FUNCTION billing.line_says_its_kind();
ALTER TABLE billing.ledger_entry DISABLE TRIGGER ledger_entry_only_added_to;
UPDATE billing.ledger_entry e SET kind = coalesce((SELECT kind FROM billing.ledger_txn WHERE id = e.txn_id), 'opening'),
  about_club_id = coalesce(e.club_id, (SELECT club_id FROM billing.account WHERE id = e.account_id));
ALTER TABLE billing.ledger_entry ENABLE TRIGGER ledger_entry_only_added_to;
ALTER TABLE billing.ledger_entry ALTER COLUMN kind SET NOT NULL;
CREATE INDEX ledger_entry_newest ON billing.ledger_entry (ledger_code, kind, entry_date DESC, id DESC);
CREATE INDEX invoice_newest ON billing.invoice (kind, issued_on DESC, id DESC);

-- Every line of the books with its payment, so that it can be told by way of paying and by provider.
CREATE VIEW billing.money_line AS
  SELECT l.id, l.about_club_id AS club_id, l.entry_date AS day, (l.created_at AT TIME ZONE c.time_zone)::date AS known_on, l.currency, l.ledger_code AS code, l.kind, t.source_id, l.account_id,
    p.id AS payment_id, CASE WHEN l.kind IN ('desk_sale', 'desk_return') THEN 'desk' ELSE p.how END AS how, coalesce(p.provider_account_id, o.provider_account_id) AS provider_account_id,
    NULL::uuid AS plan_id, l.amount_minor
  FROM billing.ledger_entry l LEFT JOIN billing.ledger_txn t ON t.id = l.txn_id
  JOIN platform.club c ON c.id = l.about_club_id
  LEFT JOIN billing.refund r ON l.kind IN ('refund', 'refund_returned', 'refund_forgiven', 'note_back', 'correction_back') AND r.id = t.source_id
  LEFT JOIN billing.dispute d ON l.kind IN ('dispute_open', 'dispute_won', 'dispute_lost', 'there_after_all') AND d.id = t.source_id
  LEFT JOIN billing.payment p ON p.id = CASE WHEN l.kind = 'payment' THEN t.source_id ELSE coalesce(r.payment_id, d.payment_id) END
  LEFT JOIN billing.payout_line x ON l.kind IN ('payout_line', 'payout_line_found') AND x.id = t.source_id
  LEFT JOIN billing.payout o ON o.id = CASE WHEN l.kind = 'payout' THEN t.source_id ELSE x.payout_id END
  WHERE l.ledger_code IN ('receivable', 'clearing', 'undeposited', 'unmatched', 'bank', 'fees', 'disputes', 'differences')
    OR (l.ledger_code = 'opening' AND l.kind IN ('payout', 'payout_line_found'));

-- What became of each bill, on the day the bill was made: what it came to, what was taken off, paid and written off.
-- What is left is what is open on it.
CREATE VIEW billing.bill_line AS
  SELECT i.id, i.club_id, i.issued_on AS day, (i.created_at AT TIME ZONE c.time_zone)::date AS known_on, i.currency, 'bill' AS code, 'billed' AS kind, i.id AS source_id, i.account_id,
    NULL::uuid AS payment_id, NULL::text AS how, NULL::uuid AS provider_account_id, NULL::uuid AS plan_id, i.total_minor AS amount_minor, i.id AS invoice_id
  FROM billing.invoice i JOIN platform.club c ON c.id = i.club_id WHERE i.kind = 'invoice'
  UNION ALL
  SELECT n.id, i.club_id, i.issued_on, (n.created_at AT TIME ZONE c.time_zone)::date, i.currency, 'bill', 'credited', n.id, i.account_id, NULL, NULL, NULL, NULL, n.total_minor, i.id
  FROM billing.invoice n JOIN billing.invoice i ON i.id = n.credits_id JOIN platform.club c ON c.id = i.club_id
  UNION ALL
  SELECT s.id, i.club_id, i.issued_on, (s.created_at AT TIME ZONE c.time_zone)::date, i.currency, 'bill', s.kind, s.source_id, i.account_id,
    NULL, NULL, NULL, NULL, s.amount_minor, i.id
  FROM billing.settlement s JOIN billing.invoice i ON i.id = s.invoice_id JOIN platform.club c ON c.id = i.club_id;

-- What was billed and taken off for each plan, by the lines of the bills.
CREATE VIEW billing.plan_line AS
  SELECT l.id, i.club_id, i.issued_on AS day, (i.created_at AT TIME ZONE c.time_zone)::date AS known_on, i.currency, 'plan' AS code, i.kind, i.id AS source_id, i.account_id,
    NULL::uuid AS payment_id, NULL::text AS how, NULL::uuid AS provider_account_id, l.plan_id, l.net_minor + l.tax_minor AS amount_minor, i.id AS invoice_id
  FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id JOIN platform.club c ON c.id = i.club_id;

-- The sums of these lines, by day and by month. `lines` is how many there are.
CREATE TABLE billing.money_day (
  club_id              uuid NOT NULL REFERENCES platform.club (id),
  day                  date NOT NULL,
  -- the day it was written down, which can be later
  known_on             date NOT NULL,
  currency             char(3) NOT NULL,
  code                 text NOT NULL,
  kind                 text NOT NULL,
  how                  text,
  provider_account_id  uuid,
  plan_id              uuid,
  amount_minor         bigint NOT NULL,
  lines                bigint NOT NULL,
  CONSTRAINT money_day_once UNIQUE NULLS NOT DISTINCT (club_id, day, code, kind, currency, known_on, how, provider_account_id, plan_id)
);
CREATE INDEX money_day_of_all ON billing.money_day (day, code) INCLUDE (club_id, known_on, currency, kind, how, provider_account_id, plan_id, amount_minor, lines);
CREATE INDEX money_day_known ON billing.money_day (known_on) WHERE known_on > day;
CREATE TABLE billing.money_month (
  club_id              uuid NOT NULL REFERENCES platform.club (id),
  month                date NOT NULL CHECK (extract(day FROM month) = 1),
  currency             char(3) NOT NULL,
  code                 text NOT NULL,
  kind                 text NOT NULL,
  how                  text,
  provider_account_id  uuid,
  plan_id              uuid,
  amount_minor         bigint NOT NULL,
  lines                bigint NOT NULL,
  CONSTRAINT money_month_once UNIQUE NULLS NOT DISTINCT (club_id, month, code, kind, currency, how, provider_account_id, plan_id)
);
CREATE INDEX money_month_of_all ON billing.money_month (month, code) INCLUDE (club_id, currency, kind, how, provider_account_id, plan_id, amount_minor, lines);

-- What has been added since and is in no sum yet. Whoever writes a line only adds here, so nobody waits for anybody.
CREATE TABLE billing.money_change (
  club_id uuid NOT NULL, day date NOT NULL, known_on date NOT NULL, currency char(3) NOT NULL, code text NOT NULL, kind text NOT NULL,
  how text, provider_account_id uuid, plan_id uuid, amount_minor bigint NOT NULL, lines bigint NOT NULL
);

-- Sums and additions together are right at every moment.
CREATE VIEW billing.money_by_day AS SELECT * FROM billing.money_day UNION ALL SELECT * FROM billing.money_change;
CREATE VIEW billing.money_by_month AS SELECT * FROM billing.money_month
  UNION ALL SELECT club_id, date_trunc('month', day)::date, currency, code, kind, how, provider_account_id, plan_id, amount_minor, lines FROM billing.money_change;

CREATE FUNCTION billing.money_came() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE ids uuid[] := ARRAY(SELECT id FROM fresh);
BEGIN
  IF TG_TABLE_NAME = 'ledger_entry' THEN
    INSERT INTO billing.money_change SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), count(*)
      FROM billing.money_line WHERE id = ANY (ids) GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9;
  ELSIF TG_TABLE_NAME = 'invoice_line' THEN
    INSERT INTO billing.money_change SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), count(*)
      FROM billing.plan_line WHERE id = ANY (ids) GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9;
  ELSE
    INSERT INTO billing.money_change SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), count(*)
      FROM billing.bill_line WHERE id = ANY (ids) GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER money_came AFTER INSERT ON billing.ledger_entry REFERENCING NEW TABLE AS fresh FOR EACH STATEMENT EXECUTE FUNCTION billing.money_came();
CREATE TRIGGER money_came AFTER INSERT ON billing.invoice REFERENCING NEW TABLE AS fresh FOR EACH STATEMENT EXECUTE FUNCTION billing.money_came();
CREATE TRIGGER money_came AFTER INSERT ON billing.invoice_line REFERENCING NEW TABLE AS fresh FOR EACH STATEMENT EXECUTE FUNCTION billing.money_came();
CREATE TRIGGER money_came AFTER INSERT ON billing.settlement REFERENCING NEW TABLE AS fresh FOR EACH STATEMENT EXECUTE FUNCTION billing.money_came();

INSERT INTO billing.money_day
  SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), count(*) FROM (
    SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor FROM billing.money_line
    UNION ALL SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor FROM billing.bill_line
    UNION ALL SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor FROM billing.plan_line) x
  GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9;
INSERT INTO billing.money_month SELECT club_id, date_trunc('month', day)::date, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), sum(lines)
  FROM billing.money_day GROUP BY 1, 2, 3, 4, 5, 6, 7, 8;

-- Moves what has been added into the sums. Gives back how many it moved.
CREATE FUNCTION billing.add_up_money() RETURNS bigint LANGUAGE sql AS $$
  WITH one_at_a_time AS MATERIALIZED (SELECT pg_advisory_xact_lock(hashtext('billing.add_up_money')) AS held),
    moved AS (DELETE FROM billing.money_change WHERE EXISTS (SELECT held FROM one_at_a_time) RETURNING *),
    days AS (INSERT INTO billing.money_day AS s
      SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), sum(lines) FROM moved GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9
      ON CONFLICT ON CONSTRAINT money_day_once DO UPDATE SET amount_minor = s.amount_minor + excluded.amount_minor, lines = s.lines + excluded.lines),
    months AS (INSERT INTO billing.money_month AS s
      SELECT club_id, date_trunc('month', day)::date, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), sum(lines) FROM moved GROUP BY 1, 2, 3, 4, 5, 6, 7, 8
      ON CONFLICT ON CONSTRAINT money_month_once DO UPDATE SET amount_minor = s.amount_minor + excluded.amount_minor, lines = s.lines + excluded.lines)
  SELECT count(*) FROM moved
$$;

-- What the lines of a club come to less what the sums say, for whole months. Nothing when they are right.
CREATE FUNCTION billing.money_off(club uuid, since date, until date) RETURNS SETOF billing.money_change LANGUAGE sql STABLE AS $$
  SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor)::bigint, sum(n)::bigint FROM (
    SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor, 1 AS n FROM billing.money_line WHERE club_id = club AND day BETWEEN since AND until
    UNION ALL SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor, 1 FROM billing.bill_line WHERE club_id = club AND day BETWEEN since AND until
    UNION ALL SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, amount_minor, 1 FROM billing.plan_line WHERE club_id = club AND day BETWEEN since AND until
    UNION ALL SELECT club_id, day, known_on, currency, code, kind, how, provider_account_id, plan_id, -amount_minor, -lines FROM billing.money_by_day WHERE club_id = club AND day BETWEEN since AND until
    ) x
  GROUP BY 1, 2, 3, 4, 5, 6, 7, 8, 9 HAVING sum(amount_minor) <> 0 OR sum(n) <> 0
$$;

-- Puts the sums of a club right by adding what they are off, and gives back how many were.
CREATE FUNCTION billing.mend_money(club uuid, since date, until date) RETURNS bigint LANGUAGE sql AS $$
  WITH off AS (INSERT INTO billing.money_change SELECT * FROM billing.money_off(club, since, until) RETURNING 1),
    -- A month is the sum of its days.
    months AS (INSERT INTO billing.money_month AS s
      SELECT club_id, month, currency, code, kind, how, provider_account_id, plan_id, sum(amount_minor), sum(lines) FROM (
        SELECT club_id, date_trunc('month', day)::date AS month, currency, code, kind, how, provider_account_id, plan_id, amount_minor, lines FROM billing.money_day
          WHERE club_id = club AND day BETWEEN since AND until
        UNION ALL SELECT club_id, month, currency, code, kind, how, provider_account_id, plan_id, -amount_minor, -lines FROM billing.money_month
          WHERE club_id = club AND month BETWEEN since AND until) x
      GROUP BY 1, 2, 3, 4, 5, 6, 7, 8 HAVING sum(amount_minor) <> 0 OR sum(lines) <> 0
      ON CONFLICT ON CONSTRAINT money_month_once DO UPDATE SET amount_minor = s.amount_minor + excluded.amount_minor, lines = s.lines + excluded.lines
      RETURNING 1)
  SELECT (SELECT count(*) FROM off) + (SELECT count(*) FROM months)
$$;

-- Every state a payment was in, and when. The payment itself keeps only the last one.
CREATE TABLE billing.payment_said (
  id            bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  payment_id    uuid NOT NULL REFERENCES billing.payment (id),
  state         text NOT NULL,
  decline_code  text,
  decline_text  text,
  -- false for the one state that was known of a payment older than this table
  seen          boolean NOT NULL DEFAULT true,
  said_at       timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX payment_said_payment ON billing.payment_said (payment_id, id);
CREATE INDEX payment_said_declined ON billing.payment_said (said_at) WHERE state = 'declined';
CREATE FUNCTION billing.payment_was_said() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.payment_said (payment_id, state, decline_code, decline_text) VALUES (NEW.id, NEW.state, NEW.decline_code, NEW.decline_text);
  RETURN NULL;
END $$;
CREATE TRIGGER payment_said_first AFTER INSERT ON billing.payment FOR EACH ROW EXECUTE FUNCTION billing.payment_was_said();
CREATE TRIGGER payment_said_next AFTER UPDATE ON billing.payment FOR EACH ROW
  WHEN ((OLD.state, OLD.decline_code) IS DISTINCT FROM (NEW.state, NEW.decline_code)) EXECUTE FUNCTION billing.payment_was_said();
INSERT INTO billing.payment_said (payment_id, state, decline_code, decline_text, seen, said_at)
  SELECT id, state, decline_code, decline_text, false, coalesce(settled_at, created_at) FROM billing.payment ORDER BY created_at, id;
CREATE TRIGGER payment_said_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON billing.payment_said FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- Who takes care of something that does not add up.
CREATE TABLE billing.looked_after (
  kind       text NOT NULL,
  subject_id uuid NOT NULL,
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  -- nobody, when it was given back to all
  staff_id   uuid,
  note       text,
  actor      jsonb NOT NULL,
  -- closed by a person, for what it was then. It is open again when its sum or its day is another one
  closed_by    jsonb,
  closed_why   text CHECK (closed_why <> ''),
  closed_at    timestamptz,
  closed_minor bigint,
  closed_since timestamptz,
  version    int NOT NULL DEFAULT 1,
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, subject_id),
  CHECK (num_nonnulls(closed_by, closed_why, closed_at, closed_since) IN (0, 4))
);

-- When a payer was last spoken to or written to about what they owe.
CREATE TABLE billing.debt_contact (
  id          uuid PRIMARY KEY,
  account_id  uuid NOT NULL REFERENCES billing.account (id),
  way         text NOT NULL CHECK (way IN ('call', 'email', 'text', 'letter', 'in_person')),
  note        text,
  -- the message it was, when Harbor sent it
  message_id  uuid,
  actor       jsonb NOT NULL,
  spoke_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (message_id IS NOT NULL OR note IS NOT NULL)
);
CREATE INDEX debt_contact_account ON billing.debt_contact (account_id, spoke_at DESC);

CREATE INDEX payout_line_refund ON billing.payout_line (refund_id) WHERE refund_id IS NOT NULL;
CREATE INDEX payout_line_dispute ON billing.payout_line (provider_ref) WHERE kind = 'dispute';

-- Payments that were taken and are in no payout and no deposit yet. Kept, since looking for them among all payments takes too long.
CREATE TABLE billing.not_banked (
  payment_id uuid PRIMARY KEY REFERENCES billing.payment (id),
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  since      timestamptz NOT NULL
);
CREATE INDEX not_banked_club ON billing.not_banked (club_id, since);
CREATE VIEW billing.not_banked_now AS
  SELECT p.id AS payment_id, p.club_id, coalesce(p.settled_at, p.created_at) AS since FROM billing.payment p
  WHERE p.state = 'paid' AND p.cause NOT IN ('history', 'deposit') AND NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE payment_id = p.id)
    AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id);
CREATE FUNCTION billing.keep_not_banked(payment uuid) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.not_banked SELECT * FROM billing.not_banked_now WHERE payment_id = payment ON CONFLICT DO NOTHING;
  IF NOT FOUND THEN
    DELETE FROM billing.not_banked n WHERE n.payment_id = payment AND NOT EXISTS (SELECT 1 FROM billing.not_banked_now w WHERE w.payment_id = payment);
  END IF;
END $$;
CREATE FUNCTION billing.not_banked_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_not_banked((to_jsonb(NEW) ->> CASE TG_TABLE_NAME WHEN 'payment' THEN 'id' ELSE 'payment_id' END)::uuid);
  RETURN NULL;
END $$;
CREATE TRIGGER payment_not_banked_first AFTER INSERT ON billing.payment FOR EACH ROW WHEN (NEW.state = 'paid') EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER payment_not_banked_next AFTER UPDATE ON billing.payment FOR EACH ROW
  WHEN ((OLD.state = 'paid') IS DISTINCT FROM (NEW.state = 'paid')) EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER payout_line_banked AFTER INSERT OR UPDATE OF payment_id ON billing.payout_line FOR EACH ROW
  WHEN (NEW.payment_id IS NOT NULL) EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER deposit_payment_banked AFTER INSERT ON billing.deposit_payment FOR EACH ROW EXECUTE FUNCTION billing.not_banked_changed();
INSERT INTO billing.not_banked SELECT * FROM billing.not_banked_now;
-- Puts the rows of a club right and gives back how many were not.
CREATE FUNCTION billing.mend_not_banked(club uuid) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE off uuid[]; one uuid;
BEGIN
  SELECT coalesce(array_agg(payment_id), '{}') INTO off FROM (
    (SELECT payment_id FROM billing.not_banked_now WHERE club_id = club EXCEPT SELECT payment_id FROM billing.not_banked WHERE club_id = club)
    UNION ALL (SELECT payment_id FROM billing.not_banked WHERE club_id = club EXCEPT SELECT payment_id FROM billing.not_banked_now WHERE club_id = club)) x;
  FOREACH one IN ARRAY off LOOP
    PERFORM billing.keep_not_banked(one);
  END LOOP;
  RETURN cardinality(off);
END $$;

-- For finding a payment by what somebody has in hand.
CREATE INDEX payment_newest ON billing.payment (created_at DESC, id DESC);
CREATE INDEX payment_sum ON billing.payment ((coalesce(taken_minor, amount_minor)), created_at DESC, id DESC);
CREATE INDEX payment_reference ON billing.payment (lower(reference)) WHERE reference IS NOT NULL;
CREATE INDEX payment_method_last_four ON billing.payment_method (right(label, 4));
CREATE INDEX refund_ref ON billing.refund (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX dispute_ref ON billing.dispute (provider_ref);
CREATE INDEX payout_newest ON billing.payout (arrived_on DESC, id DESC);
