-- What the old system took can fit a payer at several clubs. It belongs to none of them until a person says to whom, and
-- until then Harbor charges none of them by itself.
ALTER TABLE billing.old_payment ALTER COLUMN account_id DROP NOT NULL;
CREATE TABLE billing.old_payment_fits (
  id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  old_payment_id  uuid NOT NULL REFERENCES billing.old_payment (id) ON UPDATE CASCADE,
  account_id      uuid NOT NULL REFERENCES billing.account (id)
);
CREATE INDEX old_payment_fits_payment ON billing.old_payment_fits (old_payment_id);
CREATE INDEX old_payment_fits_account ON billing.old_payment_fits (account_id);

-- The same question as billing.beside_harbor asked until now, for a payer it may be from.
CREATE FUNCTION billing.beside_payer(p billing.old_payment, payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT p.heard_by = 'notice' AND p.cause = 'recurring' AND p.result IN ('paid', 'pending') AND p.decided_at IS NULL AND p.dispute IS DISTINCT FROM 'lost'
    AND p.amount_minor > p.refunded_minor + coalesce((SELECT sum(r.amount_minor) FROM billing.refund r WHERE r.payment_id = p.payment_id AND r.state <> 'failed'), 0)
    AND EXISTS (
      SELECT 1 FROM billing.account a CROSS JOIN LATERAL (
          SELECT charge_from FROM (
            SELECT h.charge_from, 1 AS first FROM platform.person_here h WHERE h.person_id = a.person_id AND h.club_id = a.club_id AND h.ended_at IS NULL AND h.since IS NOT NULL
            UNION ALL SELECT r.charge_from, 2 FROM platform.run_by r WHERE r.club_id = a.club_id AND r.area = 'payments') x
          ORDER BY first LIMIT 1) o
      WHERE a.id = payer AND platform.may_charge(a.club_id, a.person_id) AND p.taken_at > coalesce((
        SELECT max(coalesce(b.taken_at, b.created_at)) FROM platform.import_batch b
        WHERE b.state = 'done' AND coalesce(b.taken_at, b.created_at) < o.charge_from AND b.source IN (
          SELECT r.source FROM platform.import_record r JOIN memberships.membership m ON m.id = r.target_id WHERE r.file = 'memberships' AND m.account_id = a.id)), o.charge_from))
    AND NOT EXISTS (SELECT 1 FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id
      WHERE m.account_id = payer AND d.billed_by <> 'harbor' AND d.created_at > p.taken_at)
$$;

CREATE OR REPLACE FUNCTION billing.beside_harbor(p billing.old_payment) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN p.account_id IS NOT NULL THEN billing.beside_payer(p, p.account_id)
    ELSE EXISTS (SELECT 1 FROM billing.old_payment_fits f WHERE f.old_payment_id = p.id AND billing.beside_payer(p, f.account_id)) END
$$;

CREATE OR REPLACE FUNCTION billing.paid_there(payer uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.old_payment p WHERE p.account_id = payer AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p))
    OR EXISTS (SELECT 1 FROM billing.old_payment_fits f JOIN billing.old_payment p ON p.id = f.old_payment_id
      WHERE f.account_id = payer AND p.account_id IS NULL AND p.heard_by = 'notice' AND p.decided_at IS NULL AND billing.beside_harbor(p));
END $$;

CREATE OR REPLACE FUNCTION billing.sure_until(d billing.debt_case) RETURNS timestamptz LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN CASE
    WHEN EXISTS (SELECT 1 FROM billing.old_payment o WHERE (o.account_id = d.account_id OR (o.account_id IS NULL AND o.id IN (SELECT f.old_payment_id FROM billing.old_payment_fits f WHERE f.account_id = d.account_id)))
      AND o.heard_by = 'notice' AND o.decided_at IS NULL) THEN '-infinity'
    ELSE coalesce((
      SELECT min(x.at) + interval '30 days' - interval '1 hour' FROM billing.payment_method m CROSS JOIN LATERAL (
          SELECT f.created_at AS at FROM billing.payment_failure f WHERE f.method_id = m.id
          UNION ALL SELECT p.created_at FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE f.method_id = m.id
          UNION ALL SELECT p.created_at FROM billing.payment p WHERE p.id = billing.first_try(d.account_id, m.id)) x
      WHERE m.account_id = d.account_id AND m.is_default AND m.ended_at IS NULL AND x.at > now() - interval '30 days'
        AND (m.kind <> 'card' OR billing.cannot_charge(d.account_id, NULL, 'retry') = 'rest')), 'infinity')
  END;
END $$;

-- What is said about one of them changes what holds for each payer it may be from.
CREATE FUNCTION billing.owing_came_old_payment_fits() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(ARRAY(SELECT DISTINCT d.account_id FROM came r JOIN billing.debt_case d ON d.account_id = r.account_id AND d.state = 'open'));
  RETURN NULL;
END $$;
CREATE TRIGGER owing_came AFTER INSERT ON billing.old_payment_fits REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_came_old_payment_fits();
CREATE OR REPLACE FUNCTION billing.owing_changed_old_payment() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payers uuid[];
BEGIN
  SELECT array_agg(DISTINCT d.account_id) INTO payers
    FROM came c JOIN was w ON w.id = c.id CROSS JOIN LATERAL (
      VALUES (c.account_id), (w.account_id) UNION SELECT f.account_id FROM billing.old_payment_fits f WHERE f.old_payment_id = c.id) k (payer)
      JOIN billing.debt_case d ON d.account_id = k.payer AND d.state = 'open'
    WHERE (c.account_id, c.heard_by, c.decided_at) IS DISTINCT FROM (w.account_id, w.heard_by, w.decided_at) AND 'notice' IN (c.heard_by, w.heard_by);
  IF payers IS NOT NULL THEN
    PERFORM billing.keep_owing(payers);
  END IF;
  RETURN NULL;
END $$;
