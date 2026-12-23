-- Bringing payments over from another system: who may charge, what each membership is paid
-- with, what was paid before, and the proof that it all still works.

CREATE FUNCTION billing.today(club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT (now() AT TIME ZONE c.time_zone)::date FROM platform.club c WHERE c.id = club
$$;

-- Memberships and stored cards that come from another system are still charged there, also when
-- nobody has planned a move. A club that Harbor bills already goes on being billed by it.
CREATE FUNCTION billing.still_charged_there(memberships uuid[], methods uuid[]) RETURNS void LANGUAGE sql AS $$
  INSERT INTO platform.run_by (id, club_id, area, runner)
    SELECT gen_random_uuid(), c.club_id, 'payments', 'there'
    FROM (
      SELECT m.club_id FROM memberships.membership m WHERE m.id = ANY(memberships)
      UNION SELECT a.club_id FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE p.id = ANY(methods)
    ) c
    WHERE NOT EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = c.club_id AND r.kind = 'bill' AND r.state IN ('running', 'paused', 'done'))
    ON CONFLICT DO NOTHING
$$;
CREATE FUNCTION billing.brought_over() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.still_charged_there(
    (SELECT array_agg(target_id) FROM added WHERE file = 'memberships' AND source <> 'harbor'),
    (SELECT array_agg(target_id) FROM added WHERE file = 'payment_methods' AND source <> 'harbor'));
  RETURN NULL;
END $$;
CREATE TRIGGER brought_over AFTER INSERT ON platform.import_record REFERENCING NEW TABLE AS added FOR EACH STATEMENT EXECUTE FUNCTION billing.brought_over();
-- the same for what was brought over before
SELECT billing.still_charged_there(
  (SELECT array_agg(target_id) FROM platform.import_record WHERE file = 'memberships' AND source <> 'harbor'),
  (SELECT array_agg(target_id) FROM platform.import_record WHERE file = 'payment_methods' AND source <> 'harbor'));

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
  ADD COLUMN proof_found jsonb,
  -- another: it cannot work again. stop: the payer took the permission back
  ADD COLUMN finished text CHECK (finished IN ('another', 'stop')),
  ADD COLUMN finished_cause text,
  -- the same for every payer with this bank account. The number cannot be read from it
  ADD COLUMN same_account text,
  -- the bank's code for account details that have changed, until the payer stores the new ones
  ADD COLUMN new_details text;
CREATE INDEX payment_method_same_account ON billing.payment_method (same_account) WHERE same_account IS NOT NULL;

ALTER TABLE memberships.membership
  ADD COLUMN payment_method_id uuid REFERENCES billing.payment_method (id),
  -- the name the old system used for it, when there is no such method here
  ADD COLUMN payment_method_was text;

CREATE FUNCTION billing.usable(m billing.payment_method, day date) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
  SELECT m.ended_at IS NULL AND m.finished IS NULL AND (m.ended_on IS NULL OR m.ended_on > day) AND (m.expires_on IS NULL OR m.expires_on >= day)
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
    OR TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' IN ('desk', 'history') OR r ->> 'cause' = 'link' AND r ->> 'state' = 'paid') THEN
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
-- billed, and not charged because another payment was on its way or its card or account was tried
-- that day already. It is charged once that is over
ALTER TABLE billing.run_item ADD COLUMN held_back boolean NOT NULL DEFAULT false;
-- the club's day, for a charge nobody pressed a button for
ALTER TABLE billing.payment ADD COLUMN tried_on date;
UPDATE billing.payment p SET tried_on = (p.created_at AT TIME ZONE c.time_zone)::date FROM platform.club c
  WHERE c.id = p.club_id AND p.cause IN ('run', 'retry', 'installment');
CREATE INDEX payment_tried_on ON billing.payment (account_id, tried_on) WHERE tried_on IS NOT NULL;
-- Until when no page to pay on is opened at a club. Not in billing.club_settings, which the release before
-- this one reads whole: it may be at work while this is applied, and could not read the changed table.
CREATE TABLE billing.pages_stopped (
  club_id uuid PRIMARY KEY REFERENCES platform.club (id),
  until   timestamptz NOT NULL
);
ALTER TABLE billing.run_item DROP CONSTRAINT run_item_run_id_account_id_key;
ALTER TABLE billing.run_item ADD CONSTRAINT run_item_once UNIQUE NULLS NOT DISTINCT (run_id, account_id, method_id);

