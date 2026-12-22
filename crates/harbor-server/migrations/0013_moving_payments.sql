-- Bringing payments over from another system: who may charge, what each membership is paid
-- with, what was paid before, and the proof that it all still works.

CREATE FUNCTION billing.today(club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT (now() AT TIME ZONE c.time_zone)::date FROM platform.club c WHERE c.id = club
$$;

-- Memberships and stored cards that come from another system are still charged there, also when
-- nobody has planned a move. A club that Harbor bills already goes on being billed by it.
CREATE FUNCTION billing.brought_over() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO platform.run_by (id, club_id, area, runner)
    SELECT gen_random_uuid(), c.club_id, 'payments', 'there'
    FROM (
      SELECT m.club_id FROM added n JOIN memberships.membership m ON m.id = n.target_id WHERE n.file = 'memberships' AND n.source <> 'harbor'
      UNION SELECT a.club_id FROM added n JOIN billing.payment_method p ON p.id = n.target_id JOIN billing.account a ON a.id = p.account_id WHERE n.file = 'payment_methods' AND n.source <> 'harbor'
    ) c
    WHERE NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = c.club_id AND r.kind = 'bill' AND r.state IN ('running', 'paused', 'done'))
    ON CONFLICT DO NOTHING;
  RETURN NULL;
END $$;
CREATE TRIGGER brought_over AFTER INSERT ON platform.import_record REFERENCING NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION billing.brought_over();

ALTER TABLE billing.payment_method
  ADD COLUMN last_four text CHECK (last_four ~ '^[0-9]{4}$'),
  ADD COLUMN agreed_on date,
  ADD COLUMN ended_on date,
  -- the provider's account it was stored in, as the old system says
  ADD COLUMN merchant_account text,
  -- one of several the old system marked as the default
  ADD COLUMN said_default boolean NOT NULL DEFAULT false,
  -- what the provider said about it when it was last looked up
  ADD COLUMN proof text,
  ADD COLUMN proved_at timestamptz,
  ADD COLUMN proof_found jsonb;

ALTER TABLE memberships.membership
  ADD COLUMN payment_method_id uuid REFERENCES billing.payment_method (id),
  -- the name the old system used for it, when there is no such method here
  ADD COLUMN payment_method_was text;

CREATE FUNCTION billing.usable(m billing.payment_method, day date) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
  SELECT m.ended_at IS NULL AND (m.ended_on IS NULL OR m.ended_on > day) AND (m.expires_on IS NULL OR m.expires_on >= day)
    AND coalesce(m.proof, '') NOT IN ('not_found', 'wrong_account', 'not_for_subscriptions')
$$;

-- What a membership is charged to: the method it names while that works, or else the payer's
-- default. Anything else is said, and never guessed.
CREATE FUNCTION billing.pays_with(membership uuid, OUT method_id uuid, OUT kind text, OUT rule text) LANGUAGE plpgsql STABLE AS $$
DECLARE m record; named billing.payment_method; usual billing.payment_method; day date; marked int; any_left int;
BEGIN
  SELECT x.account_id, x.club_id, x.payment_method_id, x.payment_method_was INTO m FROM memberships.membership x WHERE x.id = membership;
  day := billing.today(m.club_id);
  SELECT * INTO named FROM billing.payment_method p WHERE p.id = m.payment_method_id;
  IF named.id IS NOT NULL AND named.account_id <> m.account_id THEN
    rule := 'other_payer';
    RETURN;
  END IF;
  IF named.id IS NOT NULL AND billing.usable(named, day) THEN
    method_id := named.id; kind := named.kind; rule := 'named';
    RETURN;
  END IF;
  SELECT * INTO usual FROM billing.payment_method p WHERE p.account_id = m.account_id AND p.is_default AND p.ended_at IS NULL AND (p.ended_on IS NULL OR p.ended_on > day);
  IF usual.id IS NOT NULL THEN
    method_id := usual.id; kind := usual.kind;
    rule := CASE WHEN m.payment_method_id IS NULL AND m.payment_method_was IS NULL THEN 'usual' ELSE 'usual_instead' END;
    RETURN;
  END IF;
  SELECT count(*) FILTER (WHERE p.said_default), count(*) INTO marked, any_left FROM billing.payment_method p WHERE p.account_id = m.account_id AND billing.usable(p, day);
  rule := CASE WHEN marked > 1 THEN 'several_usual' WHEN any_left > 0 THEN 'no_usual' ELSE 'no_method' END;
