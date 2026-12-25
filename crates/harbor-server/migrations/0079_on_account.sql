-- What was bought on account comes on the payer's next bill, once. The sale posted the money already, so the bill posts nothing for it.
ALTER TABLE desk.sale_line
  -- the tax it was sold with: its category, and the name and the rate of each tax. Empty for a sale of the release before
  ADD COLUMN tax_category text,
  ADD COLUMN taxes jsonb;
CREATE INDEX sale_payment_on_account ON desk.sale_payment (account_id) WHERE method = 'on_account';

CREATE TABLE billing.desk_billed (
  sale_payment_id  uuid PRIMARY KEY REFERENCES desk.sale_payment (id),
  invoice_id       uuid NOT NULL REFERENCES billing.invoice (id)
);
CREATE INDEX desk_billed_invoice ON billing.desk_billed (invoice_id);
CREATE TRIGGER desk_billed_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON billing.desk_billed FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- It is on a bill of the account it was charged to.
CREATE FUNCTION billing.desk_billed_to_payer() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id AND s.kind = 'sale' JOIN billing.invoice i ON i.account_id = sp.account_id
      WHERE sp.id = NEW.sale_payment_id AND sp.method = 'on_account' AND i.id = NEW.invoice_id AND i.kind = 'invoice') THEN
    RAISE EXCEPTION 'sale payment % is not billed to its own payer', NEW.sale_payment_id USING ERRCODE = 'check_violation', CONSTRAINT = 'desk_billed_to_payer';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER desk_billed_to_payer BEFORE INSERT ON billing.desk_billed FOR EACH ROW EXECUTE FUNCTION billing.desk_billed_to_payer();

-- What these accounts bought at the desk that is on no bill and not paid. Money towards a balance pays the oldest first,
-- so what is still carried is the newest. A balance from an old system is no sale and is not here.
CREATE FUNCTION billing.desk_open(accounts uuid[]) RETURNS TABLE (sale_payment_id uuid, sale_id uuid, account_id uuid, whole_minor bigint, open_minor bigint) LANGUAGE sql STABLE AS $$
  WITH sold AS (
    SELECT sp.id, sp.sale_id, sp.account_id, sp.amount_minor, s.created_at,
      sum(sp.amount_minor) OVER (PARTITION BY sp.sale_id, sp.account_id ORDER BY sp.id) - sp.amount_minor AS before
    FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id AND s.kind = 'sale'
    WHERE sp.method = 'on_account' AND sp.account_id = ANY(accounts)
  ), waiting AS (
    SELECT x.*, x.amount_minor - least(x.amount_minor, greatest(0, back.minor - x.before)) AS left_minor
    FROM sold x CROSS JOIN LATERAL (SELECT coalesce(sum(r.amount_minor), 0) AS minor FROM desk.sale t JOIN desk.sale_payment r ON r.sale_id = t.id
        WHERE t.returns_id = x.sale_id AND r.method = 'on_account' AND r.account_id = x.account_id) back
    WHERE NOT EXISTS (SELECT 1 FROM billing.desk_billed b WHERE b.sale_payment_id = x.id)
  ), carried AS (
    SELECT a.id, coalesce((SELECT sum(l.amount_minor) FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable'), 0)
      - coalesce((SELECT sum(i.open_minor) FROM billing.invoice_standing i WHERE i.account_id = a.id AND i.open_minor > 0), 0) AS minor
    FROM (SELECT DISTINCT w.account_id AS id FROM waiting w) a
  )
  SELECT x.id, x.sale_id, x.account_id, x.amount_minor, x.open::bigint
  FROM (SELECT w.*, least(w.left_minor, greatest(0, c.minor - (sum(w.left_minor) OVER (PARTITION BY w.account_id ORDER BY w.created_at DESC, w.id DESC) - w.left_minor))) AS open
        FROM waiting w JOIN carried c ON c.id = w.account_id) x
  WHERE x.open > 0
$$;

-- The same as before, and what waits for the next bill is not late yet.
CREATE OR REPLACE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT greatest(0, least(o.owes, o.owes - s.open + s.late - l.later - d.waiting))::bigint
  FROM (SELECT coalesce(sum(amount_minor), 0) AS owes FROM billing.ledger_entry WHERE account_id = account AND ledger_code = 'receivable') o,
    (SELECT coalesce(sum(open_minor), 0) AS open, coalesce(sum(billing.late(id, before)), 0) AS late FROM billing.invoice_standing WHERE account_id = account AND open_minor > 0) s,
    (SELECT coalesce(sum(open_minor), 0) AS later FROM billing.old_invoice WHERE account_id = account AND open_minor > 0 AND due_on >= before) l,
    (SELECT coalesce(sum(open_minor), 0) AS waiting FROM billing.desk_open(ARRAY[account])) d
$$;
