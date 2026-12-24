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
CREATE OR REPLACE FUNCTION billing.try_allowed(payer uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = payer AND f.next IN ('person', 'stop') AND f.lifted_by ->> 'kind' <> 'harbor'
      AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.tried_on IS NOT NULL AND p.created_at > f.lifted_at))
    AND EXISTS (SELECT 1 FROM billing.account a WHERE a.id = payer AND a.collect = 'charge') AND billing.cannot_charge(payer, NULL, 'retry') IS NULL;
END $$;
CREATE OR REPLACE FUNCTION billing.not_tried(d billing.debt_case) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT billing.cannot_charge(a.id, NULL, 'retry') FROM billing.account a WHERE a.id = d.account_id AND a.collect = 'charge' AND d.promised_on IS NULL
    AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = a.id AND p.state IN ('sent', 'unknown', 'pending')));
END $$;
CREATE OR REPLACE FUNCTION billing.needs_person(d billing.debt_case) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = d.account_id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop'))
    OR billing.not_tried(d) IS NOT NULL
    OR (NOT billing.try_allowed(d.account_id) AND (d.promises_broken > 0
      OR EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.action = 'person')
      OR (d.promised_on IS NULL AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending'))
        AND NOT EXISTS (SELECT 1 FROM billing.steps_left(d)))));
END $$;

-- What became of the last card or bank payment. 'returned' when it was paid and the money was taken back.
CREATE FUNCTION billing.last_try(payer uuid) RETURNS TABLE (state text, text text, created_at timestamptz) LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN b.reason IS NULL THEN p.state ELSE 'returned' END, coalesce(nullif(b.reason, ''), p.decline_text), p.created_at FROM billing.payment p
    LEFT JOIN LATERAL (SELECT coalesce(x.reason, '') AS reason FROM billing.dispute x WHERE x.payment_id = p.id AND x.state = 'lost' ORDER BY x.id DESC LIMIT 1) b ON true
  WHERE p.account_id = payer AND p.how IN ('card', 'bank') AND p.cause <> 'history' ORDER BY p.id DESC LIMIT 1
$$;

-- Counts the changes to a club's steps, providers and time zone. They are about all its payers at once.
CREATE TABLE billing.owing_rules (
  club_id uuid PRIMARY KEY REFERENCES platform.club (id),
  number  bigint NOT NULL
);

-- No link to the account, because joining two people moves every row that has one.
CREATE TABLE billing.owing (
  account_id   uuid PRIMARY KEY,
  club_id      uuid NOT NULL,
  currency     char(3) NOT NULL,
  person_id    uuid,
  company_id   uuid,
  open_minor   bigint NOT NULL DEFAULT 0,
  -- the usual way to pay can be used up to this day. Empty when there is none
  method_until date,
  declined     boolean NOT NULL DEFAULT false,
  needs_person boolean NOT NULL DEFAULT false,
  -- needs_person has to be asked again from then on, or when the number of the club is another one
  sure_until   timestamptz NOT NULL DEFAULT 'infinity',
  rules        bigint NOT NULL DEFAULT 0
);
CREATE INDEX owing_club ON billing.owing (club_id) WHERE open_minor > 0;
CREATE INDEX owing_sure ON billing.owing (sure_until) WHERE sure_until < 'infinity';

-- Until when billing.needs_person says the same without a change. Only the limits of 30 days end by themselves. What
-- another system took is looked at each time. An hour early, for days that are not 24 hours long.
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
  SELECT a.id, a.club_id, a.currency, a.person_id, a.company_id, o.minor,
    (SELECT coalesce(m.expires_on, 'infinity') FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default AND m.ended_at IS NULL),
    coalesce((SELECT l.state = 'declined' FROM billing.last_try(a.id) l), false),
    d.id IS NOT NULL AND billing.needs_person(d), CASE WHEN d.id IS NULL THEN 'infinity' ELSE billing.sure_until(d) END,
    coalesce((SELECT r.number FROM billing.owing_rules r WHERE r.club_id = a.club_id), 0)
  FROM billing.account a LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
    CROSS JOIN LATERAL (SELECT coalesce(sum(l.amount_minor), 0)::bigint AS minor FROM billing.ledger_entry l WHERE l.account_id = a.id AND l.ledger_code = 'receivable') o
  WHERE a.id = ANY (payers)
$$;

-- Writes them. The payer is held first, as for any change to what they owe, so that of two changes at once the later
-- one sees both.
CREATE FUNCTION billing.keep_owing(payers uuid[]) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE written bigint;
BEGIN
  IF payers IS NULL THEN
    RETURN 0;
  END IF;
  PERFORM 1 FROM billing.account a WHERE a.id = ANY (payers) ORDER BY a.id FOR NO KEY UPDATE;
  INSERT INTO billing.owing (account_id, club_id, currency) SELECT a.id, a.club_id, a.currency FROM billing.account a WHERE a.id = ANY (payers) ORDER BY a.id ON CONFLICT DO NOTHING;
  UPDATE billing.owing o SET (club_id, currency, person_id, company_id, open_minor, method_until, declined, needs_person, sure_until, rules)
      = (n.club_id, n.currency, n.person_id, n.company_id, n.open_minor, n.method_until, n.declined, n.needs_person, n.sure_until, n.rules)
    FROM billing.owing_now(payers) n WHERE n.account_id = o.account_id AND (o.*) IS DISTINCT FROM (n.*);
  GET DIAGNOSTICS written = ROW_COUNT;
  RETURN written;