END $$;

-- The first day Harbor bills a membership: the day it was confirmed that the other system stopped,
-- or an earlier one that somebody said Harbor bills. A far day until then, and empty for a club
-- that never had another system.
CREATE FUNCTION billing.harbor_from(membership uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN o.charge_from IS NULL THEN date '9999-12-31' ELSE least((o.charge_from AT TIME ZONE c.time_zone)::date, (
      SELECT min(split_part(r.key, ' ', 2)::date) FROM platform.move_reason r JOIN platform.move v ON v.id = r.move_id
      WHERE v.club_id = m.club_id AND r.about = 'due' AND r.ended_at IS NULL AND split_part(r.key, ' ', 1) = m.id::text)) END
  FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN platform.club c ON c.id = m.club_id
    CROSS JOIN LATERAL (
      SELECT charge_from FROM (
        SELECT h.charge_from, 1 AS first FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = m.club_id AND h.ended_at IS NULL AND h.since IS NOT NULL
        UNION ALL SELECT r.charge_from, 2 FROM platform.run_by r WHERE r.club_id = m.club_id AND r.area = 'payments') x
      ORDER BY first LIMIT 1) o
  WHERE m.id = membership
$$;

-- Somebody who pays in person with the card in their hand is not charged by a system, and a payment
-- the other system took is only written down.
CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' IN ('desk', 'history')) THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
  SELECT person_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF NOT platform.may_charge(NEW.club_id, payer) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

-- What was worked out before somebody else took over went by the old answer.
CREATE FUNCTION billing.worked_out_before() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE billing.run SET state = 'dropped', updated_at = now(), version = version + 1 WHERE club_id = NEW.club_id AND kind = 'bill' AND state IN ('previewing', 'ready');
  RETURN NULL;
END $$;
CREATE TRIGGER worked_out_before AFTER UPDATE ON platform.run_by FOR EACH ROW
  WHEN (NEW.area = 'payments' AND (OLD.runner, OLD.charge_from) IS DISTINCT FROM (NEW.runner, NEW.charge_from)) EXECUTE FUNCTION billing.worked_out_before();
CREATE TRIGGER worked_out_before AFTER UPDATE ON platform.person_here FOR EACH ROW
  WHEN ((OLD.since, OLD.charge_from, OLD.ended_at) IS DISTINCT FROM (NEW.since, NEW.charge_from, NEW.ended_at)) EXECUTE FUNCTION billing.worked_out_before();

CREATE FUNCTION billing.only_the_owner_bills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.first_day < billing.harbor_from(NEW.membership_id) THEN
    RAISE EXCEPTION 'the days of membership % from % belong to the old system', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER only_the_owner_bills BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor') EXECUTE FUNCTION billing.only_the_owner_bills();

-- Whether Harbor has yet to finish a run since it last took over a club, or some of its people.
CREATE FUNCTION billing.first_run_due(club uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (
    SELECT 1 FROM (
      SELECT charge_from FROM platform.run_by WHERE club_id = club AND area = 'payments' AND charge_from IS NOT NULL
      UNION ALL SELECT charge_from FROM platform.person_here WHERE club_id = club AND ended_at IS NULL AND charge_from IS NOT NULL) x
    HAVING count(*) > 0 AND NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = club AND r.kind = 'bill' AND r.state = 'done' AND r.finished_at >= max(x.charge_from)))
$$;

CREATE FUNCTION billing.first_run_is_held() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' THEN
    NEW.needs_approval := true;
  ELSIF NEW.started_at IS NOT NULL AND OLD.started_at IS NULL AND NOT NEW.first_only THEN
    RAISE EXCEPTION 'the first run of club % has to begin with a small group', NEW.club_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER first_run_is_held BEFORE INSERT ON billing.run FOR EACH ROW WHEN (NEW.kind = 'bill' AND billing.first_run_due(NEW.club_id)) EXECUTE FUNCTION billing.first_run_is_held();
CREATE TRIGGER first_run_begins_small BEFORE UPDATE ON billing.run FOR EACH ROW WHEN (NEW.kind = 'bill' AND NEW.state = 'running' AND billing.first_run_due(NEW.club_id))
  EXECUTE FUNCTION billing.first_run_is_held();

-- A payer whose memberships are paid with different methods gets a bill and a charge for each.
ALTER TABLE billing.run_item ADD COLUMN method_id uuid REFERENCES billing.payment_method (id);
ALTER TABLE billing.run_item DROP CONSTRAINT run_item_run_id_account_id_key;
ALTER TABLE billing.run_item ADD CONSTRAINT run_item_once UNIQUE NULLS NOT DISTINCT (run_id, account_id, method_id);

ALTER TABLE billing.payment DROP CONSTRAINT payment_cause_check;
ALTER TABLE billing.payment ADD CONSTRAINT payment_cause_check CHECK (cause IN ('run', 'retry', 'staff', 'installment', 'deposit', 'desk', 'history'));

DROP INDEX billing.payment_in_flight;
CREATE UNIQUE INDEX payment_in_flight ON billing.payment (account_id, method_id) NULLS NOT DISTINCT WHERE state IN ('sent', 'unknown', 'pending');
-- Only the charges of one run to different methods may be on their way together. Whoever adds
-- a payment holds the account, so two at once take turns here.
CREATE FUNCTION billing.one_charge_at_a_time() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM billing.payment p WHERE p.account_id = NEW.account_id AND p.state IN ('sent', 'unknown', 'pending')
      AND NOT (p.run_item_id IS NOT NULL AND NEW.run_item_id IS NOT NULL AND p.method_id IS DISTINCT FROM NEW.method_id
        AND (SELECT run_id FROM billing.run_item WHERE id = p.run_item_id) = (SELECT run_id FROM billing.run_item WHERE id = NEW.run_item_id))
  ) THEN
    RETURN NULL;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER one_charge_at_a_time BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (NEW.state IN ('sent', 'unknown', 'pending')) EXECUTE FUNCTION billing.one_charge_at_a_time();

