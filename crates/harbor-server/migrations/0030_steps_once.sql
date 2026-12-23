-- What was done about a debt stays done when a club changes its steps. A step keeps its id for as long as it is
-- the same step to the club, and the record of a debt says what was done, not only by which row.
ALTER TABLE billing.debt_step
  -- since when it is on this day
  ADD COLUMN set_at timestamptz NOT NULL DEFAULT '-infinity',
  -- its place among the steps of the same day
  ADD COLUMN place int NOT NULL DEFAULT 0,
  -- the row that is this step now
  ADD COLUMN became uuid REFERENCES billing.debt_step (id);
ALTER TABLE billing.debt_step ALTER COLUMN set_at SET DEFAULT now();

ALTER TABLE billing.debt_step_done
  ADD COLUMN action text,
  ADD COLUMN message text,
  ADD COLUMN after_days int;
UPDATE billing.debt_step_done d SET action = s.action, message = s.message, after_days = s.after_days FROM billing.debt_step s WHERE s.id = d.step_id;
ALTER TABLE billing.debt_step_done ALTER COLUMN action SET NOT NULL, ALTER COLUMN after_days SET NOT NULL;

CREATE FUNCTION billing.say_what_was_done() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.action IS NULL THEN
    SELECT s.action, s.message, s.after_days INTO NEW.action, NEW.message, NEW.after_days FROM billing.debt_step s WHERE s.id = NEW.step_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER say_what_was_done BEFORE INSERT ON billing.debt_step_done FOR EACH ROW EXECUTE FUNCTION billing.say_what_was_done();

-- The steps a debt still has before it. A step counts for a debt that reaches its day after it was set, and for every
-- debt that began later. It never runs late for one that was past that day already.
CREATE FUNCTION billing.steps_left(d billing.debt_case) RETURNS SETOF billing.debt_step LANGUAGE sql STABLE AS $$
  SELECT s.* FROM billing.debt_step s JOIN platform.club c ON c.id = s.club_id
  WHERE s.club_id = d.club_id AND s.ended_at IS NULL
    AND (d.created_at >= s.set_at OR d.opened_on + s.after_days > (s.set_at AT TIME ZONE c.time_zone)::date)
    AND NOT EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id
      AND (x.step_id = s.id OR (x.action = s.action AND x.message IS NOT DISTINCT FROM s.message AND x.after_days = s.after_days)))
$$;

-- The same as before, by what is left of the steps and by what was done.
CREATE OR REPLACE FUNCTION billing.needs_person(d billing.debt_case) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.account_id = d.account_id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop'))
    OR billing.not_tried(d) IS NOT NULL
    OR (NOT billing.try_allowed(d.account_id) AND (d.promises_broken > 0
      OR EXISTS (SELECT 1 FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.action = 'person')
      OR (d.promised_on IS NULL AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending'))
        AND NOT EXISTS (SELECT 1 FROM billing.steps_left(d)))))
$$;

-- Which step each line of a new list is. First one that does the same on the same day, then one that was moved, then
-- one that was taken out before and is put back, the last one taken out first. A line that is none of these is new.
CREATE FUNCTION billing.same_steps(live uuid[], gone uuid[], days int[], actions text[], messages text[])
RETURNS TABLE (nr bigint, step uuid, same_day boolean) LANGUAGE sql STABLE AS $$
  WITH line AS (
    SELECT x.nr, x.day, x.what, coalesce(x.message, '') AS message FROM unnest(days, actions, messages) WITH ORDINALITY AS x (day, what, message, nr)
  ), old AS (
    SELECT id, after_days AS day, action AS what, coalesce(message, '') AS message, ended_at, id = ANY(live) AS live
    FROM billing.debt_step WHERE id = ANY(live) OR id = ANY(gone)
  ), same AS (
    SELECT l.nr, o.id FROM (SELECT *, row_number() OVER (PARTITION BY what, message, day ORDER BY nr) AS n FROM line) l
    JOIN (SELECT *, row_number() OVER (PARTITION BY what, message, day ORDER BY id) AS n FROM old WHERE old.live) o USING (what, message, day, n)
  ), moved AS (
    SELECT l.nr, o.id FROM (SELECT *, row_number() OVER (PARTITION BY what, message ORDER BY day, nr) AS n FROM line WHERE line.nr NOT IN (SELECT same.nr FROM same)) l
    JOIN (SELECT *, row_number() OVER (PARTITION BY what, message ORDER BY day, id) AS n FROM old WHERE old.live AND old.id NOT IN (SELECT same.id FROM same)) o USING (what, message, n)
  ), back AS (
    SELECT l.nr, o.id FROM (SELECT *, row_number() OVER (PARTITION BY what, message ORDER BY day, nr) AS n FROM line
        WHERE line.nr NOT IN (SELECT same.nr FROM same UNION ALL SELECT moved.nr FROM moved)) l
    JOIN (SELECT *, row_number() OVER (PARTITION BY what, message ORDER BY ended_at DESC, day, id) AS n FROM old WHERE NOT old.live) o USING (what, message, n)
  )
  SELECT same.nr, same.id, true FROM same UNION ALL SELECT moved.nr, moved.id, false FROM moved UNION ALL SELECT back.nr, back.id, false FROM back
