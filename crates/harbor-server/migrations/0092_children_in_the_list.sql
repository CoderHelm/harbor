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
  PERFORM people.open_again(who);
END $$;

CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.household_member FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');


-- Rights over somebody that nobody at the club has confirmed, and whoever acts or pays for others with an email nobody has
-- decided about. A large import brings hundreds of thousands of them, so they are kept beside the list of members, worked out
-- in the same way and at the same moment. What depends on the day is worked out when they are read.
CREATE TABLE people.open_right (
  id           uuid PRIMARY KEY,
  holder_id    uuid NOT NULL,
  person_id    uuid NOT NULL,
  -- of the holder, in lower case
  last_name    text NOT NULL,
  first_name   text NOT NULL,
  person_last  text NOT NULL,
  person_first text NOT NULL,
  words        text NOT NULL,
  -- where the holder is at home
  home_club_id uuid,
  rights       text[] NOT NULL,
  ends_on      date,
  -- nobody has decided whose an email of the holder is
  email_open   boolean NOT NULL,
  -- the first day on which the holder is old enough for these rights
  grown_on     date NOT NULL,
  -- a key, a feed or a script brought something of the holder
  from_program boolean NOT NULL,
  -- of the holder and everybody they hold rights over, as in people.listed: all of these clubs have a say
  clubs        uuid[] NOT NULL,
  -- when it is the same single club for all of them
  one_club     uuid,
  -- each of them is at one of these clubs
  all_placed   boolean NOT NULL,
  plan_ids     uuid[] NOT NULL,
  -- one of the memberships or rights behind that has a last day, so it depends on the day too
  by_day       boolean NOT NULL,
  -- the import that brought it, while it is as that brought it
  import_id    uuid,
  changed_at   timestamptz NOT NULL
);
CREATE INDEX open_right_name ON people.open_right (last_name, first_name, id);
CREATE INDEX open_right_holder ON people.open_right (holder_id);
CREATE INDEX open_right_person ON people.open_right (person_id);
CREATE INDEX open_right_import ON people.open_right (import_id, id);

-- Each of these people once.
CREATE TABLE people.open_person (
  id           uuid PRIMARY KEY,
  last_name    text NOT NULL,
  first_name   text NOT NULL,
  -- their names and emails. Whom they act for may be known at another club only
  words        text NOT NULL,
  home_club_id uuid,
  from_program boolean NOT NULL,
  -- nobody has decided whose an email of theirs is
  email_open   boolean NOT NULL,
  -- all that they may do for others, confirmed or not
  rights       text[] NOT NULL,
  -- the last day of the rights that wait, and of those among them that no import brought as they are. Minus infinity when there is none
  open_until   date NOT NULL,
  alone_until  date NOT NULL,
  -- the first day on which they are old enough, and the last day of the rights that need it
  grown_on     date NOT NULL,
  grown_until  date NOT NULL,
  -- as in people.open_right
  clubs        uuid[] NOT NULL,
  one_club     uuid,
  plan_ids     uuid[] NOT NULL,
  by_day       boolean NOT NULL
);
CREATE INDEX open_person_name ON people.open_person (last_name, first_name, id);
CREATE INDEX open_person_first ON people.open_person ((CASE WHEN from_program THEN '0' ELSE '1' END), last_name, first_name, id);

-- Who has a say about what somebody may do for others.
CREATE VIEW people.has_a_say AS
  SELECT f.id, say.* FROM people.person f
    CROSS JOIN LATERAL (SELECT coalesce(array_agg(DISTINCT c ORDER BY c) FILTER (WHERE c IS NOT NULL), '{}') AS clubs, coalesce(array_agg(DISTINCT l ORDER BY l) FILTER (WHERE l IS NOT NULL), '{}') AS plan_ids, coalesce(bool_or(x.by_day), false) AS by_day,
        coalesce(bool_and(cardinality(x.clubs) > 0), false) AS all_placed
      FROM (SELECT f.id, false AS by_day UNION ALL SELECT t.to_person_id, t.ends_on IS NOT NULL FROM people.relationship t WHERE t.from_person_id = f.id AND t.rights <> '{}') w (id, ends)
        CROSS JOIN LATERAL (SELECT clubs, plan_ids, leaves_one OR w.ends AS by_day FROM people.listed WHERE id = w.id) x
        LEFT JOIN LATERAL unnest(x.clubs, x.plan_ids) u (c, l) ON true) say;