-- Bills made before Harbor. Only read. What is owed comes from the opening balance.
CREATE TABLE billing.old_invoice (
  id             uuid PRIMARY KEY,
  account_id     uuid NOT NULL REFERENCES billing.account (id),
  membership_id  uuid REFERENCES memberships.membership (id),
  number         text,
  description    text,
  issued_on      date NOT NULL,
  due_on         date,
  period_from    date,
  period_to      date,
  amount_minor   bigint NOT NULL CHECK (amount_minor >= 0),
  open_minor     bigint NOT NULL CHECK (open_minor BETWEEN 0 AND amount_minor),
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now(),
  CHECK ((period_from IS NULL) = (period_to IS NULL))
);
CREATE INDEX old_invoice_account ON billing.old_invoice (account_id, issued_on DESC);
CREATE INDEX old_invoice_membership ON billing.old_invoice (membership_id) WHERE membership_id IS NOT NULL;

-- Payments another system took. They never touch the ledger.
CREATE TABLE billing.old_payment (
  id                uuid PRIMARY KEY,
  account_id        uuid NOT NULL REFERENCES billing.account (id),
  membership_id     uuid REFERENCES memberships.membership (id),
  invoice_id        uuid REFERENCES billing.old_invoice (id),
  paid_on           date NOT NULL,
  period_from       date,
  period_to         date,
  kind              text NOT NULL CHECK (kind IN ('card', 'bank', 'cash', 'check', 'other')),
  cause             text NOT NULL CHECK (cause IN ('recurring', 'joining', 'desk', 'other')),
  result            text NOT NULL CHECK (result IN ('paid', 'declined', 'pending')),
  amount_minor      bigint NOT NULL CHECK (amount_minor >= 0),
  refunded_minor    bigint NOT NULL DEFAULT 0 CHECK (refunded_minor BETWEEN 0 AND amount_minor),
  method_id         uuid REFERENCES billing.payment_method (id),
  -- the name the old system used for the method
  method_was        text,
  provider          text,
  payment_ref       text,
  merchant_account  text,
  dispute           text CHECK (dispute IN ('open', 'won', 'lost')),
  -- 'file' when it was brought over, 'notice' when the provider told of it
  heard_by          text NOT NULL DEFAULT 'file' CHECK (heard_by IN ('file', 'notice')),
  -- set once Harbor had to give money back for it
  payment_id        uuid UNIQUE REFERENCES billing.payment (id),
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  CHECK ((period_from IS NULL) = (period_to IS NULL)),
  UNIQUE (provider, payment_ref)
);
CREATE INDEX old_payment_account ON billing.old_payment (account_id, paid_on DESC);
CREATE INDEX old_payment_membership ON billing.old_payment (membership_id) WHERE membership_id IS NOT NULL;

