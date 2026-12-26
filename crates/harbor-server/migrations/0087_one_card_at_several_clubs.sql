-- A payer can have the same stored card or bank account at several clubs that collect through the same account at the
-- provider. Each club keeps a row of its own for it.

ALTER TABLE billing.payment_method DROP CONSTRAINT payment_method_provider_token_ref_key;
CREATE INDEX payment_method_token ON billing.payment_method (provider, token_ref);
CREATE INDEX payment_method_id ON billing.payment (method_id, created_at DESC) WHERE method_id IS NOT NULL;

-- Where a club collects: the key and the merchant account. Empty while nothing is switched on for it.
CREATE FUNCTION billing.place(club uuid, at text, way text) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT jsonb_build_array(v.provider, v.key_name, v.settings ->> 'merchant_account')::text FROM billing.provider_account v
    WHERE v.club_id = club AND v.provider = at AND v.state = 'on' AND way = ANY (v.kinds));
END $$;

-- the place where it is known to work: it was found or stored there, or was paid with
ALTER TABLE billing.payment_method ADD COLUMN works_at text;
UPDATE billing.payment_method m SET works_at = billing.place(a.club_id, m.provider, m.kind) FROM billing.account a WHERE a.id = m.account_id AND m.ended_at IS NULL AND m.proof = 'matched';

-- One way to pay as each club has it.
CREATE FUNCTION billing.same_card(method uuid) RETURNS uuid[] LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT array_agg(o.id) FROM billing.payment_method m JOIN billing.payment_method o ON o.provider = m.provider AND o.token_ref = m.token_ref WHERE m.id = method);
END $$;

-- It is good only where it was stored. While two clubs with the same one collect in different places, only the one where
-- it is known to work may charge it.
CREATE FUNCTION billing.stored_elsewhere(m billing.payment_method) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
DECLARE here text; club uuid;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM billing.payment_method o WHERE o.provider = m.provider AND o.token_ref = m.token_ref AND o.id <> m.id AND o.ended_at IS NULL) THEN
    RETURN false;
  END IF;
  SELECT a.club_id INTO club FROM billing.account a WHERE a.id = m.account_id;
  here := billing.place(club, m.provider, m.kind);
  RETURN here IS NOT NULL AND m.works_at IS DISTINCT FROM here
    AND NOT EXISTS (SELECT 1 FROM billing.provider_account v WHERE v.club_id = club AND v.provider = m.provider AND v.state = 'on' AND v.settings ->> 'merchant_account' = m.merchant_account)
    AND EXISTS (SELECT 1 FROM billing.payment_method o JOIN billing.account b ON b.id = o.account_id
      WHERE o.provider = m.provider AND o.token_ref = m.token_ref AND o.id <> m.id AND o.ended_at IS NULL AND billing.place(b.club_id, o.provider, o.kind) <> here);
END $$;