END $$;

-- The payers of a club of whom the kept row is not what the ledger and the functions say.
CREATE FUNCTION billing.owing_off(club uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT n.account_id FROM billing.owing_now(ARRAY(SELECT id FROM billing.account WHERE club_id = club)) n LEFT JOIN billing.owing o ON o.account_id = n.account_id
  WHERE CASE WHEN o.account_id IS NULL THEN n.open_minor <> 0 OR n.needs_person
    ELSE (o.club_id, o.currency, o.person_id, o.company_id, o.open_minor, o.method_until, o.declined)
        IS DISTINCT FROM (n.club_id, n.currency, n.person_id, n.company_id, n.open_minor, n.method_until, n.declined)
      OR (o.sure_until > now() AND o.rules = n.rules AND o.needs_person <> n.needs_person) END
$$;

-- The first argument finds the payers in the rows that came. After an update, only rows count of which a column in the
-- second argument is another one, as they are and as they were.
CREATE FUNCTION billing.owing_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payers uuid[]; find text := replace(TG_ARGV[0], 'ROWS', 'came'); changed text;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    SELECT format('FROM came c JOIN was w ON w.id = c.id WHERE (%s) IS DISTINCT FROM (%s)', string_agg('c.' || x, ', '), string_agg('w.' || x, ', ')) INTO changed
      FROM string_to_table(TG_ARGV[1], ' ') x;
    find := replace(TG_ARGV[0], 'ROWS', format('(SELECT c.* %1$s UNION ALL SELECT w.* %1$s)', changed));
  END IF;
  EXECUTE format('SELECT array_agg(DISTINCT x.id) FROM (%s) x (id) WHERE x.id IS NOT NULL', find) INTO payers;
  PERFORM billing.keep_owing(payers);
  RETURN NULL;
END $$;

DO $$
DECLARE t record;
BEGIN
  FOR t IN SELECT * FROM (VALUES
      ('ledger_entry', 'SELECT r.account_id FROM ROWS r WHERE r.ledger_code = ''receivable''', NULL),
      ('debt_step_done', 'SELECT d.account_id FROM ROWS r JOIN billing.debt_case d ON d.id = r.case_id', NULL),
      ('payment', 'SELECT r.account_id FROM ROWS r', 'account_id state how cause method_id tried_on created_at retry_of'),
      ('payment_failure', 'SELECT r.account_id FROM ROWS r UNION SELECT m.account_id FROM ROWS r JOIN billing.payment_method m ON m.id = r.method_id',
        'account_id payment_id method_id kind code next lifted_at lifted_by created_at'),
      ('payment_method', 'SELECT r.account_id FROM ROWS r', 'account_id is_default ended_at expires_on kind provider merchant_account finished'),
      ('dispute', 'SELECT p.account_id FROM ROWS r JOIN billing.payment p ON p.id = r.payment_id', 'payment_id state'),
      ('debt_case', 'SELECT r.account_id FROM ROWS r', 'account_id club_id state opened_on promised_on promises_broken created_at'),
      ('old_payment', 'SELECT r.account_id FROM ROWS r WHERE r.heard_by = ''notice''', 'account_id heard_by decided_at')) x (name, find, columns)
  LOOP
    EXECUTE format('CREATE TRIGGER owing_came AFTER INSERT ON billing.%I REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_changed(%L)', t.name, t.find);
    CONTINUE WHEN t.columns IS NULL;
    EXECUTE format('CREATE TRIGGER owing_changed AFTER UPDATE ON billing.%I REFERENCING OLD TABLE AS was NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_changed(%L, %L)',
      t.name, t.find, t.columns);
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
DECLARE club uuid := CASE WHEN TG_TABLE_NAME = 'club' THEN to_jsonb(NEW) ->> 'id' ELSE to_jsonb(NEW) ->> 'club_id' END;
BEGIN
  INSERT INTO billing.owing_rules AS r (club_id, number) VALUES (club, 1) ON CONFLICT (club_id) DO UPDATE SET number = r.number + 1;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_rules AFTER INSERT OR UPDATE ON billing.debt_step FOR EACH ROW EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules AFTER INSERT ON billing.provider_account FOR EACH ROW EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules_after AFTER UPDATE ON billing.provider_account FOR EACH ROW
  WHEN ((OLD.club_id, OLD.provider, OLD.state, OLD.kinds, OLD.settings) IS DISTINCT FROM (NEW.club_id, NEW.provider, NEW.state, NEW.kinds, NEW.settings))
  EXECUTE FUNCTION billing.owing_rules_changed();
CREATE TRIGGER owing_rules AFTER UPDATE ON platform.club FOR EACH ROW WHEN (OLD.time_zone IS DISTINCT FROM NEW.time_zone) EXECUTE FUNCTION billing.owing_rules_changed();

-- Whoever owes nothing has no row until something changes.
SELECT billing.keep_owing(array_agg(x.account_id)) FROM (
  SELECT l.account_id FROM billing.ledger_entry l WHERE l.ledger_code = 'receivable' GROUP BY l.account_id HAVING sum(l.amount_minor) <> 0
  UNION SELECT d.account_id FROM billing.debt_case d WHERE d.state = 'open') x;