-- Takes back the days of rows that say something else since they were sent again. The days
-- themselves are kept in billed_days, where no day can be twice, whoever billed it.
CREATE FUNCTION billing.forget_old_days(source text, called text) RETURNS void LANGUAGE sql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
  DELETE FROM billing.billed_days d WHERE d.billed_by = called AND called <> 'harbor'
    AND EXISTS (SELECT 1 FROM platform.import_record r WHERE r.source = forget_old_days.source AND r.file IN ('payments', 'invoices') AND r.source_key = d.reference)
    AND NOT EXISTS (SELECT 1 FROM platform.import_record r JOIN billing.old_payment p ON p.id = r.target_id
      WHERE r.source = forget_old_days.source AND r.file = 'payments' AND r.source_key = d.reference AND (p.membership_id, p.period_from, p.period_to) = (d.membership_id, d.first_day, d.last_day))
    AND NOT EXISTS (SELECT 1 FROM platform.import_record r JOIN billing.old_invoice i ON i.id = r.target_id
      WHERE r.source = forget_old_days.source AND r.file = 'invoices' AND r.source_key = d.reference AND (i.membership_id, i.period_from, i.period_to) = (d.membership_id, d.first_day, d.last_day));
$$;
REVOKE ALL ON FUNCTION billing.forget_old_days FROM PUBLIC;

-- What a payer should have paid before a day. A part of the opening balance that is due later,
-- such as an installment agreed in the old system, is not late yet.
CREATE OR REPLACE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT greatest(0, least(o.owes, o.owes - s.open + s.late - l.later))::bigint
  FROM (SELECT coalesce(sum(amount_minor), 0) AS owes FROM billing.ledger_entry WHERE account_id = account AND ledger_code = 'receivable') o,
    (SELECT coalesce(sum(open_minor), 0) AS open, coalesce(sum(billing.late(id, before)), 0) AS late FROM billing.invoice_standing WHERE account_id = account AND open_minor > 0) s,
    (SELECT coalesce(sum(open_minor), 0) AS later FROM billing.old_invoice WHERE account_id = account AND open_minor > 0 AND due_on >= before) l
$$;

CREATE TABLE memberships.price_change (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  starts_on      date NOT NULL,
  ends_on        date,
  amount_minor   bigint NOT NULL CHECK (amount_minor >= 0),
  currency       char(3) NOT NULL,
  reason         text,
  version        int NOT NULL DEFAULT 1,
  updated_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on IS NULL OR ends_on >= starts_on),
  CONSTRAINT one_price_at_a_time EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&)
);
SELECT platform.place_guards();

ALTER TABLE memberships.membership_price_line ADD COLUMN from_change boolean NOT NULL DEFAULT false;
-- A line whose whole time is taken by a change ends the day before it starts, and has no days.
ALTER TABLE memberships.membership_price_line DROP CONSTRAINT membership_price_line_check;
ALTER TABLE memberships.membership_price_line ADD CONSTRAINT membership_price_line_check CHECK (ends_on >= starts_on - 1);

-- Lays the price lines of some memberships out again: the usual price, with each change in its time.
CREATE FUNCTION memberships.lay_prices(ids uuid[]) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE m record; c record; cursor_day date;
BEGIN
  DELETE FROM memberships.membership_price_line WHERE membership_id = ANY(ids) AND from_change;
  UPDATE memberships.membership_price_line SET ends_on = NULL WHERE membership_id = ANY(ids) AND reason = 'imported';
  FOR m IN SELECT l.id, l.membership_id, l.amount_minor, l.currency, l.starts_on FROM memberships.membership_price_line l
    WHERE l.membership_id = ANY(ids) AND l.reason = 'imported' AND EXISTS (SELECT 1 FROM memberships.price_change WHERE membership_id = l.membership_id) LOOP
    cursor_day := NULL;
    FOR c IN SELECT * FROM memberships.price_change WHERE membership_id = m.membership_id AND (ends_on IS NULL OR ends_on >= m.starts_on) ORDER BY starts_on LOOP
      IF cursor_day IS NULL THEN
        -- One that covers the first day leaves the imported line with no days of its own.
        UPDATE memberships.membership_price_line SET ends_on = greatest(c.starts_on - 1, starts_on - 1) WHERE id = m.id;
      ELSIF cursor_day < c.starts_on THEN
        INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on, ends_on, from_change)
          VALUES (gen_random_uuid(), m.membership_id, m.amount_minor, m.currency, 'list_price', cursor_day, c.starts_on - 1, true);
      END IF;
      INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, note, starts_on, ends_on, from_change)
        VALUES (gen_random_uuid(), m.membership_id, c.amount_minor, c.currency, CASE WHEN c.amount_minor = 0 THEN 'complimentary' ELSE 'promotion' END,
          coalesce(c.reason, CASE WHEN c.amount_minor = 0 THEN 'free period' ELSE 'price for a time' END), greatest(c.starts_on, m.starts_on), c.ends_on, true);
      cursor_day := c.ends_on + 1;
      EXIT WHEN c.ends_on IS NULL;
    END LOOP;
    IF cursor_day IS NOT NULL THEN
      INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on, from_change)
        VALUES (gen_random_uuid(), m.membership_id, m.amount_minor, m.currency, 'list_price', cursor_day, true);
    END IF;
  END LOOP;
