-- Files of another system can say that a membership is paid up to a day which Harbor has not billed yet, or has billed itself.
-- Harbor bills nobody for such days until a person has said which of the two is right.
CREATE TABLE billing.said_paid (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  source         text NOT NULL CHECK (source <> 'harbor'),
  -- the last billed day in the files
  paid_to        date NOT NULL,
  -- a person has answered for the days up to here before
  after          date,
  batch_id       uuid REFERENCES platform.import_batch (id),
  told_at        timestamptz NOT NULL DEFAULT now(),
  -- the files say another day by now
  gone_at        timestamptz,
  answer         text CHECK (answer IN ('harbor', 'files')),
  answered_by    jsonb,
  answered_at    timestamptz,
  reason         text,
  CHECK (num_nulls(answer, answered_by, answered_at, reason) IN (0, 4)),
  UNIQUE (membership_id, source, paid_to)
);
CREATE UNIQUE INDEX said_paid_open ON billing.said_paid (membership_id, source) WHERE answered_at IS NULL AND gone_at IS NULL;
CREATE INDEX said_paid_batch ON billing.said_paid (batch_id);
CREATE TRIGGER said_paid_kept BEFORE UPDATE OR DELETE ON billing.said_paid FOR EACH ROW WHEN (OLD.answered_at IS NOT NULL) EXECUTE FUNCTION platform.only_added_to();

-- Days of the plan with a record: billed by any system, or decided by a person.
CREATE FUNCTION billing.settled_days(membership uuid) RETURNS datemultirange LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT coalesce(range_agg(daterange(d.first_day, d.last_day, '[]')), '{}') FROM (
    SELECT b.first_day, b.last_day FROM billing.billed_days b WHERE b.membership_id = membership AND b.addon_id IS NULL
    UNION ALL SELECT m.first_day, m.last_day FROM billing.missed_days m WHERE m.membership_id = membership AND m.addon_id IS NULL AND m.change_id IS NULL AND m.settled_at IS NOT NULL) d);
END $$;

-- The last day of the plan up to which everything is settled in Harbor. A month that was passed over is not, also when later ones are billed.
CREATE FUNCTION billing.settled_to(membership uuid) RETURNS date LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT least(coalesce(greatest(m.billed_through, upper(s.days) - 1), '-infinity'),
      (SELECT lower(range_agg(daterange(d.first_day, d.last_day, '[]')) - s.days) - 1 FROM billing.missed_days d
        WHERE d.membership_id = m.id AND d.addon_id IS NULL AND d.change_id IS NULL AND d.settled_at IS NULL))
    FROM memberships.membership m CROSS JOIN LATERAL (SELECT billing.settled_days(m.id) AS days) s WHERE m.id = membership);
END $$;

-- Whether Harbor billed days of the plan that files say another system was paid for, and whether such a bill is still open.
CREATE FUNCTION billing.billed_too(membership uuid, since date, paid_to date) RETURNS text LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT CASE WHEN bool_or(x.open) THEN 'open' WHEN count(*) > 0 THEN 'closed' END FROM (
    SELECT EXISTS (SELECT 1 FROM billing.invoice_line l JOIN billing.invoice_standing i ON i.id = l.invoice_id WHERE l.billed_days_id = d.id AND i.open_minor > 0) AS open
      FROM billing.billed_days d WHERE d.membership_id = membership AND d.addon_id IS NULL AND d.billed_by = 'harbor' AND d.amount_minor > 0
        AND d.first_day <= paid_to AND d.last_day > coalesce(since, '-infinity')
    UNION ALL
    SELECT EXISTS (SELECT 1 FROM billing.invoice_line l JOIN billing.invoice_standing i ON i.id = l.invoice_id
        WHERE l.membership_id = membership AND l.once_key LIKE 'missed:' || d.id || ':%' AND i.open_minor > 0)
      FROM billing.missed_days d WHERE d.membership_id = membership AND d.addon_id IS NULL AND d.change_id IS NULL AND d.how = 'billed'
        AND d.first_day <= paid_to AND d.last_day > coalesce(since, '-infinity')) x);
END $$;