ALTER TABLE billing.payment DROP CONSTRAINT payment_cause_check;
ALTER TABLE billing.payment ADD CONSTRAINT payment_cause_check CHECK (cause IN ('run', 'retry', 'staff', 'installment', 'deposit', 'desk', 'link', 'history'));

DROP INDEX billing.payment_in_flight;
CREATE UNIQUE INDEX payment_in_flight ON billing.payment (account_id, method_id) NULLS NOT DISTINCT WHERE state IN ('sent', 'unknown', 'pending');
-- Only the charges of one run to different methods may be on their way together. The lock makes
-- two at once take turns.
CREATE FUNCTION billing.one_charge_at_a_time() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM 1 FROM billing.account WHERE id = NEW.account_id FOR NO KEY UPDATE;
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

-- A bank or provider can tell of one taking back under two names. What is open or lost never comes
-- to more than was taken, so the second one counts nothing and names the first.
ALTER TABLE billing.dispute
  ADD COLUMN counted_minor bigint,
  ADD COLUMN same_as uuid REFERENCES billing.dispute (id),
  -- it came back once and was taken again, so hearing late that it came back changes nothing
  ADD COLUMN taken_again boolean NOT NULL DEFAULT false;
UPDATE billing.dispute SET counted_minor = amount_minor;
ALTER TABLE billing.dispute ALTER COLUMN counted_minor SET NOT NULL, ADD CHECK (counted_minor BETWEEN 0 AND amount_minor);
CREATE FUNCTION billing.taken_back_once() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE taken bigint; back bigint;
BEGIN
  NEW.counted_minor := coalesce(NEW.counted_minor, NEW.amount_minor);
  SELECT p.taken_minor INTO taken FROM billing.payment p WHERE p.id = NEW.payment_id FOR NO KEY UPDATE;
  IF NEW.state <> 'won' THEN
    SELECT coalesce(sum(d.counted_minor), 0) INTO back FROM billing.dispute d WHERE d.payment_id = NEW.payment_id AND d.state <> 'won' AND d.id <> NEW.id;
    IF back + NEW.counted_minor > coalesce(taken, 0) THEN
      RAISE EXCEPTION 'more would be taken back than was paid' USING ERRCODE = '23514';
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER taken_back_once BEFORE INSERT OR UPDATE ON billing.dispute FOR EACH ROW EXECUTE FUNCTION billing.taken_back_once();

-- What a refund takes off a gift card.
ALTER TABLE billing.gift_card_move DROP CONSTRAINT gift_card_move_kind_check;
ALTER TABLE billing.gift_card_move ADD CONSTRAINT gift_card_move_kind_check CHECK (kind IN ('sold', 'used', 'taken_back'));

-- Who a notice was about, for one that fits nobody here.
ALTER TABLE billing.provider_notice ADD COLUMN seen jsonb;
-- What a notice about another system's payment leaves out: who paid, or how. Null for all other notices.
ALTER TABLE billing.provider_notice ADD COLUMN lacks text CHECK (lacks IN ('nothing', 'payer', 'how'));
CREATE INDEX provider_notice_lacks ON billing.provider_notice (provider_account_id, received_at DESC) WHERE lacks IS NOT NULL;