END $$;

CREATE TABLE billing.proof_run (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  state        text NOT NULL DEFAULT 'running' CHECK (state IN ('running', 'stopped', 'done', 'failed')),
  -- a card that runs out before this day is listed
  next_run     date NOT NULL,
  failure      text,
  started_by   jsonb NOT NULL,
  version      int NOT NULL DEFAULT 1,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  finished_at  timestamptz
);
CREATE UNIQUE INDEX proof_run_live ON billing.proof_run (club_id) WHERE state IN ('running', 'stopped');

CREATE TABLE billing.proof_item (
  run_id               uuid NOT NULL REFERENCES billing.proof_run (id),
  method_id            uuid NOT NULL REFERENCES billing.payment_method (id),
  provider_account_id  uuid REFERENCES billing.provider_account (id),
  payer_ref            text,
  state                text NOT NULL DEFAULT 'new' CHECK (state IN ('new', 'asked', 'done')),
  ask_id               uuid,
  asked_at             timestamptz,
  finding              text,
  PRIMARY KEY (run_id, method_id)
);
CREATE INDEX proof_item_state ON billing.proof_item (run_id, state, provider_account_id, payer_ref);
CREATE INDEX proof_item_ask ON billing.proof_item (ask_id) WHERE state = 'asked';

-- Something that would stop the switch, and that somebody took on by name.
CREATE TABLE billing.switch_exception (
  id             uuid PRIMARY KEY,
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  account_id     uuid REFERENCES billing.account (id),
  -- both are empty for something that is about the whole club
  membership_id  uuid REFERENCES memberships.membership (id),
  problem        text NOT NULL,
  note           text NOT NULL CHECK (note <> ''),
  accepted_by    jsonb NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE NULLS NOT DISTINCT (club_id, account_id, membership_id, problem)
);

-- A link with which a payer stores a way to pay on the provider's own page.
CREATE TABLE billing.method_link (
  id          uuid PRIMARY KEY,
  account_id  uuid NOT NULL REFERENCES billing.account (id),
  kind        text NOT NULL CHECK (kind IN ('card', 'bank')),
  -- the link itself is shown once and never kept
  secret_hash text NOT NULL UNIQUE,
  setup_id    uuid REFERENCES billing.method_setup (id),
  opened_at   timestamptz,
  expires_at  timestamptz NOT NULL,
  made_by     jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX method_link_account ON billing.method_link (account_id, created_at DESC);

-- Card readers at the desk.
CREATE TABLE billing.terminal (
  id                   uuid PRIMARY KEY,
  club_id              uuid NOT NULL REFERENCES platform.club (id),
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  device               text NOT NULL CHECK (device ~ '^[A-Za-z0-9-]{3,60}$'),
  name                 text NOT NULL CHECK (name <> ''),
  ended_at             timestamptz,
  created_at           timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX terminal_device ON billing.terminal (provider_account_id, device) WHERE ended_at IS NULL;
ALTER TABLE billing.payment ADD COLUMN terminal_id uuid REFERENCES billing.terminal (id);

-- What the provider said about its own account, such as why a connection does not work.
ALTER TABLE billing.provider_ask ADD COLUMN note text;

-- The payment a refund or dispute in a payout goes back to.
ALTER TABLE billing.payout_line ADD COLUMN payment_ref text;