CREATE VIEW people.to_open_right AS
  SELECT r.id, f.id AS holder_id, o.id AS person_id, lower(f.last_name) AS last_name, lower(f.first_name) AS first_name, lower(o.last_name) AS person_last, lower(o.first_name) AS person_first,
    lower(concat_ws(' ', f.first_name, f.last_name, o.first_name, o.last_name)) AS words, f.home_club_id, r.rights, r.ends_on,
    EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = f.id AND c.kind = 'email' AND c.ended_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM people.email_decision d WHERE d.person_id = f.id AND d.email = lower(c.value))) AS email_open,
    CASE WHEN r.rights && ARRAY['sign_for', 'pay_for'] AND f.birth_date IS NOT NULL THEN people.adult_on(f.birth_date) ELSE '-infinity' END AS grown_on,
    people.from_a_program(f.id) AS from_program, say.clubs,
    CASE WHEN say.all_placed AND cardinality(say.clubs) = 1 THEN say.clubs[1] END AS one_club, say.all_placed, say.plan_ids, say.by_day,
    (SELECT i.batch_id FROM platform.import_record i WHERE i.target_id = r.id AND i.file = 'relationships' AND i.gone_at IS NULL AND i.target_version = r.version ORDER BY i.batch_id DESC LIMIT 1) AS import_id,
    r.updated_at AS changed_at
  FROM people.relationship r JOIN people.person f ON f.id = r.from_person_id AND f.status = 'active' JOIN people.person o ON o.id = r.to_person_id AND o.status = 'active'
    JOIN people.has_a_say say ON say.id = f.id
  WHERE NOT r.confirmed AND r.rights <> '{}';

CREATE VIEW people.to_open_person AS
  SELECT p.id, lower(p.last_name) AS last_name, lower(p.first_name) AS first_name,
    lower(concat_ws(' ', p.first_name, p.last_name, (SELECT string_agg(value, ' ' ORDER BY value) FROM people.person_contact WHERE person_id = p.id AND kind = 'email' AND ended_at IS NULL))) AS words,
    p.home_club_id, people.from_a_program(p.id) AS from_program, mail.open AND (does.rights <> '{}' OR pays.others) AS email_open,
    ARRAY(SELECT unnest(does.rights) UNION SELECT 'pay_for' WHERE pays.others ORDER BY 1) AS rights,
    coalesce(waits.open_until, '-infinity') AS open_until, coalesce(waits.alone_until, '-infinity') AS alone_until, coalesce(waits.grown_on, '-infinity') AS grown_on, coalesce(waits.grown_until, '-infinity') AS grown_until,
    say.clubs, CASE WHEN say.all_placed AND cardinality(say.clubs) = 1 THEN say.clubs[1] END AS one_club, say.plan_ids, say.by_day
  FROM people.person p JOIN people.has_a_say say ON say.id = p.id
    CROSS JOIN LATERAL (SELECT EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = p.id AND c.kind = 'email' AND c.ended_at IS NULL
      AND NOT EXISTS (SELECT 1 FROM people.email_decision d WHERE d.person_id = p.id AND d.email = lower(c.value))) AS open) mail
    CROSS JOIN LATERAL (SELECT ARRAY(SELECT DISTINCT unnest(rights) FROM people.relationship WHERE from_person_id = p.id ORDER BY 1) AS rights) does
    CROSS JOIN LATERAL (SELECT EXISTS (SELECT 1 FROM billing.account a JOIN memberships.membership m ON m.account_id = a.id AND m.state <> 'ended' JOIN memberships.membership_person mp ON mp.membership_id = m.id AND mp.person_id <> p.id
      WHERE a.person_id = p.id) AS others) pays
    CROSS JOIN LATERAL (SELECT max(coalesce(ends_on, 'infinity')) AS open_until, max(coalesce(ends_on, 'infinity')) FILTER (WHERE import_id IS NULL) AS alone_until,
      max(grown_on) AS grown_on, max(coalesce(ends_on, 'infinity')) FILTER (WHERE grown_on > '-infinity') AS grown_until FROM people.open_right WHERE holder_id = p.id) waits
  WHERE p.status = 'active' AND (waits.open_until IS NOT NULL OR mail.open AND (does.rights <> '{}' OR pays.others));

-- Whoever holds a right over one of these people is worked out with them.
CREATE FUNCTION people.open_again(who uuid[]) RETURNS void LANGUAGE plpgsql SET plan_cache_mode = force_generic_plan AS $$
DECLARE
  them uuid[] := ARRAY(SELECT unnest(who) UNION SELECT from_person_id FROM people.relationship WHERE to_person_id = ANY (who) AND rights <> '{}' ORDER BY 1);
