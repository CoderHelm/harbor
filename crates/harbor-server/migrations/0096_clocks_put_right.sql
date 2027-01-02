-- A class planned for six stays at six when the rules of its time zone change. What is saved is a moment, so it is moved to
-- the one the clock shows six at now, and every one of them is written down for a person.

-- The rules of every release Harbor went by. The empty one is what it had before it brought rules of its own.
CREATE TABLE platform.zone_known (
  name     text NOT NULL,
  release  text NOT NULL,
  moments  timestamptz[] NOT NULL,
  offsets  int[] NOT NULL,
  PRIMARY KEY (name, release),
  CHECK (cardinality(offsets) = cardinality(moments) + 1)
);

-- By which release a moment was worked out. A program says so on each of its connections. One from before this step says
-- nothing, so what it plans or moves is empty here, also after an update was taken back.
ALTER TABLE bookings.session ADD COLUMN clock_release text;
ALTER TABLE bookings.space_hold ADD COLUMN clock_release text;
ALTER TABLE bookings.rental_request ADD COLUMN clock_release text;
ALTER TABLE bookings.instructor_away ADD COLUMN clock_release text;
-- one for each of its three moments
ALTER TABLE bookings.season ADD COLUMN clock_releases text[] NOT NULL DEFAULT '{NULL,NULL,NULL}';

CREATE FUNCTION platform.clock_said() RETURNS text LANGUAGE sql STABLE AS $$ SELECT nullif(current_setting('harbor.clock', true), '') $$;

CREATE FUNCTION bookings.by_which_clock() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'INSERT' OR (NEW.starts_at, NEW.ends_at) IS DISTINCT FROM (OLD.starts_at, OLD.ends_at) THEN NEW.clock_release := platform.clock_said(); END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER by_which_clock BEFORE INSERT OR UPDATE OF starts_at, ends_at ON bookings.session FOR EACH ROW EXECUTE FUNCTION bookings.by_which_clock();
CREATE TRIGGER by_which_clock BEFORE INSERT OR UPDATE OF starts_at, ends_at ON bookings.space_hold FOR EACH ROW EXECUTE FUNCTION bookings.by_which_clock();
CREATE TRIGGER by_which_clock BEFORE INSERT OR UPDATE OF starts_at, ends_at ON bookings.rental_request FOR EACH ROW EXECUTE FUNCTION bookings.by_which_clock();
CREATE TRIGGER by_which_clock BEFORE INSERT OR UPDATE OF starts_at, ends_at ON bookings.instructor_away FOR EACH ROW EXECUTE FUNCTION bookings.by_which_clock();

CREATE FUNCTION bookings.season_by_which_clock() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE said text := platform.clock_said();
BEGIN
  IF TG_OP = 'INSERT' OR NEW.returning_opens_at IS DISTINCT FROM OLD.returning_opens_at THEN NEW.clock_releases[1] := said; END IF;
  IF TG_OP = 'INSERT' OR NEW.members_open_at IS DISTINCT FROM OLD.members_open_at THEN NEW.clock_releases[2] := said; END IF;
  IF TG_OP = 'INSERT' OR NEW.everyone_opens_at IS DISTINCT FROM OLD.everyone_opens_at THEN NEW.clock_releases[3] := said; END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER by_which_clock BEFORE INSERT OR UPDATE OF returning_opens_at, members_open_at, everyone_opens_at ON bookings.season
  FOR EACH ROW EXECUTE FUNCTION bookings.season_by_which_clock();