-- What went wrong with a payment and what follows from it. One row for each payment, however
-- often and in whatever order the provider tells of it.
CREATE TABLE billing.payment_failure (
  id            uuid PRIMARY KEY,
  payment_id    uuid NOT NULL UNIQUE REFERENCES billing.payment (id),
  account_id    uuid NOT NULL REFERENCES billing.account (id),
  method_id     uuid REFERENCES billing.payment_method (id),
  -- declined: never taken. returned: a bank debit that came back. The others are for a payment
  -- that was taken: inquiry, fraud_report and incoming come before the money leaves
  kind          text NOT NULL CHECK (kind IN ('declined', 'returned', 'inquiry', 'fraud_report', 'incoming', 'dispute')),
  code          text NOT NULL,
  cause         text NOT NULL,
  next          text NOT NULL CHECK (next IN ('again', 'nobodys_fault', 'link', 'rest', 'person', 'another', 'stop')),
  -- until when the provider takes an answer
  answer_by     timestamptz,
  -- set when a person said it may go on, or the payer won
  lifted_at     timestamptz,
  lifted_by     jsonb,
  lifted_why    text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (lifted_at IS NULL OR lifted_by IS NOT NULL)
);
CREATE INDEX payment_failure_account ON billing.payment_failure (account_id, created_at DESC);
CREATE INDEX payment_failure_method ON billing.payment_failure (method_id, created_at DESC);

-- What failed or was taken back while Harbor kept only the payment, until it is read by the same rules
-- as what fails now. Nobody charges these ways to pay before that.
CREATE VIEW billing.unread_failure AS
  SELECT p.id AS payment_id, p.account_id, p.method_id, p.how, d.state AS dispute, p.decline_code, coalesce(d.updated_at, p.settled_at, p.created_at) AS happened_at
  FROM billing.payment p LEFT JOIN LATERAL (
    SELECT x.state, x.updated_at FROM billing.dispute x WHERE x.payment_id = p.id AND x.state <> 'won' ORDER BY x.state = 'open' DESC, x.updated_at DESC LIMIT 1) d ON true
  WHERE p.cause <> 'history' AND (d.state IS NOT NULL OR (p.state = 'declined' AND p.method_id IS NOT NULL))
    AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id);

-- The first of the debits that were tried for the same debt.
ALTER TABLE billing.payment ADD COLUMN retry_of uuid REFERENCES billing.payment (id);
CREATE INDEX payment_retry ON billing.payment (retry_of) WHERE retry_of IS NOT NULL;

CREATE FUNCTION billing.first_try(payer uuid, method uuid) RETURNS uuid LANGUAGE sql STABLE AS $$
  SELECT r.id FROM billing.debt_case d JOIN billing.payment_failure f ON f.account_id = d.account_id AND f.created_at >= d.created_at
    JOIN billing.payment p ON p.id = f.payment_id JOIN billing.payment r ON r.id = coalesce(p.retry_of, p.id)
  WHERE d.account_id = payer AND d.state = 'open' AND f.method_id = method AND f.next = 'again'
  ORDER BY r.created_at LIMIT 1
$$;

-- The provider's number for a payment that somebody found there, while its notice has not come.
ALTER TABLE billing.payment ADD COLUMN found_ref text;
-- since when a person has to find out what became of it. Other programs are told once
ALTER TABLE billing.payment ADD COLUMN hangs_since timestamptz;

-- Whether nothing is charged by itself until a person allows it. A payment that somebody let go of may
-- have been taken after all, so it holds back every way its payer has to pay.
CREATE FUNCTION billing.waits_for_person(payer uuid, method uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.next = 'person' AND f.lifted_at IS NULL AND (f.method_id = method OR (f.account_id = payer AND f.code = 'let_go')))
$$;

-- Why a way to pay may not be charged now, or nothing. A person may charge what is only held for
-- a person to look at. Nobody may go over the limits: a card fails at most 6 times in 30 days,
-- where networks fine more than 15, and a returned bank debit is sent again at most twice and
-- within 30 days of the first.
CREATE FUNCTION billing.why_not(payer uuid, method uuid, asked_for text) RETURNS text LANGUAGE plpgsql STABLE AS $$
DECLARE m billing.payment_method; first billing.payment;
BEGIN
  IF EXISTS (SELECT 1 FROM billing.unread_failure u WHERE u.account_id = payer AND u.method_id = method) THEN
    RETURN 'unread';
  END IF;
  SELECT * INTO m FROM billing.payment_method x WHERE x.id = method;
  IF m.finished IS NOT NULL THEN
    RETURN m.finished;
  END IF;
  IF asked_for IN ('run', 'retry', 'installment') AND billing.waits_for_person(payer, method) THEN
    RETURN 'person';
  END IF;
  IF asked_for IN ('run', 'retry', 'installment') AND billing.paid_there(payer) THEN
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

