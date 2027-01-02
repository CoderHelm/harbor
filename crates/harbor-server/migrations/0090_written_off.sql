-- What was written off of an invoice stands on it, so that those invoices are found among all without reading every write off
-- there ever was. It only shows: what is open is still worked out from the settlements.
-- Whoever is changing a bill now is waited for, and nobody else begins until every row below is written. In the order the program takes them.
LOCK TABLE billing.invoice IN ACCESS EXCLUSIVE MODE;
LOCK TABLE billing.settlement IN SHARE ROW EXCLUSIVE MODE;

ALTER TABLE billing.invoice ADD COLUMN written_off_minor bigint NOT NULL DEFAULT 0;

-- Filled in before the new watch begins, which would look at every write off once more. Nobody else can write here meanwhile.
DROP TRIGGER invoice_kept ON billing.invoice;
UPDATE billing.invoice i SET written_off_minor = s.minor
FROM (SELECT invoice_id, sum(amount_minor) AS minor FROM billing.settlement WHERE kind = 'write_off' GROUP BY invoice_id HAVING sum(amount_minor) <> 0) s WHERE s.invoice_id = i.id;

CREATE FUNCTION billing.invoice_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND to_jsonb(NEW) - '{account_id,person_id,written_off_minor}'::text[] = to_jsonb(OLD) - '{account_id,person_id,written_off_minor}'::text[] THEN
    IF NEW.written_off_minor = OLD.written_off_minor
      OR NEW.written_off_minor = (SELECT coalesce(sum(amount_minor), 0) FROM billing.settlement WHERE invoice_id = NEW.id AND kind = 'write_off') THEN
      RETURN NEW;
    END IF;
    RAISE EXCEPTION 'invoice % would show another amount than was written off', NEW.id;
  END IF;
  RAISE EXCEPTION 'invoice is only added to';
END $$;
CREATE TRIGGER invoice_kept BEFORE UPDATE OR DELETE ON billing.invoice FOR EACH ROW EXECUTE FUNCTION billing.invoice_kept();

-- Two at the same time wait for each other here, and the second one counts the first.
CREATE FUNCTION billing.written_off() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM 1 FROM billing.invoice WHERE id = NEW.invoice_id FOR UPDATE;
  UPDATE billing.invoice SET written_off_minor = (SELECT coalesce(sum(amount_minor), 0) FROM billing.settlement WHERE invoice_id = NEW.invoice_id AND kind = 'write_off')
  WHERE id = NEW.invoice_id;
  RETURN NULL;
END $$;
CREATE TRIGGER settlement_written_off AFTER INSERT ON billing.settlement FOR EACH ROW WHEN (NEW.kind = 'write_off') EXECUTE FUNCTION billing.written_off();

CREATE INDEX invoice_written_off ON billing.invoice (issued_on DESC, id DESC) WHERE written_off_minor > 0;

-- What is not paid yet, a row for each such invoice, so that it is listed and added up without going through all that was
-- ever billed to those who owe. Written when the change is saved, and only for the lists: what is open is still worked out.
-- It also keeps what such a list is filtered and sorted by, so that the invoices themselves are read for one page alone.
CREATE TABLE billing.open_invoice (
  id         uuid PRIMARY KEY REFERENCES billing.invoice (id),
  open_minor bigint NOT NULL CHECK (open_minor > 0),
  club_id    uuid NOT NULL,
  account_id uuid NOT NULL,
  currency   char(3) NOT NULL,
  issued_on  date NOT NULL,
  -- of the next part that is not paid, or of all of it
  due_on     date NOT NULL
);

-- The day the next unpaid part of an invoice has to be paid, and its own day when it is not paid in parts.
CREATE FUNCTION billing.next_due(the_invoice uuid, open bigint, whole date) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT coalesce((SELECT min(t.due_on) FROM (SELECT t.due_on, p.total_minor, sum(t.amount_minor) OVER (ORDER BY t.position) AS until
    FROM billing.installment_plan p JOIN billing.installment t ON t.plan_id = p.id WHERE p.invoice_id = the_invoice) t WHERE t.until > t.total_minor - open), whole)
$$;

-- What should be kept, worked out from the invoices.
CREATE VIEW billing.to_open AS
  SELECT s.id, s.open_minor, s.club_id, s.account_id, s.currency, s.issued_on, billing.next_due(s.id, s.open_minor, s.due_on) AS due_on FROM billing.invoice_standing s WHERE s.open_minor > 0;

INSERT INTO billing.open_invoice
  SELECT i.id, i.total_minor - coalesce(s.minor, 0) - coalesce(c.minor, 0), i.club_id, i.account_id, i.currency, i.issued_on,
    CASE WHEN p.id IS NULL THEN i.due_on ELSE billing.next_due(i.id, (i.total_minor - coalesce(s.minor, 0) - coalesce(c.minor, 0))::bigint, i.due_on) END
  FROM billing.invoice i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id
    LEFT JOIN (SELECT invoice_id, sum(amount_minor) AS minor FROM billing.settlement GROUP BY invoice_id) s ON s.invoice_id = i.id
    LEFT JOIN (SELECT credits_id, sum(total_minor) AS minor FROM billing.invoice WHERE credits_id IS NOT NULL GROUP BY credits_id) c ON c.credits_id = i.id
  WHERE i.kind = 'invoice' AND i.total_minor - coalesce(s.minor, 0) - coalesce(c.minor, 0) > 0;