$$;

-- Puts a new list of steps in place of the one there is.
CREATE FUNCTION billing.set_steps(at_club uuid, days int[], actions text[], messages text[]) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  live uuid[];
  gone uuid[];
  kept uuid[] := '{}';
  line record;
BEGIN
  -- Two people who save at once take turns, and the second starts from what the first one saved.
  PERFORM 1 FROM billing.club_settings WHERE club_id = at_club FOR UPDATE;
  SELECT coalesce(array_agg(id) FILTER (WHERE ended_at IS NULL), '{}'), coalesce(array_agg(id) FILTER (WHERE ended_at IS NOT NULL AND became IS NULL), '{}')
    INTO live, gone FROM billing.debt_step WHERE club_id = at_club;
  FOR line IN
    SELECT x.nr, x.day, x.what, x.message, coalesce(s.step, gen_random_uuid()) AS id, s.step IS NULL AS is_new, s.same_day
    FROM unnest(days, actions, messages) WITH ORDINALITY AS x (day, what, message, nr) LEFT JOIN billing.same_steps(live, gone, days, actions, messages) s ON s.nr = x.nr
  LOOP
    kept := kept || line.id;
    IF line.is_new THEN
      INSERT INTO billing.debt_step (id, club_id, after_days, action, message, place) VALUES (line.id, at_club, line.day, line.what, line.message, line.nr);
    ELSE
      UPDATE billing.debt_step SET after_days = line.day, place = line.nr, ended_at = NULL, set_at = CASE WHEN line.same_day THEN set_at ELSE now() END WHERE id = line.id;
    END IF;
  END LOOP;
  UPDATE billing.debt_step SET ended_at = now() WHERE id = ANY(live) AND id <> ALL(kept);
END $$;

-- Until now every save ended all rows and wrote new ones. This goes through those lists one after the other, as if each
-- had been saved by the rule above, and gives each step that is left what was done under its earlier rows.
DO $$
DECLARE
  at_club uuid;
  list record;
  line record;
  live uuid[];
  gone uuid[];
  saved_at timestamptz;
BEGIN
  FOR at_club IN SELECT DISTINCT club_id FROM billing.debt_step WHERE ended_at IS NOT NULL LOOP
    live := '{}';
    gone := '{}';
    saved_at := NULL;
    FOR list IN
      SELECT ended_at, array_agg(id ORDER BY after_days, id) AS ids, array_agg(after_days ORDER BY after_days, id) AS days,
        array_agg(action ORDER BY after_days, id) AS actions, array_agg(message ORDER BY after_days, id) AS messages
      FROM billing.debt_step WHERE club_id = at_club GROUP BY ended_at ORDER BY ended_at NULLS LAST
    LOOP
      IF saved_at IS NOT NULL THEN
        FOR line IN
          SELECT x.id, s.step, coalesce(s.same_day, false) AS same_day FROM unnest(list.ids) WITH ORDINALITY AS x (id, nr)
          LEFT JOIN billing.same_steps(live, gone, list.days, list.actions, list.messages) s ON s.nr = x.nr
        LOOP
          UPDATE billing.debt_step n SET set_at = CASE WHEN line.same_day THEN (SELECT set_at FROM billing.debt_step WHERE id = line.step) ELSE saved_at END WHERE n.id = line.id;
          UPDATE billing.debt_step SET became = line.id WHERE id = line.step;
        END LOOP;
      END IF;
      SELECT coalesce(array_agg(id), '{}') INTO gone FROM billing.debt_step WHERE id = ANY(gone || live) AND became IS NULL;
      live := list.ids;
      saved_at := list.ended_at;
    END LOOP;
  END LOOP;
END $$;

WITH RECURSIVE follow (step, at) AS (
  SELECT id, became FROM billing.debt_step WHERE became IS NOT NULL
  UNION ALL SELECT f.step, s.became FROM follow f JOIN billing.debt_step s ON s.id = f.at WHERE s.became IS NOT NULL
)
INSERT INTO billing.debt_step_done (case_id, step_id, done_on, action, message, after_days)
SELECT DISTINCT ON (x.case_id, f.at) x.case_id, f.at, x.done_on, x.action, x.message, x.after_days
FROM billing.debt_step_done x JOIN follow f ON f.step = x.step_id JOIN billing.debt_step s ON s.id = f.at AND s.became IS NULL
ORDER BY x.case_id, f.at, x.done_on
ON CONFLICT DO NOTHING;
