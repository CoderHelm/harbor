-- A charge stops when something becomes known after it was asked for. Only a person who asked for it later can have meant it.

-- What a person asks for or pays. Whatever is not named here is taken for something Harbor does by itself, so a new
-- cause waits for a person until somebody decides otherwise.
CREATE FUNCTION billing.by_a_person(cause text) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
  SELECT coalesce(cause IN ('staff', 'deposit', 'desk', 'link', 'history'), false)
$$;

-- since when a failure waits for a person. The same news told again does not move it, and other news does
ALTER TABLE billing.payment_failure ADD COLUMN waits_since timestamptz;
UPDATE billing.payment_failure SET waits_since = updated_at WHERE next = 'person' AND lifted_at IS NULL;

-- By the clock and not by the start of the transaction: a charge that was asked for while the news waited for its
-- payer has to count as asked for before it.
CREATE FUNCTION billing.begins_to_wait() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' OR OLD.next <> 'person' OR OLD.lifted_at IS NOT NULL OR (OLD.kind, OLD.cause) IS DISTINCT FROM (NEW.kind, NEW.cause) THEN
    NEW.waits_since := clock_timestamp();
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER begins_to_wait BEFORE INSERT OR UPDATE ON billing.payment_failure FOR EACH ROW WHEN (NEW.next = 'person' AND NEW.lifted_at IS NULL)
  EXECUTE FUNCTION billing.begins_to_wait();

-- Whether something waits for a person that whoever asked for a charge could not know of. What waits is only ever said by
-- billing.waits_for_person, and without a time for it nobody knew. A key and Harbor itself never know. A payer at a card
-- reader or on a page is there and pays.
CREATE FUNCTION billing.overtaken(payer uuid, method uuid, asked_for text, actor jsonb, asked_at timestamptz) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF method IS NULL OR NOT billing.waits_for_person(payer, method) THEN
    RETURN false;
  END IF;
  RETURN NOT coalesce(billing.by_a_person(asked_for) AND actor ->> 'kind' = 'staff' AND asked_at > (
    SELECT max(coalesce(f.waits_since, 'infinity')) FROM billing.payment_failure f
    WHERE f.next = 'person' AND f.lifted_at IS NULL AND (f.method_id = method OR (f.account_id = payer AND f.code = 'let_go'))), false);
END $$;

-- The same as before, with billing.by_a_person in place of a list of what Harbor does by itself.
CREATE OR REPLACE FUNCTION billing.why_not(payer uuid, method uuid, asked_for text) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE m billing.payment_method; first billing.payment;
BEGIN
  IF EXISTS (SELECT 1 FROM billing.unread_failure u WHERE u.account_id = payer AND u.method_id = method) THEN
    RETURN 'unread';
  END IF;
  SELECT * INTO m FROM billing.payment_method x WHERE x.id = method;
  IF m.finished IS NOT NULL THEN
    RETURN m.finished;
  END IF;
  IF NOT billing.by_a_person(asked_for) AND billing.waits_for_person(payer, method) THEN
    RETURN 'person';
  END IF;
  IF NOT billing.by_a_person(asked_for) AND billing.paid_there(payer) THEN
    RETURN 'there';
  END IF;
  IF EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = method AND f.next = 'rest' AND f.created_at > now() - interval '30 days') THEN
    RETURN 'rest';
  END IF;
  IF m.kind = 'card' THEN
    IF (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id
        WHERE f.method_id = method AND f.kind = 'declined' AND f.next <> 'nobodys_fault' AND p.created_at > now() - interval '30 days') >= 6 THEN
      RETURN 'rest';
    END IF;
  ELSIF asked_for <> 'run' THEN
    SELECT * INTO first FROM billing.payment x WHERE x.id = billing.first_try(payer, method);
    IF first.created_at < now() - interval '30 days' OR (SELECT count(*) FROM billing.payment p WHERE p.retry_of = first.id AND p.state <> 'missed') >= 2 THEN
      RETURN 'bank_limit';
    END IF;
  END IF;
  IF asked_for = 'retry' AND 'link' = (SELECT f.next FROM billing.debt_case d JOIN billing.payment_failure f ON f.account_id = d.account_id AND f.created_at >= d.created_at
      WHERE d.account_id = payer AND d.state = 'open' AND f.method_id = method ORDER BY f.created_at DESC, f.id DESC LIMIT 1) THEN
    RETURN 'link';
  END IF;
  RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION billing.tried_today(payer uuid, method uuid, club uuid, asked_for text, item uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT NOT billing.by_a_person(asked_for) AND EXISTS (
    SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.method_id = method AND p.tried_on = billing.today(club)
      AND (asked_for <> 'run' OR p.cause <> 'run' OR p.state <> 'paid' OR EXISTS (SELECT 1 FROM billing.run_item WHERE id = item AND held_back)))
$$;

-- It also refuses what was asked for while the news was being written down.
CREATE OR REPLACE FUNCTION billing.within_the_limits() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF billing.why_not(NEW.account_id, NEW.method_id, NEW.cause) IS NOT NULL
    OR billing.overtaken(NEW.account_id, NEW.method_id, NEW.cause, NEW.actor, NEW.created_at)
    OR billing.tried_today(NEW.account_id, NEW.method_id, NEW.club_id, NEW.cause, NEW.run_item_id) THEN
    RETURN NULL;
  END IF;
  IF NOT billing.by_a_person(NEW.cause) THEN
    NEW.tried_on := billing.today(NEW.club_id);
  END IF;
  IF NEW.cause <> 'run' THEN
    NEW.retry_of := billing.first_try(NEW.account_id, NEW.method_id);
  END IF;
  RETURN NEW;
END $$;
