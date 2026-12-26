-- Who owes, kept ready for lists and counts. A row is written with the change it follows from. Nothing here says what
-- may be charged: that is asked of the ledger and of the functions this is made with.

-- The same questions as before in functions that keep how they are read, because lists and runs ask them for each payer.
-- waits_for_person is written so that it finds the failures of a card and of a payer without reading the others.
CREATE OR REPLACE FUNCTION billing.waits_for_person(payer uuid, method uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = method AND f.next = 'person' AND f.lifted_at IS NULL)
    OR EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = payer AND f.code = 'let_go' AND f.next = 'person' AND f.lifted_at IS NULL);
END $$;
CREATE OR REPLACE FUNCTION billing.paid_there(payer uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.old_payment p WHERE p.account_id = payer AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p));
END $$;
CREATE OR REPLACE FUNCTION billing.cannot_charge(payer uuid, way uuid, asked_for text) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT CASE WHEN m.id IS NULL THEN 'none' WHEN o.id IS NULL THEN 'off'
      WHEN m.merchant_account <> o.settings ->> 'merchant_account' THEN 'elsewhere'
      ELSE billing.why_not(a.id, m.id, asked_for) END
    FROM billing.account a
      LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.ended_at IS NULL AND CASE WHEN way IS NULL THEN m.is_default ELSE m.id = way END
      LEFT JOIN billing.provider_account o ON o.club_id = a.club_id AND o.provider = m.provider AND o.state = 'on' AND m.kind = ANY (o.kinds)
    WHERE a.id = payer);
END $$;
-- Why a payer cannot be charged takes the longest to find out, so whoever needs it for several questions asks once and
-- gives it as `why`.
CREATE FUNCTION billing.try_allowed(payer uuid, why text) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN why IS NULL AND EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = payer AND f.next IN ('person', 'stop') AND f.lifted_by ->> 'kind' <> 'harbor'
      AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.tried_on IS NOT NULL AND p.created_at > f.lifted_at))
    AND EXISTS (SELECT 1 FROM billing.account a WHERE a.id = payer AND a.collect = 'charge');
END $$;
CREATE OR REPLACE FUNCTION billing.try_allowed(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT billing.try_allowed(payer, billing.cannot_charge(payer, NULL, 'retry'))
$$;
CREATE FUNCTION billing.not_tried(d billing.debt_case, why text) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT why FROM billing.account a WHERE a.id = d.account_id AND a.collect = 'charge' AND d.promised_on IS NULL
    AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = a.id AND p.state IN ('sent', 'unknown', 'pending')));
END $$;
CREATE OR REPLACE FUNCTION billing.not_tried(d billing.debt_case) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT billing.not_tried(d, billing.cannot_charge(d.account_id, NULL, 'retry'))
$$;
CREATE FUNCTION billing.needs_person(d billing.debt_case, why text) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = d.account_id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop'))
    OR billing.not_tried(d, why) IS NOT NULL
    OR (NOT billing.try_allowed(d.account_id, why) AND (d.promises_broken > 0
      OR EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.action = 'person')
      OR (d.promised_on IS NULL AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending'))
        AND NOT EXISTS (SELECT 1 FROM billing.steps_left(d)))));
END $$;
CREATE OR REPLACE FUNCTION billing.needs_person(d billing.debt_case) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT billing.needs_person(d, billing.cannot_charge(d.account_id, NULL, 'retry'))
$$;

CREATE OR REPLACE FUNCTION billing.first_try(payer uuid, method uuid) RETURNS uuid LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT r.id FROM billing.debt_case d JOIN billing.payment_failure f ON f.account_id = d.account_id AND f.created_at >= d.created_at
      JOIN billing.payment p ON p.id = f.payment_id JOIN billing.payment r ON r.id = coalesce(p.retry_of, p.id)
    WHERE d.account_id = payer AND d.state = 'open' AND f.method_id = method AND f.next = 'again'
    ORDER BY r.created_at LIMIT 1);
END $$;
CREATE OR REPLACE FUNCTION billing.last_failure(payer uuid, since timestamptz) RETURNS billing.payment_failure LANGUAGE plpgsql STABLE AS $$
DECLARE found billing.payment_failure;
BEGIN
  SELECT f.* INTO found FROM billing.payment_failure f WHERE f.account_id = payer AND (f.updated_at >= since - interval '1 minute' OR (f.lifted_at IS NULL AND f.next IN ('person', 'stop')))
    ORDER BY f.lifted_at IS NULL AND f.next IN ('person', 'stop') DESC, f.updated_at DESC, f.id DESC LIMIT 1;
  RETURN found;
