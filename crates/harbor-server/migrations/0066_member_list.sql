-- Finding members and who owes among a million.

-- The rule that nobody is twice on one membership at the same time needs an index that is slow to search by either of
-- the two alone, and the planner takes it for that all the same. As text it answers the rule and nothing else.
ALTER TABLE memberships.membership_person DROP CONSTRAINT membership_person_once,
  ADD CONSTRAINT membership_person_once EXCLUDE USING gist ((person_id::text) WITH =, (membership_id::text) WITH =, daterange(starts_on, ends_on, '[]') WITH &&);
DROP INDEX memberships.membership_person_person;
CREATE INDEX membership_person_person ON memberships.membership_person (person_id) INCLUDE (membership_id, ends_on);
CREATE INDEX membership_person_membership ON memberships.membership_person (membership_id) INCLUDE (person_id, ends_on);

-- What the list of members is searched, filtered and sorted by, one row for each of them. All of it is worked out from
-- the other tables, in the transaction that changes them. No link to the person, because joining two people moves every
-- row that has one.
CREATE TABLE people.listed (
  id           uuid PRIMARY KEY,
  last_name    text NOT NULL,
  first_name   text NOT NULL,
  -- names, addresses and numbers in lower case
  words        text NOT NULL,
  number       text NOT NULL,
  home_club_id uuid,
  -- where they are at home, have an account or a membership, also one that ended
  clubs        uuid[] NOT NULL,
  -- of the membership that says most about them
  state        text NOT NULL,
  ends_on      date,
  -- of memberships that have not ended
  plan_ids     uuid[] NOT NULL,
  -- one of these stops covering them on a day that is known
  leaves_one   boolean NOT NULL,
  company_ids  uuid[] NOT NULL,
  way_to_pay   text,
  -- an account pays for a membership that runs and costs something, and has no usual way to pay
  lacks_way    boolean NOT NULL,
  -- an account pays for a membership that nobody was ever on
  pays_for_nobody boolean NOT NULL,
  -- the last day somebody may sign for them. Whoever is not active needs nobody
  signed_until date NOT NULL,
  joined_on    date NOT NULL,
  born_on      date NOT NULL
);
CREATE INDEX listed_name ON people.listed (last_name, first_name, id);
CREATE INDEX listed_number ON people.listed (number, id);
CREATE INDEX listed_joined ON people.listed (joined_on, id);
CREATE INDEX listed_born ON people.listed (born_on, id);
CREATE INDEX listed_words ON people.listed USING gin (words gin_trgm_ops);
CREATE INDEX listed_first_begins ON people.listed (first_name text_pattern_ops);
CREATE INDEX listed_last_begins ON people.listed (last_name text_pattern_ops);
CREATE INDEX listed_home ON people.listed (home_club_id, last_name, first_name, id);
CREATE INDEX listed_clubs ON people.listed USING gin (clubs);
CREATE INDEX listed_plans ON people.listed USING gin (plan_ids);
CREATE INDEX listed_companies ON people.listed USING gin (company_ids);
CREATE INDEX listed_state ON people.listed (state, last_name, first_name, id);
CREATE INDEX listed_ends ON people.listed (ends_on) WHERE ends_on IS NOT NULL;
CREATE INDEX listed_lacks ON people.listed (id) WHERE lacks_way;
CREATE INDEX listed_unsigned ON people.listed (born_on) WHERE signed_until < 'infinity';
CREATE INDEX listed_nobody ON people.listed (id) WHERE pays_for_nobody;
CREATE INDEX membership_ends ON memberships.membership (ends_on) WHERE state = 'active' AND ends_on IS NOT NULL;
CREATE INDEX membership_waits ON memberships.membership (state) WHERE state IN ('pending', 'frozen');

