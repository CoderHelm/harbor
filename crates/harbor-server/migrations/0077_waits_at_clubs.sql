-- What waits at each club, found without reading all of its payments.

-- Payments that were taken and are in no payout and no deposit yet.
CREATE TABLE billing.not_banked (
  payment_id          uuid PRIMARY KEY REFERENCES billing.payment (id),
  club_id             uuid NOT NULL REFERENCES platform.club (id),
  -- by card or bank account, so that a payout has to bring it
  by_card             boolean NOT NULL,
  provider_account_id uuid,
  since               timestamptz NOT NULL,
  -- the day at the club
  taken_on            date
);
CREATE INDEX not_banked_by_hand ON billing.not_banked (club_id) WHERE NOT by_card;
CREATE INDEX not_banked_provider ON billing.not_banked (provider_account_id, taken_on) WHERE by_card;
CREATE VIEW billing.not_banked_now AS
  SELECT p.id AS payment_id, p.club_id, p.how IN ('card', 'bank') AS by_card, p.provider_account_id, coalesce(p.settled_at, p.created_at) AS since,
    coalesce(p.received_on, (p.settled_at AT TIME ZONE c.time_zone)::date) AS taken_on
  FROM billing.payment p JOIN platform.club c ON c.id = p.club_id
  WHERE p.state = 'paid' AND p.cause NOT IN ('history', 'deposit') AND NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE payment_id = p.id)
    AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id);
CREATE FUNCTION billing.keep_not_banked(payment uuid) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.not_banked AS n SELECT * FROM billing.not_banked_now WHERE payment_id = payment
    ON CONFLICT (payment_id) DO UPDATE SET (club_id, by_card, provider_account_id, since, taken_on) = (excluded.club_id, excluded.by_card, excluded.provider_account_id, excluded.since, excluded.taken_on);
  IF NOT FOUND THEN
    DELETE FROM billing.not_banked n WHERE n.payment_id = payment AND NOT EXISTS (SELECT 1 FROM billing.not_banked_now w WHERE w.payment_id = payment);
  END IF;
END $$;
CREATE FUNCTION billing.not_banked_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_not_banked((to_jsonb(NEW) ->> CASE TG_TABLE_NAME WHEN 'payment' THEN 'id' ELSE 'payment_id' END)::uuid);
  RETURN NULL;
END $$;
CREATE TRIGGER payment_not_banked_first AFTER INSERT ON billing.payment FOR EACH ROW WHEN (NEW.state = 'paid') EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER payment_not_banked_next AFTER UPDATE ON billing.payment FOR EACH ROW
  WHEN ('paid' IN (OLD.state, NEW.state) AND (OLD.state, OLD.settled_at, OLD.received_on) IS DISTINCT FROM (NEW.state, NEW.settled_at, NEW.received_on)) EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER payout_line_banked AFTER INSERT OR UPDATE OF payment_id ON billing.payout_line FOR EACH ROW
  WHEN (NEW.payment_id IS NOT NULL) EXECUTE FUNCTION billing.not_banked_changed();
CREATE TRIGGER deposit_payment_banked AFTER INSERT ON billing.deposit_payment FOR EACH ROW EXECUTE FUNCTION billing.not_banked_changed();

-- For each provider account whose payouts have named a payment: how many days pass from the payment to the payout. Nineteen
-- out of twenty took no longer, in the ninety days up to the last payout. `first` is the first payout anybody heard of.
CREATE TABLE billing.payout_usual (
  provider_account_id uuid PRIMARY KEY REFERENCES billing.provider_account (id),
  first               date NOT NULL,
  days                int NOT NULL
);
CREATE VIEW billing.payout_usual_now AS
  SELECT provider_account_id, first, (percentile_disc(0.95) WITHIN GROUP (ORDER BY took))::int AS days FROM (
    SELECT o.provider_account_id, o.arrived_on, greatest(o.arrived_on - (p.settled_at AT TIME ZONE c.time_zone)::date, 1) AS took,
      min(o.arrived_on) OVER every AS first, max(o.arrived_on) OVER every AS last
    FROM billing.payout o JOIN billing.payout_line l ON l.payout_id = o.id AND l.kind = 'payment' JOIN billing.payment p ON p.id = l.payment_id JOIN platform.club c ON c.id = p.club_id
    WINDOW every AS (PARTITION BY o.provider_account_id)) x
  WHERE arrived_on > last - 90 GROUP BY provider_account_id, first;