-- The last thing that went wrong for a payer since their debt began.
CREATE FUNCTION billing.last_failure(payer uuid, since timestamptz) RETURNS billing.payment_failure LANGUAGE sql STABLE AS $$
  SELECT f.* FROM billing.payment_failure f WHERE f.account_id = payer AND (f.updated_at >= since - interval '1 minute' OR (f.lifted_at IS NULL AND f.next IN ('person', 'stop')))
  ORDER BY f.lifted_at IS NULL AND f.next IN ('person', 'stop') DESC, f.updated_at DESC, f.id DESC LIMIT 1
$$;

-- Why nothing can be charged from a payer now, or nothing. Without a way to pay it is about the usual
-- one. Every charge asks this before it is made, and the list of debts asks the same.
CREATE FUNCTION billing.cannot_charge(payer uuid, way uuid, asked_for text) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN m.id IS NULL THEN 'none' WHEN o.id IS NULL THEN 'off'
      WHEN m.merchant_account <> o.settings ->> 'merchant_account' THEN 'elsewhere'
      ELSE billing.why_not(a.id, m.id, asked_for) END
  FROM billing.account a
    LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.ended_at IS NULL AND CASE WHEN way IS NULL THEN m.is_default ELSE m.id = way END
    LEFT JOIN billing.provider_account o ON o.club_id = a.club_id AND o.provider = m.provider AND o.state = 'on' AND m.kind = ANY (o.kinds)
  WHERE a.id = payer
$$;

-- Whether a person allowed charges again and none was tried since. The next one does not wait for a step.
CREATE FUNCTION billing.try_allowed(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = payer AND f.next IN ('person', 'stop') AND f.lifted_by ->> 'kind' <> 'harbor'
      AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.tried_on IS NOT NULL AND p.created_at > f.lifted_at))
    AND EXISTS (SELECT 1 FROM billing.account a WHERE a.id = payer AND a.collect = 'charge') AND billing.cannot_charge(payer, NULL, 'retry') IS NULL
$$;

-- Why a debt that Harbor should collect is not tried again, while nothing is on its way for it.
CREATE FUNCTION billing.not_tried(d billing.debt_case) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT billing.cannot_charge(a.id, NULL, 'retry') FROM billing.account a WHERE a.id = d.account_id AND a.collect = 'charge' AND d.promised_on IS NULL
    AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = a.id AND p.state IN ('sent', 'unknown', 'pending'))
$$;

-- Whether a person has to do something about a debt: its steps say so, none is left, or it cannot be charged.
CREATE FUNCTION billing.needs_person(d billing.debt_case) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = d.account_id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop'))
    OR billing.not_tried(d) IS NOT NULL
    OR (NOT billing.try_allowed(d.account_id) AND (d.promises_broken > 0
      OR EXISTS (SELECT 1 FROM billing.debt_step_done x JOIN billing.debt_step s ON s.id = x.step_id WHERE x.case_id = d.id AND s.action = 'person')
      OR (d.promised_on IS NULL AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending'))
        AND NOT EXISTS (SELECT 1 FROM billing.debt_step s WHERE s.club_id = d.club_id AND s.ended_at IS NULL
          AND NOT EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.step_id = s.id)))))
$$;