CREATE VIEW people.to_list AS
  SELECT p.id, lower(p.last_name) AS last_name, lower(p.first_name) AS first_name,
    -- A number is found with and without what stands between its digits.
    lower(concat_ws(' ', p.first_name, p.last_name, p.preferred_name,
      (SELECT string_agg(value, ' ' ORDER BY value) FROM people.person_contact WHERE person_id = p.id AND ended_at IS NULL),
      (SELECT string_agg(concat_ws(' ', value, nullif(translate(value, ' -./()', ''), value)), ' ' ORDER BY value) FROM people.person_external_ref WHERE person_id = p.id))) AS words,
    coalesce((SELECT min(lower(value)) FROM people.person_external_ref WHERE person_id = p.id), '') AS number,
    p.home_club_id,
    ARRAY(SELECT p.home_club_id WHERE p.home_club_id IS NOT NULL UNION SELECT club_id FROM billing.account WHERE person_id = p.id
      UNION SELECT m.club_id FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id ORDER BY 1) AS clubs,
    CASE WHEN best.state = 'pending' THEN 'starts' ELSE coalesce(best.state, 'none') END AS state, best.ends_on,
    ARRAY(SELECT DISTINCT m.plan_id FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id
      WHERE o.person_id = p.id AND m.state <> 'ended' ORDER BY 1) AS plan_ids,
    EXISTS (SELECT 1 FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id
      WHERE o.person_id = p.id AND m.state <> 'ended' AND o.ends_on IS NOT NULL) AS leaves_one,
    ARRAY(SELECT DISTINCT company_id FROM people.company_employee WHERE person_id = p.id AND left_on IS NULL ORDER BY 1) AS company_ids,
    (SELECT CASE WHEN bool_or(a.collect = 'invoice') THEN 'invoice' WHEN bool_or(w.kind = 'card') THEN 'card' WHEN bool_or(w.kind = 'bank') THEN 'bank' WHEN count(*) > 0 THEN 'none' END
      FROM billing.account a LEFT JOIN billing.payment_method w ON w.account_id = a.id AND w.is_default WHERE a.person_id = p.id AND a.merged_into IS NULL) AS way_to_pay,
    EXISTS (SELECT 1 FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id AND m.state = 'active' JOIN catalog.plan l ON l.id = m.plan_id AND l.billing_cadence <> 'once'
      WHERE a.person_id = p.id AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id AND is_default)
        AND EXISTS (SELECT 1 FROM memberships.membership_price_line WHERE membership_id = m.id AND amount_minor > 0)) AS lacks_way,
    EXISTS (SELECT 1 FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id AND m.state IN ('active', 'frozen')
      WHERE a.person_id = p.id AND NOT EXISTS (SELECT 1 FROM memberships.membership_person WHERE membership_id = m.id)) AS pays_for_nobody,
    CASE WHEN p.status <> 'active' THEN 'infinity' ELSE coalesce((SELECT max(coalesce(ends_on, 'infinity')) FROM people.relationship WHERE to_person_id = p.id AND 'sign_for' = ANY (rights)), '-infinity') END AS signed_until,
    coalesce(p.joined_on, '-infinity') AS joined_on, coalesce(p.birth_date, 'infinity') AS born_on
  FROM people.person p LEFT JOIN LATERAL (
      SELECT m.state, m.ends_on FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id
      ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id LIMIT 1) best ON true
  WHERE p.merged_into IS NULL;