-- What waits for an answer. Days that Harbor has not billed, and an open bill for the others, hold whoever pays. What was
-- paid to both is only shown.
CREATE VIEW billing.days_in_question AS
  SELECT s.id, s.membership_id, m.club_id, s.source, s.paid_to, s.batch_id, s.told_at, t.settled_to, x.ahead, y.too, x.ahead OR y.too IS NOT DISTINCT FROM 'open' AS holds
  FROM billing.said_paid s JOIN memberships.membership m ON m.id = s.membership_id
    CROSS JOIN LATERAL (SELECT billing.settled_to(m.id) AS settled_to) t
    CROSS JOIN LATERAL (SELECT t.settled_to < s.paid_to AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on > t.settled_to) AS ahead) x
    CROSS JOIN LATERAL (SELECT billing.billed_too(m.id, s.after, s.paid_to) AS too) y
  WHERE s.answered_at IS NULL AND s.gone_at IS NULL AND (x.ahead OR y.too IS NOT NULL);

-- Everybody who pays for a membership, or for a part of it.
CREATE FUNCTION billing.payers_of(membership uuid) RETURNS SETOF uuid LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN QUERY SELECT m.account_id FROM memberships.membership m WHERE m.id = membership
    UNION SELECT s.account_id FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id WHERE s.membership_id = membership AND (s.ends_on IS NULL OR s.ends_on >= billing.today(m.club_id) - 62)
    UNION SELECT a.id FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account o ON o.id = m.account_id
      JOIN billing.account a ON a.company_id = s.company_id AND a.club_id = m.club_id AND a.currency = o.currency
      WHERE s.membership_id = membership AND (s.ends_on IS NULL OR s.ends_on >= billing.today(m.club_id) - 62);
END $$;

CREATE VIEW billing.held_by_question AS
  SELECT q.id, q.membership_id, q.club_id, q.paid_to, p.account_id FROM billing.days_in_question q CROSS JOIN LATERAL billing.payers_of(q.membership_id) p (account_id) WHERE q.holds;

-- The memberships with an open question for which this payer pays, or pays a part.
CREATE FUNCTION billing.asked_about(payer uuid) RETURNS uuid[] LANGUAGE plpgsql STABLE AS $$
DECLARE theirs uuid[];
BEGIN
  -- Nearly always there is no question at all.
  IF NOT EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.answered_at IS NULL AND s.gone_at IS NULL) THEN
    RETURN '{}';
  END IF;
  theirs := ARRAY(SELECT m.id FROM memberships.membership m WHERE m.account_id = payer UNION SELECT s.membership_id FROM billing.split s WHERE s.account_id = payer
    UNION SELECT s.membership_id FROM memberships.membership_share s JOIN billing.account a ON a.company_id = s.company_id WHERE a.id = payer);
  RETURN ARRAY(SELECT DISTINCT s.membership_id FROM billing.said_paid s WHERE s.membership_id = ANY (theirs) AND s.answered_at IS NULL AND s.gone_at IS NULL
    AND payer IN (SELECT billing.payers_of(s.membership_id)));
END $$;

-- The day up to which files say that this payer has paid, while nobody has answered.
CREATE FUNCTION billing.said_paid_to(payer uuid) RETURNS date LANGUAGE plpgsql STABLE AS $$
DECLARE asked uuid[] := billing.asked_about(payer);
BEGIN
  IF asked = '{}' THEN
    RETURN NULL;
  END IF;
  RETURN (SELECT max(q.paid_to) FROM billing.days_in_question q WHERE q.membership_id = ANY (asked) AND q.holds);
END $$;

-- As before, and the files count like a payment that the other system took.
CREATE OR REPLACE FUNCTION billing.paid_there(payer uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.old_payment p WHERE p.account_id = payer AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p))
    OR EXISTS (SELECT 1 FROM billing.old_payment_fits f JOIN billing.old_payment p ON p.id = f.old_payment_id
      WHERE f.account_id = payer AND p.account_id IS NULL AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p))
    OR billing.said_paid_to(payer) IS NOT NULL;
END $$;

-- Whoever bills asks before. The database refuses it all the same, also to the release before this one.
CREATE FUNCTION billing.not_in_question() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.membership_id = NEW.membership_id AND s.answered_at IS NULL AND s.gone_at IS NULL AND s.paid_to >= NEW.first_day
      AND billing.settled_to(NEW.membership_id) < s.paid_to) THEN
    RAISE EXCEPTION 'somebody has to say first whether the days of membership % from % are paid', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER not_in_question BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor' AND NEW.addon_id IS NULL) EXECUTE FUNCTION billing.not_in_question();
