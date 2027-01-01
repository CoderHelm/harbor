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
  -- what else these files change of the membership, while nobody has said yes to it
  differs        jsonb,
  -- the prices at which a person lets Harbor bill the days while such a change waits, from the first month on
  at_prices      bigint[],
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
    CROSS JOIN LATERAL (SELECT t.settled_to < s.paid_to AND NOT (m.state = 'ended' AND (m.ends_on IS NULL OR m.void_from IS NOT NULL)) AND (m.ends_on IS NULL OR m.ends_on > t.settled_to) AS ahead) x
    CROSS JOIN LATERAL (SELECT billing.billed_too(m.id, s.after, s.paid_to) AS too) y
  WHERE s.answered_at IS NULL AND s.gone_at IS NULL AND (x.ahead OR y.too IS NOT NULL);

-- Everybody who pays for a membership, or for a part of it, with their account at its club. A part can name the account that its payer
-- has at the club the membership came from.
CREATE FUNCTION billing.payers_of(membership uuid) RETURNS SETOF uuid LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN QUERY SELECT m.account_id FROM memberships.membership m WHERE m.id = membership
    UNION SELECT a.id FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account o ON o.id = s.account_id
      JOIN billing.account a ON a.club_id = m.club_id AND (a.id = o.id OR a.person_id = o.person_id OR a.company_id = o.company_id)
      WHERE s.membership_id = membership AND (s.ends_on IS NULL OR s.ends_on >= billing.today(m.club_id) - 62)
    UNION SELECT a.id FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account o ON o.id = m.account_id
      JOIN billing.account a ON a.company_id = s.company_id AND a.club_id = m.club_id AND a.currency = o.currency
      WHERE s.membership_id = membership AND (s.ends_on IS NULL OR s.ends_on >= billing.today(m.club_id) - 62);
END $$;

-- What a membership costs on these days as Harbor has it, each price once, the first one first. A file can name any year, so it looks five years ahead.
CREATE FUNCTION billing.prices_between(membership uuid, first_day date, last_day date) RETURNS bigint[] LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN (SELECT coalesce(array_agg(x.amount_minor ORDER BY x.n), '{}') FROM (
    SELECT p.amount_minor, min(n.n) AS n FROM generate_series(0, 60) n CROSS JOIN LATERAL memberships.price_on(membership, (first_day + make_interval(months => n.n))::date) p
    WHERE first_day + make_interval(months => n.n) <= last_day AND p.amount_minor IS NOT NULL GROUP BY p.amount_minor) x);
END $$;

-- The last of the days that Harbor still has to bill at the prices a person allowed. No other price begins before they are billed.
CREATE FUNCTION billing.at_old_prices_to(membership uuid) RETURNS date LANGUAGE plpgsql STABLE AS $$
DECLARE last_day date;
BEGIN
  SELECT max(least(s.paid_to, m.ends_on)) INTO last_day FROM billing.said_paid s JOIN memberships.membership m ON m.id = s.membership_id
    WHERE s.membership_id = membership AND s.answer = 'harbor' AND s.at_prices IS NOT NULL;
  RETURN CASE WHEN last_day IS NOT NULL AND billing.settled_to(membership) < last_day THEN last_day END;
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
    UNION SELECT s.membership_id FROM billing.account a JOIN billing.account o ON o.person_id = a.person_id JOIN billing.split s ON s.account_id = o.id WHERE a.id = payer
    UNION SELECT s.membership_id FROM billing.account a JOIN billing.account o ON o.company_id = a.company_id JOIN billing.split s ON s.account_id = o.id WHERE a.id = payer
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

-- Whoever is asked about is worked out again each time the regular work goes round, so an import and a new payer renew no row here
-- and hold no payer. Until then the kept row may lag behind, which is no fault.
CREATE OR REPLACE FUNCTION billing.owing_off(club uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT n.account_id FROM billing.owing_now(ARRAY(SELECT id FROM billing.account WHERE club_id = club)) n LEFT JOIN billing.owing o ON o.account_id = n.account_id
  WHERE CASE WHEN o.account_id IS NULL THEN n.open_minor <> 0 OR n.needs_person
    ELSE (o.club_id, o.currency, o.person_id, o.company_id, o.payer, o.open_minor, o.method_until, o.declined)
        IS DISTINCT FROM (n.club_id, n.currency, n.person_id, n.company_id, n.payer, n.open_minor, n.method_until, n.declined)
      OR (o.sure_until > now() AND n.sure_until > '-infinity' AND o.rules = n.rules AND o.needs_person <> n.needs_person) END
$$;

-- The payer up to whom the regular work came when its time was over. The next time it begins after them.
CREATE TABLE billing.owing_turn (
  one    boolean PRIMARY KEY DEFAULT true CHECK (one),
  after  uuid NOT NULL
);