-- What has to be moved, and afterwards what was.
CREATE TABLE platform.clock_mended (
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  -- the release of the rules it was planned by, which is empty for one that did not say, and of the new ones
  was_release text NOT NULL,
  release    text NOT NULL,
  kind       text NOT NULL CHECK (kind IN ('session', 'hold', 'rental', 'away', 'sign_up')),
  record_id  uuid NOT NULL,
  -- which of the three moments of a season
  part       int NOT NULL DEFAULT 0,
  -- of the class, the closure, the room or the season. Empty for an absence, which is somebody's
  name       text NOT NULL,
  -- what the clock on the wall shows at it, before and after
  at_local   timestamp NOT NULL,
  was_at     timestamptz NOT NULL,
  now_at     timestamptz NOT NULL,
  -- stays: something else is in its place. gone: somebody changed it, or it began, before its turn came
  state      text NOT NULL DEFAULT 'due' CHECK (state IN ('due', 'moved', 'stays', 'gone')),
  -- another system says when it is, so it is only marked
  copied     boolean NOT NULL DEFAULT false,
  -- the coach who came off it, who teaches `other_id` then. Without a coach that is what is in its place
  coach_id   uuid REFERENCES bookings.instructor (id),
  other_id   uuid,
  -- the order they go in: near days first, and on a day the one with free time ahead of it
  place      bigint NOT NULL,
  tries      int NOT NULL DEFAULT 0,
  -- how often it waited for another one of the list
  waited     int NOT NULL DEFAULT 0,
  -- whether it stands in the activity yet
  told       boolean NOT NULL DEFAULT false,
  made_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX clock_mended_due ON platform.clock_mended (kind, record_id, part) WHERE state = 'due';
CREATE INDEX clock_mended_next ON platform.clock_mended (tries, place) WHERE state = 'due';
CREATE INDEX clock_mended_club ON platform.clock_mended (club_id, was_at) WHERE state = 'due';
CREATE INDEX clock_mended_untold ON platform.clock_mended (club_id) WHERE NOT told;
CREATE INDEX clock_mended_coach ON platform.clock_mended (record_id) WHERE coach_id IS NOT NULL;
CREATE INDEX clock_mended_copied ON platform.clock_mended (record_id) WHERE copied;
CREATE INDEX clock_mended_newest ON platform.clock_mended (made_at DESC);

-- Whether two clocks show the same from a moment on.
CREATE FUNCTION platform.same_clock(since timestamptz, a_m timestamptz[], a_o int[], b_m timestamptz[], b_o int[]) RETURNS boolean LANGUAGE sql IMMUTABLE AS $$
  SELECT a_m[width_bucket(since, a_m) + 1:] = b_m[width_bucket(since, b_m) + 1:] AND a_o[width_bucket(since, a_m) + 1:] = b_o[width_bucket(since, b_m) + 1:]
$$;

-- Lists what another release worked out and is at another hour by this one. It only reads the calendar.
CREATE FUNCTION platform.list_clocks(by_release text) RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE listed bigint;
BEGIN
  -- Two programs may start at once.
  PERFORM pg_advisory_xact_lock(hashtextextended('platform.list_clocks', 0));
  -- What was listed and not done is worked out again, since the rules may be newer now.
  DELETE FROM platform.clock_mended WHERE state = 'due';
  INSERT INTO platform.clock_mended (club_id, was_release, release, kind, record_id, part, name, at_local, was_at, now_at, copied, place)
  WITH other AS MATERIALIZED (
    SELECT c.id AS club_id, k.release, k.moments AS was_m, k.offsets AS was_o, n.moments AS now_m, n.offsets AS now_o
    FROM platform.club c JOIN platform.zone_known n ON n.name = c.time_zone AND n.release = by_release
      JOIN platform.zone_known k ON k.name = c.time_zone AND k.release <> by_release
    WHERE NOT platform.same_clock(now(), k.moments, k.offsets, n.moments, n.offsets)
  ), ahead AS (
    SELECT o.*, 'session' AS kind, s.id, 0 AS part, coalesce(s.title, a.name) AS name, s.starts_at AS at,
      EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'session' AND e.record_id = s.id AND e.value <> s.id::text)
        AND (platform.runner(o.club_id, 'classes', NULL, s.activity_id) IS NOT DISTINCT FROM 'there'
          OR (s.pattern_id IS NULL AND platform.runner(o.club_id, 'classes', NULL, s.activity_id) IS DISTINCT FROM 'here')
          OR EXISTS (SELECT 1 FROM bookings.pattern WHERE id = s.pattern_id AND NOT makes)) AS copied
    FROM other o JOIN bookings.session s ON s.club_id = o.club_id AND coalesce(s.clock_release, '') = o.release JOIN bookings.activity a ON a.id = s.activity_id
    WHERE s.on_date >= current_date - 2 AND s.starts_at > now() AND s.state <> 'cancelled' AND platform.local(s.starts_at, was_m, was_o) <> platform.local(s.starts_at, now_m, now_o)
    UNION ALL
    SELECT o.*, 'hold', h.id, 0, h.title, h.starts_at, platform.runner(o.club_id, 'classes', NULL, NULL) IS NOT DISTINCT FROM 'there'
        AND EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'hold' AND e.record_id = h.id AND e.value <> h.id::text)
    FROM other o JOIN bookings.space p ON p.club_id = o.club_id JOIN bookings.space_hold h ON h.space_id = p.id AND coalesce(h.clock_release, '') = o.release
    WHERE h.removed_at IS NULL AND h.starts_at > now() AND platform.local(h.starts_at, was_m, was_o) <> platform.local(h.starts_at, now_m, now_o)
    UNION ALL
    -- One that is approved goes with the time kept for it.
    SELECT o.*, 'rental', q.id, 0, p.name, q.starts_at, false
    FROM other o JOIN bookings.space p ON p.club_id = o.club_id JOIN bookings.rental_request q ON q.space_id = p.id AND coalesce(q.clock_release, '') = o.release
    WHERE q.state = 'asked' AND q.starts_at > now() AND platform.local(q.starts_at, was_m, was_o) <> platform.local(q.starts_at, now_m, now_o)
    UNION ALL
    -- Somebody is away by the clock of their first club. Of an absence that has begun, only the end is still to come.
    SELECT o.*, 'away', w.id, 0, '', CASE WHEN w.starts_at > now() THEN w.starts_at ELSE w.ends_at END, platform.runner(o.club_id, 'classes', NULL, NULL) IS NOT DISTINCT FROM 'there'
        AND EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'away' AND e.record_id = w.id AND e.value <> w.id::text)
    FROM bookings.instructor_away w JOIN other o ON coalesce(w.clock_release, '') = o.release
      AND o.club_id = (SELECT club_id FROM bookings.instructor_club WHERE instructor_id = w.instructor_id AND live ORDER BY club_id LIMIT 1)
    WHERE w.ended_at IS NULL AND w.ends_at > now() AND (platform.local(w.ends_at, was_m, was_o) <> platform.local(w.ends_at, now_m, now_o) OR (w.starts_at > now() AND platform.local(w.starts_at, was_m, was_o) <> platform.local(w.starts_at, now_m, now_o)))
    UNION ALL
    SELECT o.*, 'sign_up', n.id, t.part::int, n.name, t.at, false
    FROM bookings.season n
      CROSS JOIN LATERAL unnest(ARRAY[n.returning_opens_at, n.members_open_at, n.everyone_opens_at], n.clock_releases) WITH ORDINALITY t(at, mark, part)
      JOIN other o ON o.club_id = n.club_id AND coalesce(t.mark, '') = o.release
    WHERE n.state <> 'closed' AND t.at > now() AND platform.local(t.at, was_m, was_o) <> platform.local(t.at, now_m, now_o)
  ), moves AS (
    SELECT *, platform.local(at, was_m, was_o) AS at_local, platform.moment(platform.local(at, was_m, was_o), now_m, now_o) AS now_at FROM ahead
  )
  SELECT club_id, release, by_release, kind, id, part, name, at_local, at, now_at, copied,
    row_number() OVER (ORDER BY at::date, CASE WHEN now_at > at THEN -extract(epoch FROM at) ELSE extract(epoch FROM at) END, id)
  FROM moves;
  GET DIAGNOSTICS listed = ROW_COUNT;
  -- Without it the first few hundred turns take ten times as long.
  IF listed > 1000 THEN ANALYZE platform.clock_mended; END IF;
  RETURN listed;