CREATE TRIGGER not_in_question BEFORE INSERT OR UPDATE ON billing.missed_days FOR EACH ROW WHEN (NEW.how = 'billed' AND NEW.addon_id IS NULL AND NEW.change_id IS NULL) EXECUTE FUNCTION billing.not_in_question();

-- What is kept of a debt says until when it is sure, and with an open question it never is.
CREATE OR REPLACE FUNCTION billing.sure_until(d billing.debt_case) RETURNS timestamptz LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN CASE
    WHEN EXISTS (SELECT 1 FROM billing.old_payment o WHERE (o.account_id = d.account_id OR (o.account_id IS NULL AND o.id IN (SELECT f.old_payment_id FROM billing.old_payment_fits f WHERE f.account_id = d.account_id)))
      AND o.heard_by = 'notice' AND o.decided_at IS NULL) OR billing.asked_about(d.account_id) <> '{}' THEN '-infinity'
    ELSE coalesce((
      SELECT min(x.at) + interval '30 days' - interval '1 hour' FROM billing.payment_method m CROSS JOIN LATERAL (
          SELECT f.created_at AS at FROM billing.payment_failure f WHERE f.method_id = ANY (billing.same_card(m.id))
          UNION ALL SELECT p.created_at FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE f.method_id = ANY (billing.same_card(m.id))
          UNION ALL SELECT p.created_at FROM billing.payment p WHERE p.id = billing.first_try(d.account_id, m.id)) x
      WHERE m.account_id = d.account_id AND m.is_default AND m.ended_at IS NULL AND x.at > now() - interval '30 days'
        AND (m.kind <> 'card' OR billing.cannot_charge(d.account_id, NULL, 'retry') = 'rest')), 'infinity')
  END;
END $$;
CREATE FUNCTION billing.owing_said_paid() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(array_agg(DISTINCT d.account_id)) FROM came c CROSS JOIN LATERAL billing.payers_of(c.membership_id) p (account_id)
    JOIN billing.debt_case d ON d.account_id = p.account_id AND d.state = 'open' HAVING count(*) > 0;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_came AFTER INSERT ON billing.said_paid REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_said_paid();
CREATE TRIGGER owing_changed AFTER UPDATE ON billing.said_paid REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_said_paid();

-- Whoever begins to pay for a membership with an open question waits for the answer as well.
CREATE FUNCTION billing.owing_new_payer() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE asked uuid := (to_jsonb(NEW) ->> CASE WHEN TG_TABLE_NAME = 'membership' THEN 'id' ELSE 'membership_id' END)::uuid;
BEGIN
  IF EXISTS (SELECT 1 FROM billing.said_paid s WHERE s.membership_id = asked AND s.answered_at IS NULL AND s.gone_at IS NULL) THEN
    PERFORM billing.keep_owing(array_agg(d.account_id)) FROM billing.payers_of(asked) p (account_id) JOIN billing.debt_case d ON d.account_id = p.account_id AND d.state = 'open' HAVING count(*) > 0;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER owing_payer AFTER UPDATE ON memberships.membership FOR EACH ROW WHEN (OLD.account_id IS DISTINCT FROM NEW.account_id) EXECUTE FUNCTION billing.owing_new_payer();
CREATE TRIGGER owing_payer AFTER INSERT ON billing.split FOR EACH ROW EXECUTE FUNCTION billing.owing_new_payer();
CREATE TRIGGER owing_payer_changed AFTER UPDATE ON billing.split FOR EACH ROW WHEN ((OLD.account_id, OLD.ends_on) IS DISTINCT FROM (NEW.account_id, NEW.ends_on)) EXECUTE FUNCTION billing.owing_new_payer();
CREATE TRIGGER owing_payer AFTER INSERT ON memberships.membership_share FOR EACH ROW EXECUTE FUNCTION billing.owing_new_payer();
CREATE TRIGGER owing_payer_changed AFTER UPDATE ON memberships.membership_share FOR EACH ROW WHEN ((OLD.company_id, OLD.ends_on) IS DISTINCT FROM (NEW.company_id, NEW.ends_on)) EXECUTE FUNCTION billing.owing_new_payer();
