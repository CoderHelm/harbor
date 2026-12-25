-- What was written off of an invoice stands on it, so that those invoices are found among all without reading every write off
-- there ever was. It only shows: what is open is still worked out from the settlements.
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