END $$;
CREATE OR REPLACE FUNCTION billing.late(invoice uuid, before date) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT CASE WHEN p.id IS NULL THEN CASE WHEN i.due_on < before THEN i.open_minor ELSE 0 END
      ELSE greatest(0, (SELECT coalesce(sum(t.amount_minor), 0) FROM billing.installment t WHERE t.plan_id = p.id AND t.due_on < before) - (p.total_minor - i.open_minor))::bigint END
    FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.id = invoice);
END $$;
CREATE OR REPLACE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT greatest(0, least(o.owes, o.owes - s.open + s.late - l.later))::bigint
    FROM (SELECT coalesce(sum(e.amount_minor), 0) AS owes FROM billing.ledger_entry e WHERE e.account_id = account AND e.ledger_code = 'receivable') o,
      (SELECT coalesce(sum(i.open_minor), 0) AS open, coalesce(sum(billing.late(i.id, before)), 0) AS late FROM billing.invoice_standing i WHERE i.account_id = account AND i.open_minor > 0) s,
      (SELECT coalesce(sum(i.open_minor), 0) AS later FROM billing.old_invoice i WHERE i.account_id = account AND i.open_minor > 0 AND i.due_on >= before) l);
END $$;

-- What became of the last card or bank payment. 'returned' when it was paid and the money was taken back.
CREATE FUNCTION billing.last_try(payer uuid) RETURNS TABLE (state text, text text, created_at timestamptz) LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN b.reason IS NULL THEN p.state ELSE 'returned' END, coalesce(nullif(b.reason, ''), p.decline_text), p.created_at FROM billing.payment p
    LEFT JOIN LATERAL (SELECT coalesce(x.reason, '') AS reason FROM billing.dispute x WHERE x.payment_id = p.id AND x.state = 'lost' ORDER BY x.id DESC LIMIT 1) b ON true
  WHERE p.account_id = payer AND p.how IN ('card', 'bank') AND p.cause <> 'history' ORDER BY p.id DESC LIMIT 1
$$;

-- Counts the changes to a club's steps, providers and time zone. They are about all its payers at once, so their rows are
-- worked out again bit by bit. `done` is the number that all of them have.
CREATE TABLE billing.owing_rules (
  club_id uuid PRIMARY KEY REFERENCES platform.club (id),
  number  bigint NOT NULL,
  done    bigint NOT NULL
);

-- No link to the account, because joining two people moves every row that has one.
CREATE TABLE billing.owing (
  account_id   uuid PRIMARY KEY,
  club_id      uuid NOT NULL,
  currency     char(3) NOT NULL,
  person_id    uuid,
  company_id   uuid,
  -- the name in small letters, to sort and search by
  payer        text,
  open_minor   bigint NOT NULL DEFAULT 0,
  -- the usual way to pay can be used up to this day. Empty when there is none
  method_until date,
  -- the last payment of an open debt was declined
  declined     boolean NOT NULL DEFAULT false,
  needs_person boolean NOT NULL DEFAULT false,
  -- needs_person has to be asked again from then on, or when the number of the club is another one
  sure_until   timestamptz NOT NULL DEFAULT 'infinity',
  rules        bigint NOT NULL DEFAULT 0
);
CREATE INDEX owing_club ON billing.owing (club_id) WHERE open_minor > 0;
CREATE INDEX owing_person ON billing.owing (person_id);
CREATE INDEX owing_company ON billing.owing (company_id);
CREATE INDEX owing_sure ON billing.owing (sure_until) WHERE sure_until < 'infinity';

-- Until when billing.needs_person says the same without a change. Only the limits of 30 days end by themselves. What
-- another system took is asked again each time the work goes round. An hour early, for days that are not 24 hours long.
CREATE FUNCTION billing.sure_until(d billing.debt_case) RETURNS timestamptz LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN CASE
    WHEN EXISTS (SELECT 1 FROM billing.old_payment o WHERE o.account_id = d.account_id AND o.heard_by = 'notice' AND o.decided_at IS NULL) THEN '-infinity'
    ELSE coalesce((
      SELECT min(x.at) + interval '30 days' - interval '1 hour' FROM billing.payment_method m CROSS JOIN LATERAL (
          SELECT f.created_at AS at FROM billing.payment_failure f WHERE f.method_id = m.id
          UNION ALL SELECT p.created_at FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE f.method_id = m.id
          UNION ALL SELECT p.created_at FROM billing.payment p WHERE p.id = billing.first_try(d.account_id, m.id)) x
      WHERE m.account_id = d.account_id AND m.is_default AND m.ended_at IS NULL AND x.at > now() - interval '30 days'
        AND (m.kind <> 'card' OR billing.cannot_charge(d.account_id, NULL, 'retry') = 'rest')), 'infinity')
  END;