CREATE FUNCTION billing.keep_open(the_invoice uuid, open bigint) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF open > 0 THEN
    INSERT INTO billing.open_invoice AS o
      SELECT i.id, open, i.club_id, i.account_id, i.currency, i.issued_on, billing.next_due(i.id, open, i.due_on) FROM billing.invoice i WHERE i.id = the_invoice
      ON CONFLICT (id) DO UPDATE SET (open_minor, club_id, account_id, currency, issued_on, due_on)
        = (excluded.open_minor, excluded.club_id, excluded.account_id, excluded.currency, excluded.issued_on, excluded.due_on)
      WHERE (o.*) IS DISTINCT FROM (excluded.*);
  ELSE
    DELETE FROM billing.open_invoice WHERE id = the_invoice;
  END IF;
END $$;

-- Two people who were one take their invoices along, and nothing about what is open changes then.
CREATE FUNCTION billing.open_moved() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE billing.open_invoice o SET account_id = NEW.account_id, issued_on = NEW.issued_on, due_on = billing.next_due(o.id, o.open_minor, NEW.due_on) WHERE o.id = NEW.id;
  RETURN NULL;
END $$;
CREATE TRIGGER invoice_moved AFTER UPDATE OF account_id, issued_on, due_on ON billing.invoice FOR EACH ROW EXECUTE FUNCTION billing.open_moved();

-- Parts are agreed after the bill, all of them in one step, so the day is read when that step is saved.
CREATE FUNCTION billing.open_in_parts() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE the_invoice uuid := (SELECT invoice_id FROM billing.installment_plan WHERE id = NEW.plan_id);
BEGIN
  PERFORM 1 FROM billing.invoice WHERE id = the_invoice FOR UPDATE;
  UPDATE billing.open_invoice o SET due_on = billing.next_due(o.id, o.open_minor, i.due_on) FROM billing.invoice i WHERE i.id = o.id AND o.id = the_invoice;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER open_in_parts AFTER INSERT ON billing.installment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
  WHEN (NEW.position = 1) EXECUTE FUNCTION billing.open_in_parts();

-- As before, and what it found is kept. The invoice is held, so of two changes at once the later one sees both.
CREATE OR REPLACE FUNCTION billing.invoice_not_overpaid() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE the_invoice uuid; open bigint; total bigint;
BEGIN
  IF TG_TABLE_NAME = 'invoice' THEN the_invoice := coalesce(NEW.credits_id, NEW.id); ELSE the_invoice := NEW.invoice_id; END IF;
  PERFORM 1 FROM billing.invoice WHERE id = the_invoice FOR UPDATE;
  SELECT s.open_minor, s.total_minor INTO open, total FROM billing.invoice_standing s WHERE s.id = the_invoice;
  IF open < 0 OR open > total THEN
    RAISE EXCEPTION 'invoice % would be settled for more than it is', the_invoice;
  END IF;
  PERFORM billing.keep_open(the_invoice, open);
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER invoice_open AFTER INSERT ON billing.invoice DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
  WHEN (NEW.kind = 'invoice') EXECUTE FUNCTION billing.invoice_not_overpaid();

-- Puts right what differs at a club, and says for which invoices, what was kept as open, what is open, and which values differed.
CREATE FUNCTION billing.mend_open(club uuid) RETURNS TABLE (bill uuid, kept bigint, open bigint, differs text[]) LANGUAGE plpgsql AS $$
DECLARE was jsonb; is_now jsonb;
BEGIN
  FOR bill IN SELECT coalesce(s.id, o.id) FROM (SELECT * FROM billing.to_open t WHERE t.club_id = club) s
    FULL JOIN (SELECT * FROM billing.open_invoice k WHERE k.club_id = club) o ON o.id = s.id WHERE (s.*) IS DISTINCT FROM (o.*) ORDER BY 1
  LOOP
    PERFORM 1 FROM billing.invoice i WHERE i.id = bill FOR UPDATE;
    was := (SELECT to_jsonb(o) FROM billing.open_invoice o WHERE o.id = bill);
    is_now := (SELECT to_jsonb(s) FROM billing.to_open s WHERE s.id = bill);
    IF was IS DISTINCT FROM is_now THEN
      kept := coalesce((was ->> 'open_minor')::bigint, 0);
      open := coalesce((is_now ->> 'open_minor')::bigint, 0);
      differs := ARRAY(SELECT k FROM jsonb_object_keys(coalesce(is_now, was)) k WHERE was -> k IS DISTINCT FROM is_now -> k ORDER BY k);
      PERFORM billing.keep_open(bill, open);
      RETURN NEXT;
    END IF;
  END LOOP;
END $$;

-- A new column is not measured by itself, and until then the database takes nearly every invoice for written off.
ANALYZE billing.invoice (written_off_minor);
ANALYZE billing.open_invoice;
