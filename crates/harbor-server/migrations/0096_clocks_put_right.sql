-- A class planned for six stays at six when the rules of its time zone change. What is saved is a moment, so it is moved to
-- the one the clock shows six at now, and every one of them is written down for a person.

-- The release of the rules the saved times of a club go by. Empty while they are from before Harbor had rules of its own.
ALTER TABLE platform.club ADD COLUMN clock_release text;

CREATE OR REPLACE FUNCTION platform.club_zone() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE its platform.zone := platform.zone_named(NEW.time_zone);
BEGIN
  NEW.zone_moments := its.moments;
  NEW.zone_offsets := its.offsets;
  IF TG_OP = 'INSERT' THEN NEW.clock_release := nullif(its.release, ''); END IF;
  RETURN NEW;
END $$;

CREATE TABLE platform.clock_mended (
  id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  -- the release of the new rules
  release    text NOT NULL,
  kind       text NOT NULL CHECK (kind IN ('session', 'hold', 'rental', 'away', 'sign_up')),
  record_id  uuid NOT NULL,
  -- of the class, the closure, the room or the season. Empty for an absence, which is somebody's
  name       text NOT NULL,
  -- what the clock on the wall shows at it, before and after
  at_local   timestamp NOT NULL,
  was_at     timestamptz NOT NULL,
  now_at     timestamptz NOT NULL,
  -- it could not be moved, because something else is in its place
  stays      boolean NOT NULL DEFAULT true,
  -- its coach teaches somewhere else at that time, and was taken off it
  no_coach   boolean NOT NULL DEFAULT false,
  made_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX clock_mended_club ON platform.clock_mended (club_id, made_at DESC);

-- Moves what a club has saved for later from the old clock to the new one, and says how many were moved and how many stay.
-- What another system still runs is left alone, since its own time for it is copied from there again.
CREATE FUNCTION platform.mend_clock(at_club uuid, was_m timestamptz[], was_o int[], now_m timestamptz[], now_o int[], of_release text, OUT moved int, OUT stay int)
LANGUAGE plpgsql AS $$
DECLARE r platform.clock_mended; before int; freed boolean := false;
BEGIN
  INSERT INTO platform.clock_mended (club_id, release, kind, record_id, name, at_local, was_at, now_at)
  SELECT at_club, of_release, x.kind, x.id, x.name, platform.local(x.at, was_m, was_o), x.at, platform.moment(platform.local(x.at, was_m, was_o), now_m, now_o)
  FROM (
    SELECT 'session' AS kind, s.id, coalesce(s.title, a.name) AS name, s.starts_at AS at FROM bookings.session s JOIN bookings.activity a ON a.id = s.activity_id
      WHERE s.club_id = at_club AND s.state <> 'cancelled' AND s.starts_at > now()
        AND NOT (EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'session' AND e.record_id = s.id AND e.value <> s.id::text)
          AND (platform.runner(at_club, 'classes', NULL, s.activity_id) IS NOT DISTINCT FROM 'there'
            OR (s.pattern_id IS NULL AND platform.runner(at_club, 'classes', NULL, s.activity_id) IS DISTINCT FROM 'here')
            OR EXISTS (SELECT 1 FROM bookings.pattern WHERE id = s.pattern_id AND NOT makes)))
    UNION ALL
    SELECT 'hold', h.id, h.title, h.starts_at FROM bookings.space_hold h JOIN bookings.space p ON p.id = h.space_id
      WHERE p.club_id = at_club AND h.removed_at IS NULL AND h.starts_at > now()
        AND NOT (platform.runner(at_club, 'classes', NULL, NULL) IS NOT DISTINCT FROM 'there'
          AND EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'hold' AND e.record_id = h.id AND e.value <> h.id::text))
    UNION ALL
    -- One that is approved goes with the time kept for it.
    SELECT 'rental', q.id, p.name, q.starts_at FROM bookings.rental_request q JOIN bookings.space p ON p.id = q.space_id
      WHERE p.club_id = at_club AND q.state = 'asked' AND q.starts_at > now()
    UNION ALL
    -- Somebody is away by the clock of their first club. Of an absence that has begun, only the end is still to come.
    SELECT 'away', w.id, '', CASE WHEN w.starts_at > now() THEN w.starts_at ELSE w.ends_at END
      FROM bookings.instructor_away w JOIN bookings.instructor i ON i.id = w.instructor_id
      WHERE w.ended_at IS NULL AND w.ends_at > now()
        AND at_club = (SELECT club_id FROM bookings.instructor_club WHERE instructor_id = i.id AND live ORDER BY club_id LIMIT 1)
        AND NOT (platform.runner(at_club, 'classes', NULL, NULL) IS NOT DISTINCT FROM 'there'
          AND EXISTS (SELECT 1 FROM bookings.external_ref e WHERE e.kind = 'away' AND e.record_id = w.id AND e.value <> w.id::text))
        AND (platform.local(w.ends_at, was_m, was_o) <> platform.local(w.ends_at, now_m, now_o)
          OR (w.starts_at > now() AND platform.local(w.starts_at, was_m, was_o) <> platform.local(w.starts_at, now_m, now_o)))
    UNION ALL
    SELECT 'sign_up', n.id, n.name, o.at FROM bookings.season n
      CROSS JOIN LATERAL (SELECT min(t) AS at FROM unnest(ARRAY[n.returning_opens_at, n.members_open_at, n.everyone_opens_at]) t
        WHERE t > now() AND platform.local(t, was_m, was_o) <> platform.local(t, now_m, now_o)) o
      WHERE n.club_id = at_club AND n.state <> 'closed' AND o.at IS NOT NULL
  ) x
  WHERE x.kind = 'away' OR platform.local(x.at, was_m, was_o) <> platform.local(x.at, now_m, now_o);

  moved := 0;
  -- Classes that follow each other all move the same way, so the one with free time ahead of it goes first. What still
  -- meets something is tried again after the others have gone.
  LOOP
    before := moved;
    FOR r IN SELECT * FROM platform.clock_mended WHERE club_id = at_club AND made_at = now() AND stays
      ORDER BY CASE WHEN now_at > was_at THEN -extract(epoch FROM was_at) ELSE extract(epoch FROM was_at) END, id
    LOOP
      BEGIN
        CASE r.kind
          WHEN 'session' THEN
            UPDATE bookings.session SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now() WHERE id = r.record_id;
            INSERT INTO platform.outbox_event (id, type, subject_type, subject_id, sequence, actor, data)
              SELECT gen_random_uuid(), 'session.changed', 'session', id, version, '{"kind": "system"}', jsonb_build_object('club_id', at_club, 'changed', CASE WHEN r.no_coach THEN '["time", "instructor"]' ELSE '["time"]' END::jsonb)
              FROM bookings.session WHERE id = r.record_id;
          WHEN 'hold' THEN
            UPDATE bookings.space_hold SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1 WHERE id = r.record_id;
            UPDATE bookings.rental_request SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now()
              WHERE hold_id = r.record_id AND state = 'approved';
          WHEN 'rental' THEN
            UPDATE bookings.rental_request SET starts_at = r.now_at, ends_at = r.now_at + (ends_at - starts_at), version = version + 1, updated_at = now() WHERE id = r.record_id;
          WHEN 'away' THEN
            UPDATE bookings.instructor_away SET
                starts_at = CASE WHEN starts_at > now() THEN platform.moment(platform.local(starts_at, was_m, was_o), now_m, now_o) ELSE starts_at END,
                ends_at = platform.moment(platform.local(ends_at, was_m, was_o), now_m, now_o)
              WHERE id = r.record_id;
          WHEN 'sign_up' THEN
            UPDATE bookings.season SET version = version + 1, updated_at = now(),
                returning_opens_at = CASE WHEN returning_opens_at > now() THEN platform.moment(platform.local(returning_opens_at, was_m, was_o), now_m, now_o) ELSE returning_opens_at END,
                members_open_at = CASE WHEN members_open_at > now() THEN platform.moment(platform.local(members_open_at, was_m, was_o), now_m, now_o) ELSE members_open_at END,
                everyone_opens_at = CASE WHEN everyone_opens_at > now() THEN platform.moment(platform.local(everyone_opens_at, was_m, was_o), now_m, now_o) ELSE everyone_opens_at END
              WHERE id = r.record_id;
        END CASE;
        UPDATE platform.clock_mended SET stays = false WHERE id = r.id;
        moved := moved + 1;
      EXCEPTION WHEN exclusion_violation OR check_violation THEN NULL;
      END;
    END LOOP;
    CONTINUE WHEN moved > before;
    EXIT WHEN freed;
    freed := true;
    -- What is left meets something that does not move with it. People know the hour of their class, so the class goes to it,
    -- and a coach who is somewhere else then comes off it. One class that stayed would hold up all the others in its room.
    WITH off AS (
      UPDATE bookings.session_staff st SET removed_at = now()
      FROM platform.clock_mended m JOIN bookings.session s ON s.id = m.record_id
      WHERE m.club_id = at_club AND m.made_at = now() AND m.stays AND m.kind = 'session' AND st.session_id = s.id AND st.removed_at IS NULL
        AND EXISTS (SELECT 1 FROM bookings.instructor_use u WHERE u.instructor_id = st.instructor_id AND u.live AND u.teaches AND u.source_id <> st.id
          AND u.during && tstzrange(m.now_at, m.now_at + (s.ends_at - s.starts_at))
          AND NOT EXISTS (SELECT 1 FROM bookings.session_staff o JOIN platform.clock_mended w ON w.record_id = o.session_id
            WHERE o.id = u.source_id AND w.club_id = at_club AND w.made_at = now() AND w.stays))
      RETURNING st.id, st.session_id
    ), asked AS (
      UPDATE bookings.cover_request SET state = 'withdrawn' WHERE state = 'open' AND staff_id IN (SELECT id FROM off)
    )
    UPDATE platform.clock_mended m SET no_coach = true FROM off WHERE m.club_id = at_club AND m.made_at = now() AND m.record_id = off.session_id;
    EXIT WHEN NOT FOUND;
  END LOOP;
  stay := (SELECT count(*) FROM platform.clock_mended WHERE club_id = at_club AND made_at = now() AND stays);
END $$;