-- Two rows hold the same one only for one payer, at two clubs, in one place. Whoever writes one waits for others that write
-- the same, in one order. What a bank or a payer ended has ended for a new row too.
CREATE FUNCTION billing.one_payer_of_a_card() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE changed uuid[];
BEGIN
  IF TG_OP = 'INSERT' THEN
    SELECT array_agg(c.id) INTO changed FROM came c;
  ELSE
    SELECT array_agg(c.id) INTO changed FROM came c JOIN was w ON w.id = c.id
      WHERE (c.provider, c.token_ref, c.account_id) IS DISTINCT FROM (w.provider, w.token_ref, w.account_id);
  END IF;
  IF changed IS NULL THEN
    RETURN NULL;
  END IF;
  PERFORM pg_advisory_xact_lock(7710087, x.n) FROM (SELECT DISTINCT hashtext(c.provider || ' ' || c.token_ref) & 255 AS n FROM came c WHERE c.id = ANY (changed) ORDER BY 1) x;
  IF EXISTS (
    SELECT 1 FROM billing.payment_method m JOIN billing.payment_method o ON o.provider = m.provider AND o.token_ref = m.token_ref AND o.id <> m.id
      JOIN billing.account a ON a.id = m.account_id JOIN billing.account b ON b.id = o.account_id
    WHERE m.id = ANY (changed) AND (m.provider = 'demo' OR a.club_id = b.club_id OR (a.person_id, a.company_id) IS DISTINCT FROM (b.person_id, b.company_id))) THEN
    RAISE unique_violation USING CONSTRAINT = 'one_payer_of_a_card', MESSAGE = 'this way to pay is stored for somebody else or twice at one club';
  END IF;
  IF EXISTS (
    SELECT 1 FROM billing.payment_method m JOIN billing.payment_method o ON o.provider = m.provider AND o.token_ref = m.token_ref AND o.id <> m.id AND o.ended_at IS NULL
      JOIN billing.account a ON a.id = m.account_id JOIN billing.account b ON b.id = o.account_id
    WHERE m.id = ANY (changed) AND m.ended_at IS NULL AND (o.merchant_account <> m.merchant_account OR billing.place(a.club_id, m.provider, m.kind) <> billing.place(b.club_id, o.provider, o.kind))) THEN
    RAISE unique_violation USING CONSTRAINT = 'one_place_of_a_card', MESSAGE = 'this way to pay is stored in another account at the provider';
  END IF;
  UPDATE billing.payment_method m SET finished = o.finished, finished_cause = o.finished_cause
    FROM (SELECT DISTINCT ON (x.provider, x.token_ref) x.* FROM billing.payment_method x WHERE x.finished IS NOT NULL ORDER BY x.provider, x.token_ref, x.finished = 'stop' DESC) o
    WHERE m.id = ANY (changed) AND m.finished IS NULL AND o.provider = m.provider AND o.token_ref = m.token_ref;
  RETURN NULL;
END $$;
CREATE TRIGGER one_payer_came AFTER INSERT ON billing.payment_method REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.one_payer_of_a_card();
CREATE TRIGGER one_payer_changed AFTER UPDATE ON billing.payment_method REFERENCING OLD TABLE AS was NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.one_payer_of_a_card();

-- What waits for a person holds the card at every club. A payment somebody let go of holds its own payer.
CREATE FUNCTION billing.waits_here(payer uuid, method uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = method AND f.next = 'person' AND f.lifted_at IS NULL)
    OR EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = payer AND f.code = 'let_go' AND f.next = 'person' AND f.lifted_at IS NULL);
END $$;
CREATE OR REPLACE FUNCTION billing.waits_for_person(payer uuid, method uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN billing.waits_here(payer, method)
    OR EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = ANY (billing.same_card(method)) AND f.next = 'person' AND f.code <> 'let_go' AND f.lifted_at IS NULL);
END $$;

-- The limits count the card and not the club.
CREATE OR REPLACE FUNCTION billing.overtaken(payer uuid, method uuid, asked_for text, actor jsonb, asked_at timestamptz) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF method IS NULL OR NOT billing.waits_for_person(payer, method) THEN
    RETURN false;
  END IF;
  RETURN NOT coalesce(billing.by_a_person(asked_for) AND actor ->> 'kind' = 'staff' AND asked_at > (
    SELECT max(coalesce(f.waits_since, 'infinity')) FROM billing.payment_failure f
    WHERE f.next = 'person' AND f.lifted_at IS NULL AND (f.method_id = method OR (f.account_id = payer AND f.code = 'let_go') OR (f.method_id = ANY (billing.same_card(method)) AND f.code <> 'let_go'))), false);
END $$;