-- One try a day is made by itself. Runs for two months can be on one day, so a run only minds one that
-- was paid when it was for something else.
CREATE FUNCTION billing.tried_today(payer uuid, method uuid, club uuid, asked_for text, item uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT asked_for IN ('run', 'retry', 'installment') AND EXISTS (
    SELECT 1 FROM billing.payment p WHERE p.account_id = payer AND p.method_id = method AND p.tried_on = billing.today(club)
      AND (asked_for <> 'run' OR p.cause <> 'run' OR p.state <> 'paid' OR EXISTS (SELECT 1 FROM billing.run_item WHERE id = item AND held_back)))
$$;

-- Whoever charges has asked before. If it changed since, or the release before this one asks, which does
-- not know these rules, the charge is not saved, and an unsaved charge is never sent. An error would
-- stop the whole run of that release.
CREATE FUNCTION billing.within_the_limits() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF billing.why_not(NEW.account_id, NEW.method_id, NEW.cause) IS NOT NULL
    OR billing.tried_today(NEW.account_id, NEW.method_id, NEW.club_id, NEW.cause, NEW.run_item_id) THEN
    RETURN NULL;
  END IF;
  IF NEW.cause IN ('run', 'retry', 'installment') THEN
    NEW.tried_on := billing.today(NEW.club_id);
  END IF;
  IF NEW.cause <> 'run' THEN
    NEW.retry_of := billing.first_try(NEW.account_id, NEW.method_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER within_the_limits BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (NEW.state = 'sent' AND NEW.method_id IS NOT NULL AND NEW.cause NOT IN ('desk', 'history'))
  EXECUTE FUNCTION billing.within_the_limits();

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
  -- the moment it was taken, for one the provider told of
  taken_at          timestamptz,
  -- set once Harbor had to give money back for it
  payment_id        uuid UNIQUE REFERENCES billing.payment (id),
  -- what a person said it was for, when it was taken beside Harbor
  decided_at        timestamptz,
  decided_by        jsonb,
  decided_why       text,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  CHECK ((period_from IS NULL) = (period_to IS NULL)),
  UNIQUE (provider, payment_ref)
);
CREATE INDEX old_payment_account ON billing.old_payment (account_id, paid_on DESC);
CREATE INDEX old_payment_membership ON billing.old_payment (membership_id) WHERE membership_id IS NOT NULL;

-- Whether an old payment was taken since Harbor charges its payer, or shortly before and is in
-- none of the files that were brought over, and nobody has said what it was for. Money that went
-- back, or days that were written down for it since, settle it.
CREATE FUNCTION billing.beside_harbor(p billing.old_payment) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT p.heard_by = 'notice' AND p.cause = 'recurring' AND p.result IN ('paid', 'pending') AND p.decided_at IS NULL AND p.dispute IS DISTINCT FROM 'lost'
    AND p.amount_minor > p.refunded_minor + coalesce((SELECT sum(r.amount_minor) FROM billing.refund r WHERE r.payment_id = p.payment_id AND r.state <> 'failed'), 0)
    AND EXISTS (
      SELECT 1 FROM billing.account a CROSS JOIN LATERAL (
          SELECT charge_from FROM (
            SELECT h.charge_from, 1 AS first FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = a.club_id AND h.ended_at IS NULL AND h.since IS NOT NULL
            UNION ALL SELECT r.charge_from, 2 FROM platform.run_by r WHERE r.club_id = a.club_id AND r.area = 'payments') x
          ORDER BY first LIMIT 1) o
      WHERE a.id = p.account_id AND platform.may_charge(a.club_id, a.person_id) AND p.taken_at > coalesce((
        SELECT max(coalesce(b.taken_at, b.created_at)) FROM platform.import_batch b
        WHERE b.state = 'done' AND coalesce(b.taken_at, b.created_at) < o.charge_from AND b.source IN (
          SELECT r.source FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.file = 'memberships' AND m.account_id = a.id)), o.charge_from))
    AND NOT EXISTS (SELECT 1 FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id
      WHERE m.account_id = p.account_id AND d.billed_by <> 'harbor' AND d.created_at > p.taken_at)
$$;

CREATE FUNCTION billing.paid_there(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.old_payment p WHERE p.account_id = payer AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p))
$$;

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

-- Why a price was set before the move, such as two months free on joining.
ALTER TABLE memberships.brought_price ADD COLUMN reason text;
CREATE TRIGGER run_by BEFORE INSERT OR UPDATE OR DELETE ON memberships.brought_price FOR EACH ROW EXECUTE FUNCTION platform.guard_membership();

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
  -- Something about the whole club that is fine for people who move first is asked again for
  -- every other group and for the rest of the club. Without a turn it is for the next group.
  covers         text NOT NULL DEFAULT 'club' CHECK (covers IN ('club', 'people')),
  turn_id        uuid REFERENCES platform.move_turn (id),
  note           text NOT NULL CHECK (note <> ''),
  -- what the list said about it when it was taken on
  said           text,
  accepted_by    jsonb NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  -- only for what has to be watched after the switch as well
  settled_at     timestamptz,
  settled_by     jsonb,
  settled_why    text,
  UNIQUE NULLS NOT DISTINCT (club_id, account_id, membership_id, problem, covers, turn_id),
  CHECK (covers = 'people' OR turn_id IS NULL)
);

