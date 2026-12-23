-- Where the money is, from above: the lines of the books with what is behind each, and their sums by day.

-- Every line of the books with its payment, so that it can be told by way of paying and by provider.
-- A line without a club is about a payer, who has one.
CREATE VIEW billing.money_line AS
  SELECT l.id, l.club_id, l.entry_date AS day, (l.created_at AT TIME ZONE c.time_zone)::date AS known_on, l.currency, l.ledger_code AS code, l.kind, l.source_id, l.account_id,
    p.id AS payment_id, CASE WHEN l.kind IN ('desk_sale', 'desk_return') THEN 'desk' ELSE p.how END AS how, coalesce(p.provider_account_id, o.provider_account_id) AS provider_account_id, NULL::uuid AS plan_id, l.amount_minor
  FROM (SELECT e.id, e.club_id, e.entry_date, e.created_at, e.currency, e.ledger_code, coalesce(t.kind, 'opening') AS kind, t.source_id, e.account_id, e.amount_minor
      FROM billing.ledger_entry e LEFT JOIN billing.ledger_txn t ON t.id = e.txn_id WHERE e.club_id IS NOT NULL
    UNION ALL
    SELECT e.id, a.club_id, e.entry_date, e.created_at, e.currency, e.ledger_code, coalesce(t.kind, 'opening'), t.source_id, e.account_id, e.amount_minor
      FROM billing.ledger_entry e JOIN billing.account a ON a.id = e.account_id LEFT JOIN billing.ledger_txn t ON t.id = e.txn_id WHERE e.club_id IS NULL) l
  JOIN platform.club c ON c.id = l.club_id
  LEFT JOIN billing.refund r ON l.kind IN ('refund', 'refund_returned', 'refund_forgiven', 'note_back', 'correction_back') AND r.id = l.source_id
  LEFT JOIN billing.dispute d ON l.kind IN ('dispute_open', 'dispute_won', 'dispute_lost', 'there_after_all') AND d.id = l.source_id
  LEFT JOIN billing.payment p ON p.id = CASE WHEN l.kind = 'payment' THEN l.source_id ELSE coalesce(r.payment_id, d.payment_id) END
  LEFT JOIN billing.payout_line x ON l.kind IN ('payout_line', 'payout_line_found') AND x.id = l.source_id
  LEFT JOIN billing.payout o ON o.id = CASE WHEN l.kind = 'payout' THEN l.source_id ELSE x.payout_id END
  WHERE l.ledger_code IN ('receivable', 'clearing', 'undeposited', 'unmatched', 'bank', 'fees', 'disputes', 'differences')
    OR (l.ledger_code = 'opening' AND l.kind IN ('payout', 'payout_line_found'));

CREATE INDEX ledger_entry_day ON billing.ledger_entry (ledger_code, entry_date, id);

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