CREATE OR REPLACE FUNCTION billing.why_not(payer uuid, method uuid, asked_for text) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE m billing.payment_method; first billing.payment; same uuid[] := billing.same_card(method);
BEGIN
  IF EXISTS (SELECT 1 FROM billing.unread_failure u WHERE u.method_id = ANY (same)) THEN
    RETURN 'unread';
  END IF;
  SELECT * INTO m FROM billing.payment_method x WHERE x.id = method;
  IF m.finished IS NOT NULL THEN
    RETURN m.finished;
  END IF;
  IF NOT billing.by_a_person(asked_for) AND billing.waits_for_person(payer, method) THEN
    RETURN CASE WHEN billing.waits_here(payer, method) THEN 'person' ELSE 'other_club' END;
  END IF;
  IF NOT billing.by_a_person(asked_for) AND billing.paid_there(payer) THEN
    RETURN 'there';
  END IF;
  IF EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = ANY (same) AND f.next = 'rest' AND f.created_at > now() - interval '30 days') THEN
    RETURN 'rest';
  END IF;
  IF m.kind = 'card' THEN
    IF (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id
        WHERE f.method_id = ANY (same) AND f.kind = 'declined' AND f.next <> 'nobodys_fault' AND p.created_at > now() - interval '30 days') >= 6 THEN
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

-- What was declined at another club today is not tried here by itself either.
CREATE OR REPLACE FUNCTION billing.tried_today(payer uuid, method uuid, club uuid, asked_for text, item uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT NOT billing.by_a_person(asked_for) AND EXISTS (
    SELECT 1 FROM billing.payment p JOIN billing.account a ON a.id = p.account_id WHERE a.id <> payer AND p.method_id = ANY (billing.same_card(method)) AND p.state = 'declined'
      AND (coalesce(p.settled_at, p.created_at) AT TIME ZONE (SELECT time_zone FROM platform.club WHERE id = a.club_id))::date = billing.today(a.club_id)
    UNION ALL SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.method_id = method AND p.tried_on = billing.today(club)
      AND (asked_for <> 'run' OR p.cause <> 'run' OR p.state <> 'paid' OR EXISTS (SELECT 1 FROM billing.run_item WHERE id = item AND held_back)))
$$;

CREATE OR REPLACE FUNCTION billing.cannot_charge(payer uuid, way uuid, asked_for text) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT CASE WHEN m.id IS NULL THEN 'none' WHEN o.id IS NULL THEN 'off'
      WHEN m.merchant_account <> o.settings ->> 'merchant_account' THEN 'elsewhere'
      WHEN billing.stored_elsewhere(m) THEN 'elsewhere'
      ELSE billing.why_not(a.id, m.id, asked_for) END
    FROM billing.account a
      LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.ended_at IS NULL AND CASE WHEN way IS NULL THEN m.is_default ELSE m.id = way END
      LEFT JOIN billing.provider_account o ON o.club_id = a.club_id AND o.provider = m.provider AND o.state = 'on' AND m.kind = ANY (o.kinds)
    WHERE a.id = payer);
END $$;

CREATE OR REPLACE FUNCTION billing.sure_until(d billing.debt_case) RETURNS timestamptz LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN CASE
    WHEN EXISTS (SELECT 1 FROM billing.old_payment o WHERE (o.account_id = d.account_id OR (o.account_id IS NULL AND o.id IN (SELECT f.old_payment_id FROM billing.old_payment_fits f WHERE f.account_id = d.account_id)))
      AND o.heard_by = 'notice' AND o.decided_at IS NULL) THEN '-infinity'
    ELSE coalesce((
      SELECT min(x.at) + interval '30 days' - interval '1 hour' FROM billing.payment_method m CROSS JOIN LATERAL (
          SELECT f.created_at AS at FROM billing.payment_failure f WHERE f.method_id = ANY (billing.same_card(m.id))
          UNION ALL SELECT p.created_at FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE f.method_id = ANY (billing.same_card(m.id))
          UNION ALL SELECT p.created_at FROM billing.payment p WHERE p.id = billing.first_try(d.account_id, m.id)) x
      WHERE m.account_id = d.account_id AND m.is_default AND m.ended_at IS NULL AND x.at > now() - interval '30 days'
        AND (m.kind <> 'card' OR billing.cannot_charge(d.account_id, NULL, 'retry') = 'rest')), 'infinity')
  END;