END $$;

-- What the rows of some payers have to say now.
CREATE FUNCTION billing.owing_now(payers uuid[]) RETURNS SETOF billing.owing LANGUAGE sql STABLE AS $$
  SELECT a.id, a.club_id, a.currency, a.person_id, a.company_id,
    lower(coalesce((SELECT p.first_name || ' ' || p.last_name FROM people.person p WHERE p.id = a.person_id), (SELECT k.name FROM people.company k WHERE k.id = a.company_id))), o.minor,
    (SELECT coalesce(m.expires_on, 'infinity') FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default AND m.ended_at IS NULL),
    d.id IS NOT NULL AND coalesce((SELECT l.state = 'declined' FROM billing.last_try(a.id) l), false),
    d.id IS NOT NULL AND billing.needs_person(d), CASE WHEN d.id IS NULL THEN 'infinity' ELSE billing.sure_until(d) END,
    coalesce((SELECT r.number FROM billing.owing_rules r WHERE r.club_id = a.club_id), 0)
  FROM billing.account a LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
    CROSS JOIN LATERAL (SELECT coalesce(sum(l.amount_minor), 0)::bigint AS minor FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable') o
  WHERE a.id = ANY (payers)
$$;

-- Writes them. The payer is held first, as for any change to what they owe, so that of two changes at once the later
-- one sees both. A name is changed with the person, who is not held here, so it is left as it is but to put it right.
CREATE FUNCTION billing.keep_owing(payers uuid[], mend boolean DEFAULT false) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE written bigint;
BEGIN
  IF payers IS NULL THEN
    RETURN 0;
  END IF;
  PERFORM 1 FROM billing.account a WHERE a.id = ANY (payers) ORDER BY a.id FOR NO KEY UPDATE;
  INSERT INTO billing.owing (account_id, club_id, currency) SELECT a.id, a.club_id, a.currency FROM billing.account a WHERE a.id = ANY (payers) ORDER BY a.id ON CONFLICT DO NOTHING;
  UPDATE billing.owing o SET (club_id, currency, person_id, company_id, payer, open_minor, method_until, declined, needs_person, sure_until, rules)
      = (n.club_id, n.currency, n.person_id, n.company_id,
        CASE WHEN mend OR o.payer IS NULL OR (o.person_id, o.company_id) IS DISTINCT FROM (n.person_id, n.company_id) THEN n.payer ELSE o.payer END, n.open_minor, n.method_until, n.declined, n.needs_person, n.sure_until, n.rules)
    FROM billing.owing_now(payers) n WHERE n.account_id = o.account_id AND (o.*) IS DISTINCT FROM (n.*);
  GET DIAGNOSTICS written = ROW_COUNT;
  RETURN written;
END $$;

-- The payers of a club of whom the kept row is not what the ledger and the functions say.
CREATE FUNCTION billing.owing_off(club uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT n.account_id FROM billing.owing_now(ARRAY(SELECT id FROM billing.account WHERE club_id = club)) n LEFT JOIN billing.owing o ON o.account_id = n.account_id
  WHERE CASE WHEN o.account_id IS NULL THEN n.open_minor <> 0 OR n.needs_person
    ELSE (o.club_id, o.currency, o.person_id, o.company_id, o.payer, o.open_minor, o.method_until, o.declined)
        IS DISTINCT FROM (n.club_id, n.currency, n.person_id, n.company_id, n.payer, n.open_minor, n.method_until, n.declined)
      OR (o.sure_until > now() AND o.rules = n.rules AND o.needs_person <> n.needs_person) END
$$;

-- What is posted moves the sum of a payer, and nothing else in the row depends on it.
CREATE FUNCTION billing.owing_posted() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payers uuid[]; sums bigint[]; found int;
BEGIN
  SELECT array_agg(x.account_id ORDER BY x.account_id), array_agg(x.minor ORDER BY x.account_id) INTO payers, sums
    FROM (SELECT account_id, sum(amount_minor)::bigint AS minor FROM came WHERE ledger_code = 'receivable' GROUP BY account_id) x WHERE x.account_id IS NOT NULL;
  IF payers IS NULL THEN
    RETURN NULL;
  END IF;
  -- Held for the same reason as in keep_owing. Whoever posts has them already.
  PERFORM 1 FROM billing.account a WHERE a.id = ANY (payers) ORDER BY a.id FOR NO KEY UPDATE;
  IF cardinality(payers) = 1 THEN
    UPDATE billing.owing SET open_minor = open_minor + sums[1] WHERE account_id = payers[1];
  ELSE
    UPDATE billing.owing o SET open_minor = o.open_minor + x.minor FROM unnest(payers, sums) x (id, minor) WHERE o.account_id = x.id;
  END IF;
  GET DIAGNOSTICS found = ROW_COUNT;
  IF found < cardinality(payers) THEN
    PERFORM billing.keep_owing(ARRAY(SELECT x.id FROM unnest(payers) x (id) WHERE NOT EXISTS (SELECT 1 FROM billing.owing o WHERE o.account_id = x.id)));
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_came AFTER INSERT ON billing.ledger_entry REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_posted();

-- For each table a function that finds the payers in the rows that came, and one that finds them in the rows of which one
-- of the columns is another one, as they are and as they were. Each is a function of its own, so that its plan is kept.
-- What became of payments counts only once there is a debt. Opening one holds the payer, and reads what is there then.
DO $$
DECLARE t record; body text := $f$CREATE FUNCTION billing.%I() RETURNS trigger LANGUAGE plpgsql AS $b$
DECLARE payers uuid[];
BEGIN
  SELECT array_agg(DISTINCT x.id) INTO payers FROM (%s) x (id) WHERE x.id IS NOT NULL;
  IF payers IS NOT NULL THEN
    PERFORM billing.keep_owing(payers);
  END IF;
  RETURN NULL;
END $b$ $f$;
BEGIN
  FOR t IN SELECT x.*, (SELECT format('(SELECT c.* %1$s UNION ALL SELECT w.* %1$s)', format('FROM came c JOIN was w ON w.id = c.id WHERE (%s) IS DISTINCT FROM (%s)', string_agg('c.' || y, ', '), string_agg('w.' || y, ', ')))
        FROM string_to_table(x.columns, ' ') y) AS changed FROM (VALUES
      ('debt_step_done', 'SELECT d.account_id FROM ROWS r JOIN billing.debt_case d ON d.id = r.case_id', NULL),
      ('payment', 'SELECT r.account_id FROM ROWS r JOIN billing.debt_case d ON d.account_id = r.account_id AND d.state = ''open''', 'account_id state how cause method_id tried_on created_at retry_of'),
      ('payment_failure', 'SELECT r.account_id FROM ROWS r JOIN billing.debt_case d ON d.account_id = r.account_id AND d.state = ''open'' UNION SELECT m.account_id FROM ROWS r JOIN billing.payment_method m ON m.id = r.method_id JOIN billing.debt_case d ON d.account_id = m.account_id AND d.state = ''open''',
        'account_id payment_id method_id kind code next lifted_at lifted_by created_at'),
      ('payment_method', 'SELECT r.account_id FROM ROWS r', 'account_id is_default ended_at expires_on kind provider merchant_account finished'),
      ('dispute', 'SELECT p.account_id FROM ROWS r JOIN billing.payment p ON p.id = r.payment_id JOIN billing.debt_case d ON d.account_id = p.account_id AND d.state = ''open''', 'payment_id state'),
      ('debt_case', 'SELECT r.account_id FROM ROWS r', 'account_id club_id state opened_on promised_on promises_broken created_at'),
      ('old_payment', 'SELECT r.account_id FROM ROWS r JOIN billing.debt_case d ON d.account_id = r.account_id AND d.state = ''open'' WHERE r.heard_by = ''notice''', 'account_id heard_by decided_at')) x (name, find, columns)
  LOOP
    EXECUTE format(body, 'owing_came_' || t.name, replace(t.find, 'ROWS', 'came'));
    EXECUTE format('CREATE TRIGGER owing_came AFTER INSERT ON billing.%I REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.%I()', t.name, 'owing_came_' || t.name);
    CONTINUE WHEN t.columns IS NULL;
    EXECUTE format(body, 'owing_changed_' || t.name, replace(t.find, 'ROWS', t.changed));
    EXECUTE format('CREATE TRIGGER owing_changed AFTER UPDATE ON billing.%I REFERENCING OLD TABLE AS was NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.%I()', t.name, 'owing_changed_' || t.name);
  END LOOP;
END $$;

-- A new account owes nothing, and most changes to one are about something else.
CREATE FUNCTION billing.owing_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(ARRAY[NEW.id]);
  RETURN NULL;
END $$;
CREATE TRIGGER owing_changed AFTER UPDATE ON billing.account FOR EACH ROW
  WHEN ((OLD.club_id, OLD.currency, OLD.person_id, OLD.company_id, OLD.collect) IS DISTINCT FROM (NEW.club_id, NEW.currency, NEW.person_id, NEW.company_id, NEW.collect))
  EXECUTE FUNCTION billing.owing_account();

CREATE FUNCTION billing.owing_rules_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE club uuid := CASE WHEN TG_TABLE_NAME = 'club' THEN to_jsonb(NEW) ->> 'id' ELSE to_jsonb(NEW) ->> 'club_id' END; owes boolean;
BEGIN
  -- Without a debt there is nobody to work out again.
  owes := EXISTS (SELECT 1 FROM billing.debt_case d WHERE d.club_id = club AND d.state = 'open');
  INSERT INTO billing.owing_rules AS r (club_id, number, done) VALUES (club, 1, CASE WHEN owes THEN 0 ELSE 1 END)
    ON CONFLICT (club_id) DO UPDATE SET number = r.number + 1, done = CASE WHEN owes THEN r.done ELSE r.number + 1 END;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_rules AFTER INSERT OR UPDATE ON billing.debt_step FOR EACH ROW EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules AFTER INSERT ON billing.provider_account FOR EACH ROW EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules_after AFTER UPDATE ON billing.provider_account FOR EACH ROW
  WHEN ((OLD.club_id, OLD.provider, OLD.state, OLD.kinds, OLD.settings) IS DISTINCT FROM (NEW.club_id, NEW.provider, NEW.state, NEW.kinds, NEW.settings))
  EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules AFTER UPDATE ON platform.club FOR EACH ROW WHEN (OLD.time_zone IS DISTINCT FROM NEW.time_zone) EXECUTE FUNCTION billing.owing_rules_changed();

CREATE FUNCTION billing.owing_name() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_TABLE_NAME = 'person' THEN
    UPDATE billing.owing SET payer = lower(NEW.first_name || ' ' || NEW.last_name) WHERE person_id = NEW.id;
  ELSE
    UPDATE billing.owing SET payer = lower(NEW.name) WHERE company_id = NEW.id;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_name AFTER UPDATE ON people.person FOR EACH ROW WHEN ((OLD.first_name, OLD.last_name) IS DISTINCT FROM (NEW.first_name, NEW.last_name)) EXECUTE FUNCTION billing.owing_name();
CREATE TRIGGER owing_name AFTER UPDATE ON people.company FOR EACH ROW WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION billing.owing_name();

-- Whoever owes nothing has no row until something changes. Who needs a person takes long to work out for many, so the
-- number of the rules is one that no club has: the work of the next minutes does them, and the list says so until then.
INSERT INTO billing.owing (account_id, club_id, currency, person_id, company_id, payer, open_minor, method_until, declined, rules)
  SELECT a.id, a.club_id, a.currency, a.person_id, a.company_id, lower(coalesce(p.first_name || ' ' || p.last_name, k.name)), coalesce(o.minor, 0),
    CASE WHEN m.id IS NOT NULL THEN coalesce(m.expires_on, 'infinity') END, coalesce(l.state = 'declined', false), CASE WHEN d.id IS NULL THEN 0 ELSE -1 END
  FROM (SELECT e.account_id, sum(e.amount_minor)::bigint AS minor FROM billing.ledger_entry e WHERE e.ledger_code = 'receivable' GROUP BY 1 HAVING sum(e.amount_minor) <> 0) o
    FULL JOIN (SELECT * FROM billing.debt_case WHERE state = 'open') d ON d.account_id = o.account_id
    JOIN billing.account a ON a.id = coalesce(o.account_id, d.account_id)
    LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company k ON k.id = a.company_id
    LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL
    LEFT JOIN LATERAL (SELECT t.state FROM billing.last_try(d.account_id) t) l ON true;
INSERT INTO billing.owing_rules AS r (club_id, number, done) SELECT DISTINCT club_id, 0, -1 FROM billing.debt_case WHERE state = 'open'
  ON CONFLICT (club_id) DO UPDATE SET done = -1;