END $$;

-- Whoever runs the classes of a club, each stays at the hour it has. So `mend_clocks`, and nothing else, may move a class and
-- take a coach off it where another system runs them. Of a booking it changes only the old hour that is shown with it.
-- Memberships and payments are guarded as before.
CREATE OR REPLACE FUNCTION platform.guard_classes() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r jsonb := to_jsonb(NEW); own text[] := ARRAY['penalty', 'fee_minor', 'reason', 'version', 'updated_at'];
BEGIN
  -- Letting go of a fee is about what Harbor would bill, whoever runs the class today.
  IF TG_TABLE_NAME = 'booking' AND TG_OP = 'UPDATE' AND r ->> 'penalty' IS DISTINCT FROM 'fee' AND r - own = to_jsonb(OLD) - own
    AND coalesce(current_setting('harbor.follows', true), '') <> 'on' THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
  IF TG_OP = 'UPDATE' AND coalesce(current_setting('harbor.puts_right', true), '') = 'on'
    AND (TG_TABLE_NAME IN ('session', 'session_staff') OR (TG_TABLE_NAME = 'booking' AND r - 'moved_from' = to_jsonb(OLD) - 'moved_from')) THEN
    RETURN NEW;
  END IF;
  IF NOT r ? 'activity_id' THEN
    IF r ? 'session_id' THEN
      EXECUTE 'SELECT to_jsonb(s) FROM bookings.session s WHERE id = $1' INTO r USING (r ->> 'session_id')::uuid;
    ELSE
      EXECUTE 'SELECT to_jsonb(p) FROM bookings.pattern p WHERE id = $1' INTO r USING (r ->> 'pattern_id')::uuid;
    END IF;
  END IF;
  PERFORM platform.guard(platform.runner((r ->> 'club_id')::uuid, 'classes', NULL, (r ->> 'activity_id')::uuid), 'classes');
  RETURN NEW;