-- Works these people out anew. Whoever does so at the same moment waits, and then sees what the other one wrote.
-- Mostly it is one person, and then planning takes longer than the work. So the plan is kept.
CREATE FUNCTION people.list_again(who uuid[]) RETURNS void LANGUAGE plpgsql SET plan_cache_mode = force_generic_plan AS $$
BEGIN
  PERFORM 1 FROM people.listed WHERE id = ANY (who) ORDER BY id FOR UPDATE;
  DELETE FROM people.listed l WHERE l.id = ANY (who) AND NOT EXISTS (SELECT 1 FROM people.person p WHERE p.id = l.id AND p.merged_into IS NULL);
  INSERT INTO people.listed AS l SELECT * FROM people.to_list WHERE id = ANY (who) ORDER BY id
    ON CONFLICT (id) DO UPDATE SET (last_name, first_name, words, number, home_club_id, clubs, state, ends_on, plan_ids, leaves_one, company_ids, way_to_pay, lacks_way, pays_for_nobody, signed_until, joined_on, born_on)
      = (excluded.last_name, excluded.first_name, excluded.words, excluded.number, excluded.home_club_id, excluded.clubs, excluded.state, excluded.ends_on, excluded.plan_ids, excluded.leaves_one, excluded.company_ids, excluded.way_to_pay, excluded.lacks_way, excluded.pays_for_nobody, excluded.signed_until, excluded.joined_on, excluded.born_on)
    WHERE (l.*) IS DISTINCT FROM (excluded.*);
END $$;

-- Whom a transaction has touched. It works them out when it ends, all at once and in one order, so that two of them
-- never wait for each other.
CREATE TABLE people.touched (
  txn       xid8 NOT NULL DEFAULT pg_current_xact_id(),
  person_id uuid NOT NULL,
  -- only what they owe has changed, which the list of members does not hold
  owes      boolean NOT NULL,
  PRIMARY KEY (txn, person_id, owes)
);
-- One row for all of them, so that the work at the end is done once.
CREATE TABLE people.touching (
  txn xid8 PRIMARY KEY DEFAULT pg_current_xact_id()
);
-- Who could not be worked out then. The regular work does it again.
CREATE TABLE people.list_later (
  person_id uuid PRIMARY KEY,
  since     timestamptz NOT NULL DEFAULT now()
);

CREATE FUNCTION people.touch() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  rows jsonb[];
  ids uuid[];
BEGIN
  IF TG_OP = 'UPDATE' AND NEW IS NOT DISTINCT FROM OLD THEN RETURN NULL; END IF;
  rows := CASE TG_OP WHEN 'INSERT' THEN ARRAY[to_jsonb(NEW)] WHEN 'DELETE' THEN ARRAY[to_jsonb(OLD)] ELSE ARRAY[to_jsonb(OLD), to_jsonb(NEW)] END;
  -- The column that leads to the person: directly, by the account or by the membership.
  ids := ARRAY(SELECT (r ->> TG_ARGV[0])::uuid FROM unnest(rows) r);
  IF TG_ARGV[0] = 'account_id' THEN
    ids := ARRAY(SELECT person_id FROM billing.account WHERE id = ANY (ids));
  ELSIF TG_ARGV[1] = 'membership' THEN
    ids := ARRAY(SELECT person_id FROM memberships.membership_person WHERE membership_id = ANY (ids)
      UNION SELECT a.person_id FROM unnest(rows) r JOIN billing.account a ON a.id = (r ->> 'account_id')::uuid);
  ELSIF TG_ARGV[1] = 'payer' THEN
    ids := ids || ARRAY(SELECT a.person_id FROM unnest(rows) r JOIN memberships.membership m ON m.id = (r ->> 'membership_id')::uuid JOIN billing.account a ON a.id = m.account_id);
  ELSIF TG_ARGV[1] = 'plan' THEN
    ids := ARRAY(SELECT a.person_id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.plan_id = ANY (ids) AND m.state = 'active');
  END IF;
  INSERT INTO people.touched (person_id, owes) SELECT DISTINCT id, false FROM unnest(ids) id WHERE id IS NOT NULL ON CONFLICT DO NOTHING;
  IF FOUND THEN
    INSERT INTO people.touching DEFAULT VALUES ON CONFLICT DO NOTHING;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER touch AFTER INSERT OR UPDATE ON people.person FOR EACH ROW EXECUTE FUNCTION people.touch('id');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.person_contact FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.person_external_ref FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.company_employee FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_person FOR EACH ROW EXECUTE FUNCTION people.touch('person_id', 'payer');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OF state, club_id, plan_id, account_id, starts_on, ends_on ON memberships.membership FOR EACH ROW EXECUTE FUNCTION people.touch('id', 'membership');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_price_line FOR EACH ROW EXECUTE FUNCTION people.touch('none', 'payer');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.relationship FOR EACH ROW EXECUTE FUNCTION people.touch('to_person_id');
