-- The list of members knows a child as the rest of Harbor does: by the birth date, and without one by what staff said or by
-- what else is known. And a right to sign that nobody at the club has confirmed is no right yet.

ALTER TABLE people.listed ADD COLUMN said_child boolean NOT NULL DEFAULT false;
CREATE INDEX listed_said_child ON people.listed (id) WHERE said_child;

CREATE OR REPLACE VIEW people.to_list AS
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
    CASE WHEN p.status <> 'active' THEN 'infinity' ELSE coalesce((SELECT max(coalesce(ends_on, 'infinity')) FROM people.relationship WHERE to_person_id = p.id AND 'sign_for' = ANY (rights) AND confirmed), '-infinity') END AS signed_until,
    coalesce(p.joined_on, '-infinity') AS joined_on, coalesce(p.birth_date, 'infinity') AS born_on,
    p.birth_date IS NULL AND NOT coalesce(p.adult_said, (SELECT looks_adult FROM people.adult_now WHERE person_id = p.id)) AS said_child
  FROM people.person p LEFT JOIN LATERAL (
      SELECT m.state, m.ends_on FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id WHERE o.person_id = p.id
      ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id LIMIT 1) best ON true
  WHERE p.merged_into IS NULL;

CREATE OR REPLACE FUNCTION people.list_again(who uuid[]) RETURNS void LANGUAGE plpgsql SET plan_cache_mode = force_generic_plan AS $$
BEGIN
  PERFORM 1 FROM people.listed WHERE id = ANY (who) ORDER BY id FOR UPDATE;
  DELETE FROM people.listed l WHERE l.id = ANY (who) AND NOT EXISTS (SELECT 1 FROM people.person p WHERE p.id = l.id AND p.merged_into IS NULL);
  INSERT INTO people.listed AS l SELECT * FROM people.to_list WHERE id = ANY (who) ORDER BY id
    ON CONFLICT (id) DO UPDATE SET (last_name, first_name, words, number, home_club_id, clubs, state, ends_on, plan_ids, leaves_one, company_ids, way_to_pay, lacks_way, pays_for_nobody, signed_until, joined_on, born_on, said_child)
      = (excluded.last_name, excluded.first_name, excluded.words, excluded.number, excluded.home_club_id, excluded.clubs, excluded.state, excluded.ends_on, excluded.plan_ids, excluded.leaves_one, excluded.company_ids, excluded.way_to_pay, excluded.lacks_way, excluded.pays_for_nobody, excluded.signed_until, excluded.joined_on, excluded.born_on, excluded.said_child)
    WHERE (l.*) IS DISTINCT FROM (excluded.*);
END $$;

CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.household_member FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');

SELECT people.list_again(ARRAY(SELECT p.id FROM people.person p WHERE p.merged_into IS NULL AND (p.birth_date IS NULL
  OR EXISTS (SELECT 1 FROM people.relationship t WHERE t.to_person_id = p.id AND 'sign_for' = ANY (t.rights) AND NOT t.confirmed))));
