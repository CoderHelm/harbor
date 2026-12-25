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
CREATE TABLE billing.open_invoice (
  invoice_id uuid PRIMARY KEY REFERENCES billing.invoice (id),
  open_minor bigint NOT NULL CHECK (open_minor > 0)
);
INSERT INTO billing.open_invoice
  SELECT i.id, i.total_minor - coalesce(s.minor, 0) - coalesce(c.minor, 0) FROM billing.invoice i
    LEFT JOIN (SELECT invoice_id, sum(amount_minor) AS minor FROM billing.settlement GROUP BY invoice_id) s ON s.invoice_id = i.id
    LEFT JOIN (SELECT credits_id, sum(total_minor) AS minor FROM billing.invoice WHERE credits_id IS NOT NULL GROUP BY credits_id) c ON c.credits_id = i.id
  WHERE i.kind = 'invoice' AND i.total_minor - coalesce(s.minor, 0) - coalesce(c.minor, 0) > 0;

CREATE FUNCTION billing.keep_open(the_invoice uuid, open bigint) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF open > 0 THEN
    INSERT INTO billing.open_invoice AS o VALUES (the_invoice, open) ON CONFLICT (invoice_id) DO UPDATE SET open_minor = excluded.open_minor WHERE o.open_minor <> excluded.open_minor;
  ELSE
    DELETE FROM billing.open_invoice WHERE invoice_id = the_invoice;
  END IF;
END $$;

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

-- Puts right what differs at a club, and says for which invoices, what was kept and what is open.
CREATE FUNCTION billing.mend_open(club uuid) RETURNS TABLE (bill uuid, kept bigint, open bigint) LANGUAGE plpgsql AS $$
BEGIN
  FOR bill IN SELECT s.id FROM billing.invoice_standing s LEFT JOIN billing.open_invoice o ON o.invoice_id = s.id
    WHERE s.club_id = club AND s.open_minor <> coalesce(o.open_minor, 0) ORDER BY s.id
  LOOP
    PERFORM 1 FROM billing.invoice i WHERE i.id = bill FOR UPDATE;
    SELECT s.open_minor, coalesce(o.open_minor, 0) INTO open, kept FROM billing.invoice_standing s LEFT JOIN billing.open_invoice o ON o.invoice_id = s.id WHERE s.id = bill;
    IF open <> kept THEN
      PERFORM billing.keep_open(bill, open);
      RETURN NEXT;
    END IF;
  END LOOP;
END $$;

-- A new column is not measured by itself, and until then the database takes nearly every invoice for written off.
ANALYZE billing.invoice (written_off_minor);
ANALYZE billing.open_invoice;