END $$;

-- News about a card is news for the payer at every club that has it.
CREATE OR REPLACE FUNCTION billing.owing_came_payment_failure() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(billing.owing_with_card(ARRAY(SELECT account_id FROM came), ARRAY(SELECT method_id FROM came WHERE method_id IS NOT NULL)));
  RETURN NULL;
END $$;
CREATE OR REPLACE FUNCTION billing.owing_changed_payment_failure() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(billing.owing_with_card(array_agg(x.account_id), array_agg(x.method_id) FILTER (WHERE x.method_id IS NOT NULL)))
    FROM came c JOIN was w ON w.id = c.id CROSS JOIN LATERAL (VALUES (c.account_id, c.method_id), (w.account_id, w.method_id)) x (account_id, method_id)
    WHERE (c.account_id, c.payment_id, c.method_id, c.kind, c.code, c.next, c.lifted_at, c.lifted_by, c.created_at)
      IS DISTINCT FROM (w.account_id, w.payment_id, w.method_id, w.kind, w.code, w.next, w.lifted_at, w.lifted_by, w.created_at)
    HAVING count(*) > 0;
  RETURN NULL;
END $$;
CREATE FUNCTION billing.owing_with_card(payers uuid[], methods uuid[]) RETURNS uuid[] LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT array_agg(DISTINCT d.account_id) FROM (
      SELECT unnest(payers) UNION SELECT m.account_id FROM billing.payment_method m WHERE m.id = ANY (methods)
      UNION SELECT o.account_id FROM billing.payment_method m JOIN billing.payment_method o ON o.provider = m.provider AND o.token_ref = m.token_ref WHERE m.id = ANY (methods)) x (id)
    JOIN billing.debt_case d ON d.account_id = x.id AND d.state = 'open');
END $$;

-- Another reference makes it another card, also for whoever shared the one it was.
CREATE FUNCTION billing.owing_other_reference() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(array_agg(DISTINCT d.account_id))
    FROM came c JOIN was w ON w.id = c.id JOIN billing.payment_method o ON (o.provider, o.token_ref) IN ((c.provider, c.token_ref), (w.provider, w.token_ref))
      JOIN billing.debt_case d ON d.account_id = o.account_id AND d.state = 'open'
    WHERE (c.provider, c.token_ref, c.works_at) IS DISTINCT FROM (w.provider, w.token_ref, w.works_at) HAVING count(*) > 0;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_other_reference AFTER UPDATE ON billing.payment_method REFERENCING OLD TABLE AS was NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_other_reference();

-- A club that collects somewhere else changes what holds for the cards it shares with others.
CREATE FUNCTION billing.owing_place_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.owing_rules AS r (club_id, number, done)
    SELECT DISTINCT b.club_id, 1, 0 FROM billing.account a JOIN billing.payment_method m ON m.account_id = a.id AND m.provider = NEW.provider
      JOIN billing.payment_method o ON o.provider = m.provider AND o.token_ref = m.token_ref AND o.id <> m.id JOIN billing.account b ON b.id = o.account_id
    WHERE a.club_id = NEW.club_id ORDER BY 1
    ON CONFLICT (club_id) DO UPDATE SET number = r.number + 1;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_place AFTER INSERT ON billing.provider_account FOR EACH ROW EXECUTE FUNCTION billing.owing_place_changed();
CREATE TRIGGER owing_place_after AFTER UPDATE ON billing.provider_account FOR EACH ROW
  WHEN ((OLD.provider, OLD.key_name, OLD.state, OLD.kinds, OLD.settings) IS DISTINCT FROM (NEW.provider, NEW.key_name, NEW.state, NEW.kinds, NEW.settings))
  EXECUTE FUNCTION billing.owing_place_changed();