END $$;

-- Holds one of them, and says whether it is still as it was listed.
CREATE FUNCTION platform.hold_clock(r platform.clock_mended) RETURNS boolean LANGUAGE plpgsql AS $$
BEGIN
  IF r.was_at <= now() THEN RETURN false; END IF;
  CASE r.kind
    WHEN 'session' THEN PERFORM 1 FROM bookings.session WHERE id = r.record_id AND starts_at = r.was_at AND state <> 'cancelled' FOR UPDATE;
    WHEN 'hold' THEN PERFORM 1 FROM bookings.space_hold WHERE id = r.record_id AND starts_at = r.was_at AND removed_at IS NULL FOR UPDATE;
    WHEN 'rental' THEN PERFORM 1 FROM bookings.rental_request WHERE id = r.record_id AND starts_at = r.was_at AND state = 'asked' FOR UPDATE;
    WHEN 'away' THEN PERFORM 1 FROM bookings.instructor_away WHERE id = r.record_id AND r.was_at IN (starts_at, ends_at) AND ended_at IS NULL FOR UPDATE;
    WHEN 'sign_up' THEN PERFORM 1 FROM bookings.season
      WHERE id = r.record_id AND (ARRAY[returning_opens_at, members_open_at, everyone_opens_at])[r.part] = r.was_at AND state <> 'closed' FOR UPDATE;
  END CASE;
  RETURN FOUND;
END $$;