CREATE FUNCTION billing.keep_payout_usual(account uuid) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  -- Whoever comes second waits, and then sees the payout of the first.
  PERFORM pg_advisory_xact_lock(hashtextextended('billing.payout_usual ' || account, 0));
  INSERT INTO billing.payout_usual SELECT * FROM billing.payout_usual_now WHERE provider_account_id = account
    ON CONFLICT (provider_account_id) DO UPDATE SET (first, days) = (excluded.first, excluded.days);
  IF NOT FOUND THEN
    DELETE FROM billing.payout_usual WHERE provider_account_id = account;
  END IF;
END $$;
CREATE FUNCTION billing.payout_usual_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_TABLE_NAME = 'payout' THEN
    PERFORM billing.keep_payout_usual(NEW.provider_account_id);
  ELSE
    PERFORM billing.keep_payout_usual(provider_account_id) FROM billing.payout WHERE id = NEW.payout_id;
  END IF;
  RETURN NULL;
END $$;
-- At the end of the transaction, when all lines of the payout are there.
CREATE CONSTRAINT TRIGGER payout_usual_first AFTER INSERT ON billing.payout DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.payout_usual_changed();
CREATE CONSTRAINT TRIGGER payout_usual_next AFTER UPDATE OF payment_id ON billing.payout_line DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
  WHEN (OLD.payment_id IS DISTINCT FROM NEW.payment_id) EXECUTE FUNCTION billing.payout_usual_changed();

INSERT INTO billing.not_banked SELECT * FROM billing.not_banked_now;
INSERT INTO billing.payout_usual SELECT * FROM billing.payout_usual_now;

-- Puts both right for a club, and gives back how many rows were not.
CREATE FUNCTION billing.mend_banked(club uuid) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE
  payments uuid[] := ARRAY(SELECT DISTINCT payment_id FROM (
    (SELECT * FROM billing.not_banked_now WHERE club_id = club EXCEPT SELECT * FROM billing.not_banked WHERE club_id = club)
    UNION ALL (SELECT * FROM billing.not_banked WHERE club_id = club EXCEPT SELECT * FROM billing.not_banked_now WHERE club_id = club)) x);
  accounts uuid[] := ARRAY(SELECT v.id FROM billing.provider_account v LEFT JOIN billing.payout_usual k ON k.provider_account_id = v.id
    LEFT JOIN LATERAL (SELECT * FROM billing.payout_usual_now WHERE provider_account_id = v.id) n ON true
    WHERE v.club_id = club AND (k.first, k.days) IS DISTINCT FROM (n.first, n.days));
  one uuid;
BEGIN
  FOREACH one IN ARRAY payments LOOP PERFORM billing.keep_not_banked(one); END LOOP;
  FOREACH one IN ARRAY accounts LOOP PERFORM billing.keep_payout_usual(one); END LOOP;
  RETURN cardinality(payments) + cardinality(accounts);
END $$;

CREATE INDEX owing_person_needed ON billing.owing (club_id, account_id) WHERE needs_person;
CREATE INDEX payment_look ON billing.payment (club_id) WHERE look IS NOT NULL;
CREATE INDEX payment_unanswered ON billing.payment (club_id) WHERE state IN ('sent', 'unknown', 'pending');
CREATE INDEX refund_unanswered ON billing.refund (payment_id) WHERE state IN ('sent', 'unknown');
CREATE INDEX dispute_open ON billing.dispute (payment_id) WHERE state = 'open';
CREATE INDEX payment_failure_open ON billing.payment_failure (payment_id) WHERE lifted_at IS NULL AND next IN ('person', 'stop');
CREATE INDEX deposit_waiting ON billing.deposit (club_id) WHERE state = 'waiting';
CREATE INDEX payout_account ON billing.payout (provider_account_id, arrived_on);

-- Whoever a run left out because something went wrong each time. Nearly all of them were billed since.
CREATE INDEX run_item_left_out ON billing.run_item (run_id) WHERE state = 'held' AND tries > 0;
CREATE INDEX membership_change_owes ON memberships.membership_change (membership_id) WHERE kind IN ('buy_out', 'add_addon');
-- Who `left_over` counts: payers, memberships and bookings. Somebody an older run left out as well is counted once by it.
-- For runs that ended before this, only those who were left out: counting somebody twice is better than hiding them.
ALTER TABLE billing.run ADD COLUMN left_who uuid[] NOT NULL DEFAULT '{}';
UPDATE billing.run r SET left_who = ARRAY(SELECT DISTINCT x.id FROM billing.run_item i CROSS JOIN LATERAL unnest(i.account_id || i.memberships) x(id)
  WHERE i.run_id = r.id AND i.state = 'held') WHERE r.left_over > 0;