CREATE TRIGGER touch AFTER UPDATE OF billing_cadence ON catalog.plan FOR EACH ROW EXECUTE FUNCTION people.touch('id', 'plan');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OF person_id, club_id, collect, merged_into ON billing.account FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');
CREATE TRIGGER touch AFTER INSERT OR UPDATE OF account_id, is_default, kind ON billing.payment_method FOR EACH ROW EXECUTE FUNCTION people.touch('account_id');

-- What the list of who owes says about each payer beside the sum: since when, why, and what was done. Only for people who
-- owe. A card that has run out is told by the day it can be used until, which needs no change on that day.
CREATE TABLE billing.unpaid (
  account_id uuid PRIMARY KEY,
  person_id  uuid NOT NULL,
  -- the day the oldest part that is still open had to be paid, which can lie ahead
  late_since date,
  why        text CHECK (why IN ('no_method', 'invoice', 'closed', 'expired', 'funds', 'declined')),
  tries      int NOT NULL DEFAULT 0,
  told_on    date,
  invoices   int NOT NULL DEFAULT 0
);
CREATE INDEX unpaid_person ON billing.unpaid (person_id);
CREATE INDEX owing_of_person ON billing.owing (person_id, currency) INCLUDE (account_id, club_id, open_minor, method_until) WHERE open_minor > 0;

CREATE FUNCTION billing.why_unpaid(why text, method_until date, today date) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT CASE WHEN coalesce(why, '') NOT IN ('no_method', 'invoice') AND method_until < today THEN 'expired' ELSE why END
$$;

CREATE FUNCTION billing.unpaid_since(payer uuid) RETURNS TABLE (late_since date, invoices bigint) LANGUAGE sql STABLE AS $$
  SELECT min(x.due_on), count(*) FROM (
    SELECT CASE WHEN p.id IS NULL THEN i.due_on ELSE (SELECT min(t.due_on) FROM (SELECT due_on, sum(amount_minor) OVER (ORDER BY due_on, position) AS so_far FROM billing.installment WHERE plan_id = p.id) t
        WHERE t.so_far > p.total_minor - i.open_minor) END AS due_on
      FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.account_id = payer AND i.open_minor > 0
    UNION ALL SELECT o.due_on FROM billing.old_invoice o WHERE o.account_id = payer AND o.open_minor > 0) x
$$;

CREATE VIEW billing.to_unpaid AS
  SELECT o.account_id, o.person_id, v.late_since,
    CASE WHEN a.collect = 'invoice' THEN 'invoice' WHEN NOT EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default) THEN 'no_method'
      WHEN d.id IS NOT NULL THEN coalesce((SELECT CASE f.cause WHEN 'no_money' THEN 'funds' WHEN 'closed' THEN 'closed' WHEN 'expired' THEN 'expired' ELSE 'declined' END
        FROM billing.last_failure(a.id, d.created_at) f WHERE f.id IS NOT NULL), (SELECT 'declined' FROM billing.last_try(a.id) l WHERE l.state = 'declined')) END AS why,
    (SELECT count(*) FROM billing.payment p WHERE p.account_id = a.id AND p.created_at >= d.created_at - interval '1 minute' AND p.how IN ('card', 'bank'))::int AS tries,
    (SELECT max(x.done_on) FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.action = 'message') AS told_on, v.invoices::int
  FROM billing.owing o JOIN billing.account a ON a.id = o.account_id LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
    CROSS JOIN LATERAL billing.unpaid_since(a.id) v
  WHERE o.open_minor > 0 AND o.person_id IS NOT NULL;