CREATE FUNCTION billing.taken_on_for_this_turn() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE billing.switch_exception e SET turn_id = NEW.id FROM platform.move m
    WHERE m.id = NEW.move_id AND e.club_id = m.club_id AND e.covers = 'people' AND e.turn_id IS NULL AND e.settled_at IS NULL;
  RETURN NULL;
END $$;
CREATE TRIGGER taken_on_for_this_turn AFTER INSERT ON platform.move_turn FOR EACH ROW
  WHEN (NEW.what = 'people' AND NOT NEW.rehearsal) EXECUTE FUNCTION billing.taken_on_for_this_turn();

-- What was taken on was about one switch. Whoever goes back and moves again is looked at anew.
CREATE FUNCTION billing.taken_on_for_one_switch() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE billing.switch_exception e SET settled_at = now(), settled_by = '{"kind": "harbor", "name": "Harbor"}', settled_why = 'They went back to the old system.' FROM platform.move m
    WHERE m.id = NEW.move_id AND e.club_id = m.club_id AND e.settled_at IS NULL AND (NEW.what = 'club' OR e.turn_id = NEW.id
      OR e.account_id IN (SELECT a.id FROM billing.account a JOIN platform.person_here h ON h.person_id = a.person_id AND h.club_id = a.club_id WHERE h.turn_id = NEW.id));
  RETURN NULL;
END $$;
CREATE TRIGGER taken_on_for_one_switch AFTER UPDATE OF state ON platform.move_turn FOR EACH ROW
  WHEN (NEW.state = 'back' AND OLD.state <> 'back' AND NEW.what <> 'classes' AND NOT NEW.rehearsal) EXECUTE FUNCTION billing.taken_on_for_one_switch();

-- Why Harbor may not see whom the old system still charges, or null when the newest notice of
-- every provider account that is used leaves nothing out.
CREATE FUNCTION billing.old_charges_unseen(club uuid) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT CASE x.what
      WHEN 'payer' THEN 'The newest notice from ' || x.name || ' does not say who paid.'
      WHEN 'silent' THEN 'No notice about a payment of the old system came from ' || x.name || ' in the last 31 days.'
      WHEN 'blind' THEN 'Harbor does not see at ' || x.name || ' whom another system charges.'
      ELSE 'The newest notice from ' || x.name || ' does not say how somebody paid.' END
    || CASE x.what WHEN 'how' THEN ' Harbor will hold back everybody such a notice names until a person has looked at each.'
      ELSE ' Harbor will not notice when the old system charges somebody too. Compare the payouts of both every day for the first month.' END
  FROM (SELECT initcap(v.provider) AS name, CASE WHEN v.provider <> 'adyen' THEN 'blind' ELSE coalesce((
        SELECT n.lacks FROM billing.provider_notice n JOIN billing.provider_account o ON o.id = n.provider_account_id
        WHERE n.lacks IS NOT NULL AND n.received_at > now() - interval '31 days'
          AND (o.id = v.id OR (o.provider = v.provider AND o.settings ->> 'merchant_account' = v.settings ->> 'merchant_account'))
        ORDER BY n.received_at DESC, n.notice_id DESC LIMIT 1), 'silent') END AS what
      FROM billing.provider_account v WHERE v.club_id = club AND v.state = 'on' AND v.provider <> 'demo'
        AND EXISTS (SELECT 1 FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id
          WHERE a.club_id = club AND m.provider = v.provider AND m.kind = ANY (v.kinds) AND m.ended_at IS NULL AND m.finished IS NULL)) x
  WHERE x.what <> 'nothing' ORDER BY array_position(ARRAY['payer', 'silent', 'blind', 'how'], x.what) LIMIT 1
$$;