BEGIN
  DELETE FROM people.open_right r WHERE r.id = ANY (ARRAY(SELECT id FROM people.open_right WHERE holder_id = ANY (them) UNION SELECT id FROM people.open_right WHERE person_id = ANY (who)))
    AND NOT EXISTS (SELECT 1 FROM people.relationship t JOIN people.person f ON f.id = t.from_person_id AND f.status = 'active' JOIN people.person o ON o.id = t.to_person_id AND o.status = 'active'
      WHERE t.id = r.id AND NOT t.confirmed AND t.rights <> '{}');
  INSERT INTO people.open_right AS r SELECT * FROM people.to_open_right WHERE holder_id = ANY (them) ORDER BY id
    ON CONFLICT (id) DO UPDATE SET (holder_id, person_id, last_name, first_name, person_last, person_first, words, home_club_id, rights, ends_on, email_open, grown_on, from_program, clubs, one_club, all_placed, plan_ids, by_day, import_id, changed_at)
      = (excluded.holder_id, excluded.person_id, excluded.last_name, excluded.first_name, excluded.person_last, excluded.person_first, excluded.words, excluded.home_club_id, excluded.rights, excluded.ends_on,
         excluded.email_open, excluded.grown_on, excluded.from_program, excluded.clubs, excluded.one_club, excluded.all_placed, excluded.plan_ids, excluded.by_day, excluded.import_id, excluded.changed_at)
    WHERE (r.*) IS DISTINCT FROM (excluded.*);
  -- These are worked out from the rights above.
  DELETE FROM people.open_person e WHERE e.id = ANY (them) AND NOT EXISTS (SELECT 1 FROM people.to_open_person t WHERE t.id = e.id);
  INSERT INTO people.open_person AS e SELECT * FROM people.to_open_person WHERE id = ANY (them) ORDER BY id
    ON CONFLICT (id) DO UPDATE SET (last_name, first_name, words, home_club_id, from_program, email_open, rights, open_until, alone_until, grown_on, grown_until, clubs, one_club, plan_ids, by_day)
      = (excluded.last_name, excluded.first_name, excluded.words, excluded.home_club_id, excluded.from_program, excluded.email_open, excluded.rights, excluded.open_until, excluded.alone_until, excluded.grown_on, excluded.grown_until,
         excluded.clubs, excluded.one_club, excluded.plan_ids, excluded.by_day)
    WHERE (e.*) IS DISTINCT FROM (excluded.*);
END $$;

CREATE TRIGGER touch AFTER INSERT OR UPDATE OR DELETE ON people.email_decision FOR EACH ROW EXECUTE FUNCTION people.touch('person_id');
-- Whoever holds no right any more. Of a right that is new, `open_again` finds the holder.
CREATE TRIGGER touch_holder_gone AFTER DELETE ON people.relationship FOR EACH ROW EXECUTE FUNCTION people.touch('from_person_id');
CREATE TRIGGER touch_holder AFTER UPDATE OF from_person_id, rights ON people.relationship FOR EACH ROW WHEN ((OLD.from_person_id, OLD.rights) IS DISTINCT FROM (NEW.from_person_id, NEW.rights))
  EXECUTE FUNCTION people.touch('from_person_id');

-- A later import can bring the same row again without changing it. That matters only to whoever still waits here.
CREATE FUNCTION people.touch_brought() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  who uuid := CASE NEW.file WHEN 'contacts' THEN (SELECT person_id FROM people.person_contact WHERE id = NEW.target_id) ELSE (SELECT from_person_id FROM people.relationship WHERE id = NEW.target_id) END;
BEGIN
  IF EXISTS (SELECT 1 FROM people.open_right WHERE holder_id = who) OR EXISTS (SELECT 1 FROM people.open_person WHERE id = who) THEN
    INSERT INTO people.touched (person_id, owes) VALUES (who, false) ON CONFLICT DO NOTHING;
    IF FOUND THEN
      INSERT INTO people.touching DEFAULT VALUES ON CONFLICT DO NOTHING;
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER touch_brought AFTER INSERT OR UPDATE OF target_id, target_version, batch_id, gone_at ON platform.import_record FOR EACH ROW WHEN (NEW.file IN ('contacts', 'relationships'))
  EXECUTE FUNCTION people.touch_brought();

-- Confirming the rights of one import together. It goes on by itself, some hundreds at a time.
CREATE TABLE people.right_run (
  id          uuid PRIMARY KEY,
  import_id   uuid NOT NULL REFERENCES platform.import_batch (id),
  -- who asked for it, how they know, and the clubs they look after. Null is every club
  asked_by    jsonb NOT NULL,
  how         text NOT NULL,
  clubs       uuid[],
  -- what changed after this moment was not seen by them and is left out
  as_of       timestamptz NOT NULL,
  asked       bigint NOT NULL,
  -- those of the import that had to be looked at one by one
  left_out    bigint NOT NULL,
  confirmed   bigint NOT NULL DEFAULT 0,
  -- the last one that was looked at
  after       uuid,
  state       text NOT NULL DEFAULT 'running' CHECK (state IN ('running', 'done', 'stopped')),
  started_at  timestamptz NOT NULL DEFAULT now(),
  worked_at   timestamptz NOT NULL DEFAULT now(),
  finished_at timestamptz
);
CREATE UNIQUE INDEX right_run_one ON people.right_run (import_id) WHERE state = 'running';
CREATE INDEX right_run_import ON people.right_run (import_id, started_at DESC);

INSERT INTO people.open_right SELECT * FROM people.to_open_right;
INSERT INTO people.open_person SELECT * FROM people.to_open_person;
SELECT people.list_again(ARRAY(SELECT p.id FROM people.person p WHERE p.merged_into IS NULL AND (p.birth_date IS NULL
  OR EXISTS (SELECT 1 FROM people.relationship t WHERE t.to_person_id = p.id AND 'sign_for' = ANY (t.rights) AND NOT t.confirmed))));