CREATE FUNCTION platform.move_clock(r platform.clock_mended) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  CASE r.kind
    WHEN 'session' THEN
      UPDATE bookings.session SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now() WHERE id = r.record_id;
    WHEN 'hold' THEN
      UPDATE bookings.space_hold SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1 WHERE id = r.record_id;
      UPDATE bookings.rental_request SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now()
        WHERE hold_id = r.record_id AND state = 'approved';
    WHEN 'rental' THEN
      UPDATE bookings.rental_request SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now() WHERE id = r.record_id;
    WHEN 'away' THEN
      UPDATE bookings.instructor_away w SET
          starts_at = CASE WHEN w.starts_at > now() THEN platform.moment(platform.local(w.starts_at, k.moments, k.offsets), n.moments, n.offsets) ELSE w.starts_at END,
          ends_at = platform.moment(platform.local(w.ends_at, k.moments, k.offsets), n.moments, n.offsets)
        FROM platform.club c JOIN platform.zone_known k ON k.name = c.time_zone JOIN platform.zone_known n ON n.name = c.time_zone
        WHERE w.id = r.record_id AND c.id = r.club_id AND k.release = coalesce(w.clock_release, '') AND n.release = r.release;
    WHEN 'sign_up' THEN
      UPDATE bookings.season SET version = version + 1, updated_at = now(),
          returning_opens_at = CASE WHEN r.part = 1 THEN r.now_at ELSE returning_opens_at END,
          members_open_at = CASE WHEN r.part = 2 THEN r.now_at ELSE members_open_at END,
          everyone_opens_at = CASE WHEN r.part = 3 THEN r.now_at ELSE everyone_opens_at END
        WHERE id = r.record_id;
  END CASE;
END $$;

-- What stays where it is counts as worked out by the new rules, so that nothing moves it later on.
CREATE FUNCTION platform.keep_clock(r platform.clock_mended) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  CASE r.kind
    WHEN 'session' THEN UPDATE bookings.session SET clock_release = r.release WHERE id = r.record_id;
    WHEN 'hold' THEN UPDATE bookings.space_hold SET clock_release = r.release WHERE id = r.record_id;
    WHEN 'rental' THEN UPDATE bookings.rental_request SET clock_release = r.release WHERE id = r.record_id;
    WHEN 'away' THEN UPDATE bookings.instructor_away SET clock_release = r.release WHERE id = r.record_id;
    WHEN 'sign_up' THEN UPDATE bookings.season SET clock_releases[r.part] = r.release WHERE id = r.record_id;
  END CASE;
END $$;

-- Does the next ones on the list. `picked` is how many it looked at, and `done` how many of them are off the list.
-- Without the two ways to join, classes are moved in the order of the list, so that one makes room for the next.
CREATE FUNCTION platform.mend_clocks(most int, OUT picked int, OUT done int) LANGUAGE plpgsql
  SET enable_hashjoin = off SET enable_mergejoin = off SET harbor.puts_right = 'on' AS $$