-- The same, or null once somebody took it on by name for what moves: the 'club', or the 'people' of
-- a turn, or of the next one before the first turn. While it says something, payments do not move.
CREATE FUNCTION billing.unseen_open(club uuid, what text DEFAULT 'club', turn uuid DEFAULT NULL) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN NOT EXISTS (SELECT 1 FROM billing.switch_exception e
      WHERE e.club_id = club AND e.account_id IS NULL AND e.problem = 'old_charges_unseen' AND e.settled_at IS NULL AND (e.covers = 'club' OR (what = 'people' AND e.turn_id IS NOT DISTINCT FROM turn)))
    THEN billing.old_charges_unseen(club) END
$$;

-- A link with which a payer stores a way to pay on the provider's own page.
CREATE TABLE billing.method_link (
  id          uuid PRIMARY KEY,
  account_id  uuid NOT NULL REFERENCES billing.account (id),
  -- store: to add a way to pay. pay: to pay what is due
  what        text NOT NULL DEFAULT 'store' CHECK (what IN ('store', 'pay')),
  kind        text NOT NULL CHECK (kind IN ('card', 'bank')),
  -- the link itself is shown once and never kept
  secret_hash text NOT NULL UNIQUE,
  setup_id    uuid REFERENCES billing.method_setup (id),
  -- the last payment begun with it, and the provider's page for that
  payment_id  uuid REFERENCES billing.payment (id),
  url         text,
  page_ref    text,
  -- what the provider said last. no_answer: it did not say whether there is a page
  page_state  text CHECK (page_state IN ('no_answer', 'open', 'paying', 'done')),
  asked_at    timestamptz,
  closing_at  timestamptz,
  -- since when the provider says that the page is closed
  gone_at     timestamptz,
  -- when a person was last asked to look at the provider
  listed_at   timestamptz,
  opened_at   timestamptz,
  expires_at  timestamptz NOT NULL,
  made_by     jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX method_link_account ON billing.method_link (account_id, created_at DESC);
CREATE UNIQUE INDEX method_link_payment ON billing.method_link (payment_id) WHERE payment_id IS NOT NULL;

-- What a payer agreed to before a way to pay was stored, in the words they saw. It is the proof
-- a bank asks for, so nothing in it ever changes.
CREATE TABLE billing.agreement (
  id            uuid PRIMARY KEY,
  account_id    uuid NOT NULL REFERENCES billing.account (id),
  setup_id      uuid NOT NULL UNIQUE REFERENCES billing.method_setup (id),
  -- known once the provider has stored it
  method_id     uuid REFERENCES billing.payment_method (id),
  kind          text NOT NULL CHECK (kind IN ('card', 'bank')),
  -- link: the payer agreed on the page a link leads to. desk: they were there, and staff say so
  how           text NOT NULL CHECK (how IN ('link', 'desk')),
  words_version text NOT NULL,
  words         text NOT NULL CHECK (words <> ''),
  -- the address and the browser it came from
  came_from     text,
  browser       text,
  recorded_by   jsonb NOT NULL,
  agreed_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX agreement_account ON billing.agreement (account_id, agreed_at DESC);
CREATE FUNCTION billing.agreement_stays() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND to_jsonb(NEW) - '{method_id,account_id}'::text[] = to_jsonb(OLD) - '{method_id,account_id}'::text[] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'what a payer agreed to is never changed';
END $$;
CREATE TRIGGER agreement_stays BEFORE UPDATE OR DELETE ON billing.agreement FOR EACH ROW EXECUTE FUNCTION billing.agreement_stays();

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

CREATE FUNCTION billing.payer_is_held() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid := NEW.account_id;
BEGIN
  IF NEW.version <> OLD.version AND NEW.account_id = OLD.account_id AND NOT EXISTS (SELECT 1 FROM billing.account a WHERE a.id = payer
      AND a.xmax::text::bigint >= pg_current_xact_id()::text::bigint % 4294967296) THEN
    RAISE EXCEPTION 'the payer is not held: %', current_query();
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER payer_is_held BEFORE UPDATE ON billing.payment FOR EACH ROW EXECUTE FUNCTION billing.payer_is_held();
CREATE TRIGGER payer_is_held BEFORE UPDATE ON billing.refund FOR EACH ROW EXECUTE FUNCTION billing.payer_is_held();
