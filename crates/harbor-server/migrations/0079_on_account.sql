-- What was bought on account comes on the payer's next bill, once. The sale posted the money already, so the bill posts nothing for it.
ALTER TABLE desk.sale_line
  -- the tax it was sold with: its category, and the name and the rate of each tax. Empty for a sale of the release before
  ADD COLUMN tax_category text,
  ADD COLUMN taxes jsonb;
-- the name and the rate of each tax a line was billed with. Empty for a line of the release before
ALTER TABLE billing.invoice_line ADD COLUMN taxes jsonb;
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

-- What was sold on account and is neither on a bill nor paid. Once a sale leaves this list it never comes back: when a payment
-- for it is taken back later, that is a balance.
CREATE TABLE billing.desk_waiting (
  sale_payment_id  uuid PRIMARY KEY REFERENCES desk.sale_payment (id),
  -- what was paid of it before a bill
  paid_minor       bigint NOT NULL DEFAULT 0 CHECK (paid_minor >= 0)
);

-- What these accounts bought at the desk that waits for a bill. Money towards a balance pays the oldest first,
-- so what is still carried is the newest. A balance from an old system is no sale and is not here.
CREATE FUNCTION billing.desk_left(accounts uuid[]) RETURNS TABLE (sale_payment_id uuid, sale_id uuid, account_id uuid, whole_minor bigint, left_minor bigint, open_minor bigint) LANGUAGE sql STABLE AS $$
  WITH waiting AS (
    SELECT sp.id, sp.sale_id, sp.account_id, sp.amount_minor, s.created_at,
      greatest(0, sp.amount_minor - least(sp.amount_minor, greatest(0, back.minor - earlier.minor)) - w.paid_minor) AS left_minor
    FROM desk.sale_payment sp JOIN billing.desk_waiting w ON w.sale_payment_id = sp.id JOIN desk.sale s ON s.id = sp.sale_id
    CROSS JOIN LATERAL (SELECT coalesce(sum(r.amount_minor), 0) AS minor FROM desk.sale t JOIN desk.sale_payment r ON r.sale_id = t.id
        WHERE t.returns_id = sp.sale_id AND r.method = 'on_account' AND r.account_id = sp.account_id) back
    CROSS JOIN LATERAL (SELECT coalesce(sum(o.amount_minor), 0) AS minor FROM desk.sale_payment o
        WHERE o.sale_id = sp.sale_id AND o.method = 'on_account' AND o.account_id = sp.account_id AND o.id < sp.id) earlier
    WHERE sp.method = 'on_account' AND sp.account_id = ANY(accounts)
  ), carried AS (
    SELECT a.id, coalesce((SELECT sum(l.amount_minor) FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable'), 0)
      - coalesce((SELECT sum(i.open_minor) FROM billing.invoice_standing i WHERE i.account_id = a.id AND i.open_minor > 0), 0) AS minor
    FROM (SELECT DISTINCT w.account_id AS id FROM waiting w) a
  )
  SELECT w.id, w.sale_id, w.account_id, w.amount_minor, w.left_minor::bigint,
    least(w.left_minor, greatest(0, c.minor - (sum(w.left_minor) OVER (PARTITION BY w.account_id ORDER BY w.created_at DESC, w.id DESC) - w.left_minor)))::bigint
  FROM waiting w JOIN carried c ON c.id = w.account_id
$$;

-- Writes down what was paid of these sales, and lets go of what is paid off or came back.
CREATE FUNCTION billing.desk_paid(accounts uuid[]) RETURNS void LANGUAGE plpgsql AS $$
DECLARE x record;
BEGIN
  FOR x IN SELECT * FROM billing.desk_left(accounts) LOOP
    IF x.open_minor = 0 THEN
      DELETE FROM billing.desk_waiting WHERE sale_payment_id = x.sale_payment_id;
    ELSIF x.open_minor < x.left_minor THEN
      UPDATE billing.desk_waiting SET paid_minor = paid_minor + x.left_minor - x.open_minor WHERE sale_payment_id = x.sale_payment_id;
    END IF;
  END LOOP;
END $$;

CREATE FUNCTION billing.desk_waits() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.desk_waiting (sale_payment_id) SELECT NEW.id FROM desk.sale WHERE id = NEW.sale_id AND kind = 'sale';
  RETURN NULL;
END $$;
CREATE TRIGGER desk_waits AFTER INSERT ON desk.sale_payment FOR EACH ROW WHEN (NEW.method = 'on_account') EXECUTE FUNCTION billing.desk_waits();

CREATE FUNCTION billing.desk_no_longer_waits() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM billing.desk_waiting WHERE sale_payment_id = NEW.sale_payment_id;
  RETURN NULL;
END $$;
CREATE TRIGGER desk_no_longer_waits AFTER INSERT ON billing.desk_billed FOR EACH ROW EXECUTE FUNCTION billing.desk_no_longer_waits();

-- When everything of a change is saved, so that a payment and what it was put against are both there.
CREATE FUNCTION billing.desk_owed_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM desk.sale_payment sp JOIN billing.desk_waiting w ON w.sale_payment_id = sp.id WHERE sp.method = 'on_account' AND sp.account_id = NEW.account_id) THEN
    PERFORM billing.desk_paid(ARRAY[NEW.account_id]);
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER desk_owed_changed AFTER INSERT ON billing.ledger_entry DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW WHEN (NEW.ledger_code = 'receivable' AND NEW.account_id IS NOT NULL) EXECUTE FUNCTION billing.desk_owed_changed();

INSERT INTO billing.desk_waiting (sale_payment_id)
  SELECT sp.id FROM desk.sale_payment sp JOIN desk.sale s ON s.id = sp.sale_id AND s.kind = 'sale' WHERE sp.method = 'on_account';
SELECT billing.desk_paid(ARRAY(SELECT DISTINCT account_id FROM desk.sale_payment WHERE method = 'on_account'));

-- The same as before, and what waits for the next bill is not late yet.
CREATE OR REPLACE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT greatest(0, least(o.owes, o.owes - s.open + s.late - l.later - d.waiting))::bigint
  FROM (SELECT coalesce(sum(amount_minor), 0) AS owes FROM billing.ledger_entry WHERE account_id = account AND ledger_code = 'receivable') o,
    (SELECT coalesce(sum(open_minor), 0) AS open, coalesce(sum(billing.late(id, before)), 0) AS late FROM billing.invoice_standing WHERE account_id = account AND open_minor > 0) s,
    (SELECT coalesce(sum(open_minor), 0) AS later FROM billing.old_invoice WHERE account_id = account AND open_minor > 0 AND due_on >= before) l,
    (SELECT coalesce(sum(open_minor), 0) AS waiting FROM billing.desk_left(ARRAY[account])) d
$$;