-- Works out anew what is said about these people. Whoever does so at the same moment waits here too.
CREATE FUNCTION billing.unpaid_again(who uuid[]) RETURNS void LANGUAGE plpgsql SET plan_cache_mode = force_generic_plan AS $$
BEGIN
  INSERT INTO billing.unpaid (account_id, person_id) SELECT o.account_id, o.person_id FROM billing.owing o WHERE o.person_id = ANY (who) AND o.open_minor > 0 ORDER BY o.account_id ON CONFLICT DO NOTHING;
  PERFORM 1 FROM billing.unpaid WHERE person_id = ANY (who) ORDER BY account_id FOR UPDATE;
  DELETE FROM billing.unpaid u WHERE u.person_id = ANY (who) AND NOT EXISTS (SELECT 1 FROM billing.owing o WHERE o.account_id = u.account_id AND o.person_id = u.person_id AND o.open_minor > 0);
  UPDATE billing.unpaid u SET (person_id, late_since, why, tries, told_on, invoices) = (n.person_id, n.late_since, n.why, n.tries, n.told_on, n.invoices)
    FROM billing.to_unpaid n WHERE n.person_id = ANY (who) AND n.account_id = u.account_id AND (u.*) IS DISTINCT FROM (n.*);
END $$;

CREATE FUNCTION people.touch_payer() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payers uuid[];
BEGIN
  IF TG_TABLE_NAME = 'ledger_entry' THEN
    payers := ARRAY(SELECT r.account_id FROM came r WHERE r.ledger_code = 'receivable');
  ELSIF TG_TABLE_NAME = 'settlement' THEN
    payers := ARRAY(SELECT i.account_id FROM came r JOIN billing.invoice i ON i.id = r.invoice_id);
  ELSIF TG_TABLE_NAME = 'installment' THEN
    payers := ARRAY(SELECT i.account_id FROM came r JOIN billing.installment_plan p ON p.id = r.plan_id JOIN billing.invoice i ON i.id = p.invoice_id);
  ELSIF TG_TABLE_NAME = 'debt_step_done' THEN
    payers := ARRAY(SELECT d.account_id FROM came r JOIN billing.debt_case d ON d.id = r.case_id);
  ELSE
    payers := ARRAY(SELECT r.account_id FROM came r);
  END IF;
  INSERT INTO people.touched (person_id, owes) SELECT DISTINCT a.person_id, true FROM billing.account a WHERE a.id = ANY (payers) AND a.person_id IS NOT NULL ON CONFLICT DO NOTHING;
  IF FOUND THEN
    INSERT INTO people.touching DEFAULT VALUES ON CONFLICT DO NOTHING;
  END IF;
  RETURN NULL;
END $$;
DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['ledger_entry', 'settlement', 'installment', 'debt_step_done', 'debt_case', 'old_invoice', 'payment', 'payment_failure'] LOOP
    EXECUTE format('CREATE TRIGGER touch_came AFTER INSERT ON billing.%I REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION people.touch_payer()', t);
  END LOOP;
  FOREACH t IN ARRAY ARRAY['debt_case', 'old_invoice', 'payment', 'payment_failure'] LOOP
    EXECUTE format('CREATE TRIGGER touch_changed AFTER UPDATE ON billing.%I REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION people.touch_payer()', t);
  END LOOP;
END $$;

-- A list that is behind for a moment harms nobody. A payment that is not written down because of a list would.
CREATE FUNCTION people.list_touched() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  who uuid[] := ARRAY(SELECT DISTINCT person_id FROM people.touched WHERE txn = NEW.txn ORDER BY person_id);
  members uuid[] := ARRAY(SELECT person_id FROM people.touched WHERE txn = NEW.txn AND NOT owes ORDER BY person_id);
