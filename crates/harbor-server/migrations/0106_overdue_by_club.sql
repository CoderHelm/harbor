-- What is overdue at each club took a second to add up for many clubs, because every payer was worked out anew. What each person
-- owes is kept by the day it had to be paid, so a list only adds up the days that are over. A day that ends changes no row.

-- What a payer owes by the day it had to be paid. Added up over the days before a day, it is what billing.overdue says for that day.
-- What was owed before any day that is known, such as money given back, stands at '-infinity'.
CREATE FUNCTION billing.due_days(payer uuid) RETURNS TABLE (due_on date, minor bigint) LANGUAGE plpgsql STABLE AS $$
DECLARE owes bigint; billed bigint; dated bigint; days date[]; more date[]; plans uuid[]; so_far bigint := 0; upto bigint;
BEGIN
  SELECT coalesce(sum(e.amount_minor), 0) INTO owes FROM billing.ledger_entry e WHERE e.account_id = payer AND e.ledger_code = 'receivable';
  IF owes <= 0 THEN
    RETURN;
  END IF;
  SELECT coalesce(sum(i.open_minor), 0), array_agg(i.due_on) FILTER (WHERE p.id IS NULL), array_agg(p.id) FILTER (WHERE p.id IS NOT NULL) INTO billed, days, plans
    FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.account_id = payer AND i.open_minor > 0;
  SELECT coalesce(sum(o.open_minor), 0), array_agg(o.due_on) INTO dated, more FROM billing.old_invoice o WHERE o.account_id = payer AND o.open_minor > 0 AND o.due_on IS NOT NULL;
  days := days || more;
  IF plans IS NOT NULL THEN
    days := days || ARRAY(SELECT t.due_on FROM billing.installment t WHERE t.plan_id = ANY (plans));
  END IF;
  IF owes > billed + dated THEN
    days := days || '-infinity'::date || ARRAY(SELECT p.day FROM billing.put_on(payer, owes - billed - dated) p);
  END IF;
  days := ARRAY(SELECT DISTINCT d FROM unnest(days) d ORDER BY d);
  FOR n IN 1 .. cardinality(days) LOOP
    -- After the last of the days all of it is overdue.
    upto := CASE WHEN n = cardinality(days) THEN owes ELSE billing.overdue(payer, days[n] + 1) END;
    IF upto <> so_far THEN
      due_on := days[n];
      minor := upto - so_far;
      so_far := upto;
      RETURN NEXT;
    END IF;
  END LOOP;
END $$;

-- Only people. Few companies owe something, so what they owe is worked out when it is asked for. Lists read this, and nothing that
-- charges or stops somebody does. No link to the account, because joining two people moves every row that has one.
CREATE TABLE billing.falls_due (
  account_id uuid NOT NULL,
  club_id    uuid NOT NULL,
  due_on     date NOT NULL,
  minor      bigint NOT NULL,
  PRIMARY KEY (account_id, due_on)
);
CREATE INDEX falls_due_club ON billing.falls_due (club_id, due_on) INCLUDE (minor);

-- The clubs of which everybody who owes has their days. A club can have very many, so an update leaves it to the regular work to
-- write them, some at a time. Until then the lists work these clubs out anew, and a change writes the days of whom it is about.
CREATE TABLE billing.falls_due_kept (
  club_id uuid PRIMARY KEY REFERENCES platform.club (id)
);

CREATE OR REPLACE FUNCTION billing.unpaid_again(who uuid[]) RETURNS void LANGUAGE plpgsql SET plan_cache_mode = force_generic_plan AS $$
BEGIN
  INSERT INTO billing.unpaid (account_id, person_id) SELECT o.account_id, o.person_id FROM billing.owing o WHERE o.person_id = ANY (who) AND o.open_minor > 0 ORDER BY o.account_id ON CONFLICT DO NOTHING;
  PERFORM 1 FROM billing.unpaid WHERE person_id = ANY (who) ORDER BY account_id FOR UPDATE;
  DELETE FROM billing.unpaid u WHERE u.person_id = ANY (who) AND NOT EXISTS (SELECT 1 FROM billing.owing o WHERE o.account_id = u.account_id AND o.person_id = u.person_id AND o.open_minor > 0);
  UPDATE billing.unpaid u SET (person_id, late_since, why, tries, told_on, invoices) = (n.person_id, n.late_since, n.why, n.tries, n.told_on, n.invoices)
    FROM billing.to_unpaid n WHERE n.person_id = ANY (who) AND n.account_id = u.account_id AND (u.*) IS DISTINCT FROM (n.*);
  WITH n AS MATERIALIZED (SELECT o.account_id, o.club_id, d.due_on, d.minor FROM billing.owing o CROSS JOIN LATERAL billing.due_days(o.account_id) d WHERE o.person_id = ANY (who) AND o.open_minor > 0),
    gone AS (DELETE FROM billing.falls_due f WHERE f.account_id IN (SELECT o.account_id FROM billing.owing o WHERE o.person_id = ANY (who))
      AND NOT EXISTS (SELECT 1 FROM n WHERE n.account_id = f.account_id AND n.due_on = f.due_on))
  INSERT INTO billing.falls_due AS f SELECT n.account_id, n.club_id, n.due_on, n.minor FROM n ORDER BY n.account_id, n.due_on
    ON CONFLICT (account_id, due_on) DO UPDATE SET club_id = excluded.club_id, minor = excluded.minor WHERE (f.club_id, f.minor) IS DISTINCT FROM (excluded.club_id, excluded.minor);
END $$;

-- The payers of a club of whom something else is kept than the bills say, with what is overdue today by both.
CREATE FUNCTION billing.falls_due_off(club uuid) RETURNS TABLE (account_id uuid, kept_minor bigint, right_minor bigint) LANGUAGE sql STABLE AS $$
  SELECT coalesce(f.account_id, n.account_id), coalesce(sum(f.minor) FILTER (WHERE f.due_on < t.today), 0)::bigint, coalesce(sum(n.minor) FILTER (WHERE n.due_on < t.today), 0)::bigint
  FROM (SELECT x.* FROM billing.falls_due x WHERE x.club_id = club) f
    FULL JOIN (SELECT o.account_id, d.due_on, d.minor FROM billing.owing o CROSS JOIN LATERAL billing.due_days(o.account_id) d WHERE o.club_id = club AND o.person_id IS NOT NULL AND o.open_minor > 0) n
      ON n.account_id = f.account_id AND n.due_on = f.due_on
    CROSS JOIN (SELECT platform.today(club) AS today) t
  GROUP BY 1 HAVING bool_or(f.minor IS DISTINCT FROM n.minor)
$$;