DECLARE ids uuid[]; held uuid[]; r platform.clock_mended; its_space uuid; its_time tstzrange; with_turnover tstzrange; blocked int := 0; off uuid[]; coach uuid; other uuid; waits boolean;
BEGIN
  ids := ARRAY(SELECT id FROM platform.clock_mended WHERE state = 'due' ORDER BY tries, place LIMIT most FOR UPDATE SKIP LOCKED);
  picked := cardinality(ids);
  done := 0;
  IF picked = 0 THEN RETURN; END IF;
  PERFORM set_config('lock_timeout', '500ms', true), set_config('harbor.clock', (SELECT max(release) FROM platform.clock_mended WHERE id = ANY(ids)), true);

  -- All classes at once, which nearly always goes well and is much quicker.
  held := ARRAY(SELECT m.id FROM platform.clock_mended m JOIN bookings.session s ON s.id = m.record_id
    WHERE m.id = ANY(ids) AND m.kind = 'session' AND NOT m.copied AND s.starts_at = m.was_at AND s.starts_at > now() AND s.state <> 'cancelled' ORDER BY s.id FOR UPDATE OF s SKIP LOCKED);
  BEGIN
    UPDATE bookings.session s SET starts_at = x.now_at, ends_at = x.now_at + (s.ends_at - s.starts_at), version = s.version + 1, updated_at = now()
      FROM (SELECT record_id, now_at FROM platform.clock_mended WHERE id = ANY(held) ORDER BY place) x WHERE s.id = x.record_id;
    UPDATE platform.clock_mended SET state = 'moved' WHERE id = ANY(held);
  EXCEPTION WHEN exclusion_violation OR check_violation OR lock_not_available OR deadlock_detected THEN NULL;
  END;

  FOR r IN SELECT * FROM platform.clock_mended WHERE id = ANY(ids) AND state = 'due' ORDER BY place LOOP
    BEGIN
      BEGIN
        IF NOT platform.hold_clock(r) THEN
          UPDATE platform.clock_mended SET state = 'gone' WHERE id = r.id;
          CONTINUE;
        END IF;
        IF r.copied THEN PERFORM platform.keep_clock(r); ELSE PERFORM platform.move_clock(r); END IF;
        UPDATE platform.clock_mended SET state = 'moved' WHERE id = r.id;
        CONTINUE;
      EXCEPTION WHEN exclusion_violation OR check_violation THEN NULL;
      END;
      IF NOT platform.hold_clock(r) THEN CONTINUE; END IF;
      its_space := NULL; its_time := NULL; with_turnover := NULL;
      IF r.kind = 'session' THEN
        SELECT space_id, tstzrange(r.now_at, r.now_at + (ends_at - starts_at)), tstzrange(r.now_at, r.now_at + (ends_at - starts_at) + make_interval(mins => turnover_minutes))
          INTO its_space, its_time, with_turnover FROM bookings.session WHERE id = r.record_id;
      ELSIF r.kind = 'hold' THEN
        SELECT space_id, tstzrange(r.now_at, r.now_at + (ends_at - starts_at)) INTO its_space, with_turnover FROM bookings.space_hold WHERE id = r.record_id;
      END IF;
      SELECT array_agg(st.id), (array_agg(st.instructor_id ORDER BY st.role = 'assistant', st.id))[1], (array_agg(o.session_id ORDER BY st.role = 'assistant', st.id))[1]
        INTO off, coach, other
        FROM bookings.session_staff st JOIN bookings.instructor_use u ON u.instructor_id = st.instructor_id AND u.live AND u.teaches AND u.source_id <> st.id AND u.during && its_time
          JOIN bookings.session_staff o ON o.id = u.source_id
        WHERE r.kind = 'session' AND st.session_id = r.record_id AND st.removed_at IS NULL;
      -- What is in the way may be on the list itself, and then this one waits for it.
      waits := r.waited < 20 AND (EXISTS (SELECT 1 FROM bookings.space_use u JOIN platform.clock_mended m ON m.record_id = u.source_id AND m.state = 'due' AND NOT m.copied
          WHERE u.live AND u.space_id = its_space AND u.source_id <> r.record_id AND u.during && with_turnover)
        OR EXISTS (SELECT 1 FROM bookings.session_staff st JOIN bookings.instructor_use u ON u.instructor_id = st.instructor_id AND u.live AND u.teaches AND u.source_id <> st.id AND u.during && its_time
          JOIN bookings.session_staff o ON o.id = u.source_id JOIN platform.clock_mended m ON m.record_id = o.session_id AND m.state = 'due' AND NOT m.copied
          WHERE st.session_id = r.record_id AND st.removed_at IS NULL)
        OR EXISTS (SELECT 1 FROM platform.clock_mended m WHERE r.kind = 'sign_up' AND m.record_id = r.record_id AND m.state = 'due' AND m.id <> r.id));
      IF waits THEN
        UPDATE platform.clock_mended SET tries = tries + 1, waited = waited + 1 WHERE id = r.id;
        CONTINUE;
      END IF;
      IF coach IS NOT NULL THEN
        -- People know the hour of their class, so the class goes to it, and a coach who teaches somewhere else then comes off it.
        BEGIN
          UPDATE bookings.session_staff SET removed_at = now() WHERE id = ANY(off);
          UPDATE bookings.cover_request SET state = 'withdrawn' WHERE state = 'open' AND staff_id = ANY(off);
          PERFORM platform.move_clock(r);
          UPDATE platform.clock_mended SET state = 'moved', coach_id = coach, other_id = other WHERE id = r.id;
          CONTINUE;
        EXCEPTION WHEN exclusion_violation OR check_violation THEN NULL;
        END;
      END IF;
      PERFORM platform.keep_clock(r);
      UPDATE platform.clock_mended SET state = 'stays', other_id = (SELECT source_id FROM bookings.space_use
        WHERE live AND space_id = its_space AND source_id <> r.record_id AND during && with_turnover ORDER BY during LIMIT 1) WHERE id = r.id;
    EXCEPTION WHEN lock_not_available OR deadlock_detected THEN
      -- Somebody is at it. Its turn comes again.
      UPDATE platform.clock_mended SET tries = tries + 1 WHERE id = r.id;
      blocked := blocked + 1;
    END;
    -- What is moved already is held until the end, so this never waits for many.
    EXIT WHEN blocked = 3;
  END LOOP;

  -- A booking keeps the start it was made for. That is an hour on the clock as well, also where the class stays as it is.
  UPDATE bookings.booking b SET moved_from = x.at FROM (
      SELECT k.id, platform.moment(platform.local(k.moved_from, o.moments, o.offsets), n.moments, n.offsets) AS at
      FROM platform.clock_mended m JOIN platform.club c ON c.id = m.club_id JOIN platform.zone_known o ON o.name = c.time_zone AND o.release = m.was_release
        JOIN platform.zone_known n ON n.name = c.time_zone AND n.release = m.release JOIN bookings.booking k ON k.session_id = m.record_id
      WHERE m.id = ANY(ids) AND m.kind = 'session' AND m.state IN ('moved', 'stays') AND k.moved_from IS NOT NULL AND k.state IN ('booked', 'waiting')
      FOR UPDATE OF k SKIP LOCKED) x
    WHERE b.id = x.id AND b.moved_from <> x.at;

  -- What a coach was told of a new time is still so: the hour in the message is the one the class has.
  BEGIN
    UPDATE messages.message g SET holds = jsonb_set(g.holds, '{at}', g.holds -> 'at' || x.marks) FROM (
        SELECT h.id, jsonb_object_agg(s.id, concat_ws(' ', extract(epoch FROM s.starts_at)::bigint, extract(epoch FROM s.ends_at)::bigint, s.space_id)) AS marks
        FROM platform.clock_mended m JOIN bookings.session s ON s.id = m.record_id JOIN bookings.session_staff t ON t.session_id = s.id AND t.removed_at IS NULL
          JOIN bookings.instructor i ON i.id = t.instructor_id JOIN messages.message h ON h.staff_id = i.staff_user_id
        WHERE m.id = ANY(ids) AND m.kind = 'session' AND m.state = 'moved' AND NOT m.copied AND h.kind = 'taught_moved' AND h.created_at > now() - interval '60 days'
          AND h.holds -> 'at' ->> s.id::text = concat_ws(' ', extract(epoch FROM m.was_at)::bigint, extract(epoch FROM m.was_at + (s.ends_at - s.starts_at))::bigint, s.space_id)
        GROUP BY h.id) x
      WHERE g.id = x.id;
  EXCEPTION WHEN lock_not_available OR deadlock_detected THEN NULL;
  END;

  INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data)
    SELECT gen_random_uuid(), 'session.changed', 'session', s.id, s.version, '{"kind": "system"}',
      jsonb_build_object('club_id', s.club_id, 'changed', CASE WHEN m.coach_id IS NULL THEN '["time"]' ELSE '["time", "instructor"]' END::jsonb)
    FROM platform.clock_mended m JOIN bookings.session s ON s.id = m.record_id WHERE m.id = ANY(ids) AND m.state = 'moved' AND m.kind = 'session' AND NOT m.copied;
  done := (SELECT count(*) FROM platform.clock_mended WHERE id = ANY(ids) AND state <> 'due');
END $$;