BEGIN
  DELETE FROM people.touched WHERE txn = NEW.txn;
  DELETE FROM people.touching WHERE txn = NEW.txn;
  BEGIN
    PERFORM set_config('lock_timeout', '3s', true);
    FOR n IN 0 .. (cardinality(members) - 1) / 5000 LOOP
      PERFORM people.list_again(members[n * 5000 + 1 : (n + 1) * 5000]);
    END LOOP;
    FOR n IN 0 .. (cardinality(who) - 1) / 5000 LOOP
      PERFORM billing.unpaid_again(who[n * 5000 + 1 : (n + 1) * 5000]);
    END LOOP;
  EXCEPTION WHEN others THEN
    INSERT INTO people.list_later (person_id) SELECT unnest(who) ON CONFLICT DO NOTHING;
  END;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER list_touched AFTER INSERT ON people.touching DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION people.list_touched();

INSERT INTO people.listed SELECT * FROM people.to_list;
INSERT INTO billing.unpaid SELECT * FROM billing.to_unpaid;

-- ------------------------------------------------------------ plans

-- How many are on each plan at each club, and what they are billed a month. Counted from the memberships, and kept until
-- one of them changes or a price begins or ends.
CREATE TABLE catalog.plan_count (
  plan_id      uuid NOT NULL,
  club_id      uuid NOT NULL,
  currency     char(3) NOT NULL,
  members      bigint NOT NULL,
  month_minor  bigint NOT NULL,
  PRIMARY KEY (plan_id, club_id, currency)
);
CREATE TABLE catalog.plan_counted (
  plan_id  uuid PRIMARY KEY,
  -- the last day on which no price begins or ends
  until    date NOT NULL
);
-- Plans to count again. Rows are only added by those who change something, so they never wait for each other.
CREATE TABLE catalog.plan_stale (
  plan_id  uuid NOT NULL
);
CREATE INDEX plan_stale_plan ON catalog.plan_stale (plan_id);

-- A price for a while goes before the standing one. A yearly one counts for a twelfth, and frozen memberships are not billed.
CREATE FUNCTION catalog.count_plans(plans uuid[], today date) RETURNS TABLE (plan_id uuid, club_id uuid, currency char(3), members bigint, month_minor bigint) LANGUAGE sql STABLE AS $$
  SELECT m.plan_id, m.club_id, coalesce(w.currency, l.currency, c.currency), count(*),
    round(coalesce(sum(coalesce(w.amount_minor, l.amount_minor)) FILTER (WHERE m.state = 'active'), 0) / CASE p.billing_cadence WHEN 'yearly' THEN 12 ELSE 1 END * (p.billing_cadence <> 'once')::int)::bigint
  FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.club c ON c.id = m.club_id
    LEFT JOIN memberships.membership_price_line l ON l.membership_id = m.id AND NOT l.for_a_while AND l.starts_on <= today AND (l.ends_on IS NULL OR l.ends_on >= today)
    LEFT JOIN memberships.membership_price_line w ON w.membership_id = m.id AND w.for_a_while AND w.starts_on <= today AND (w.ends_on IS NULL OR w.ends_on >= today)
  WHERE m.plan_id = ANY (plans) AND m.state IN ('active', 'frozen') GROUP BY m.plan_id, m.club_id, 3, p.billing_cadence
$$;

CREATE FUNCTION catalog.plan_counts(today date) RETURNS TABLE (plan_id uuid, club_id uuid, currency char(3), members bigint, month_minor bigint) LANGUAGE plpgsql STABLE AS $$
DECLARE again uuid[] := ARRAY(SELECT p.id FROM catalog.plan p LEFT JOIN catalog.plan_counted c ON c.plan_id = p.id
  WHERE c.until IS NULL OR c.until < today OR EXISTS (SELECT 1 FROM catalog.plan_stale s WHERE s.plan_id = p.id));
BEGIN
  RETURN QUERY SELECT c.* FROM catalog.plan_count c WHERE c.plan_id <> ALL (again);
  IF again <> '{}' THEN
    RETURN QUERY SELECT * FROM catalog.count_plans(again, today);
  END IF;
END $$;

-- The marks go first. A change that is not seen yet leaves its own, which stays for the next time.
CREATE FUNCTION catalog.keep_plan_counts(today date) RETURNS void LANGUAGE plpgsql AS $$
DECLARE again uuid[];
BEGIN
  PERFORM pg_advisory_xact_lock(hashtextextended('plan counts', 0));
  WITH gone AS (DELETE FROM catalog.plan_stale RETURNING plan_id)
    SELECT array_agg(DISTINCT x.id) INTO again FROM (SELECT plan_id FROM gone
      UNION SELECT p.id FROM catalog.plan p LEFT JOIN catalog.plan_counted c ON c.plan_id = p.id WHERE c.until IS NULL OR c.until < today) x (id);
  IF again IS NULL THEN RETURN; END IF;
  DELETE FROM catalog.plan_count WHERE plan_id = ANY (again);
  INSERT INTO catalog.plan_count SELECT * FROM catalog.count_plans(again, today);
  INSERT INTO catalog.plan_counted (plan_id, until)
    SELECT p.id, coalesce((SELECT min(least(CASE WHEN l.starts_on > today THEN l.starts_on - 1 END, CASE WHEN l.ends_on >= today THEN l.ends_on END))
      FROM memberships.membership m JOIN memberships.membership_price_line l ON l.membership_id = m.id AND (l.starts_on > today OR l.ends_on >= today)
      WHERE m.plan_id = p.id AND m.state IN ('active', 'frozen')), 'infinity') FROM catalog.plan p WHERE p.id = ANY (again)
    ON CONFLICT (plan_id) DO UPDATE SET until = excluded.until;
END $$;

CREATE FUNCTION catalog.plan_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE ids uuid[];
BEGIN
  IF TG_TABLE_NAME = 'membership' THEN
    ids := CASE TG_OP WHEN 'INSERT' THEN ARRAY[NEW.plan_id] ELSE ARRAY[OLD.plan_id, NEW.plan_id] END;
  ELSIF TG_TABLE_NAME = 'plan' THEN
    ids := ARRAY[NEW.id];
  ELSE
    ids := ARRAY(SELECT plan_id FROM memberships.membership WHERE id = CASE TG_OP WHEN 'DELETE' THEN OLD.membership_id ELSE NEW.membership_id END);
  END IF;
  INSERT INTO catalog.plan_stale (plan_id) SELECT DISTINCT id FROM unnest(ids) id WHERE NOT EXISTS (SELECT 1 FROM catalog.plan_stale s WHERE s.plan_id = id AND s.xmin = pg_current_xact_id()::xid);
  RETURN NULL;
END $$;
CREATE TRIGGER plan_changed AFTER INSERT ON memberships.membership FOR EACH ROW EXECUTE FUNCTION catalog.plan_changed();
CREATE TRIGGER plan_changed_after AFTER UPDATE ON memberships.membership FOR EACH ROW
  WHEN ((OLD.plan_id, OLD.club_id, OLD.state) IS DISTINCT FROM (NEW.plan_id, NEW.club_id, NEW.state)) EXECUTE FUNCTION catalog.plan_changed();
CREATE TRIGGER plan_changed AFTER INSERT OR UPDATE OR DELETE ON memberships.membership_price_line FOR EACH ROW EXECUTE FUNCTION catalog.plan_changed();
CREATE TRIGGER plan_changed AFTER UPDATE ON catalog.plan FOR EACH ROW WHEN (OLD.billing_cadence <> NEW.billing_cadence) EXECUTE FUNCTION catalog.plan_changed();

SELECT catalog.keep_plan_counts(platform.today(NULL));
