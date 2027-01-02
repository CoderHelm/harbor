-- Who came, for every session. Kept as `taken` is: in the transaction that changes the booking, so a report never waits
-- for a count and is never behind.
ALTER TABLE bookings.session
  ADD COLUMN came int NOT NULL DEFAULT 0 CHECK (came >= 0),
  ADD COLUMN missed int NOT NULL DEFAULT 0 CHECK (missed >= 0),
  ADD COLUMN cancelled_late int NOT NULL DEFAULT 0 CHECK (cancelled_late >= 0);

UPDATE bookings.session s SET came = b.came, missed = b.missed, cancelled_late = b.cancelled_late
FROM (SELECT session_id, count(*) FILTER (WHERE state = 'attended') AS came, count(*) FILTER (WHERE state = 'no_show') AS missed,
        count(*) FILTER (WHERE state = 'cancelled' AND late) AS cancelled_late FROM bookings.booking GROUP BY session_id) b
WHERE b.session_id = s.id AND (b.came, b.missed, b.cancelled_late) <> (0, 0, 0);

CREATE OR REPLACE FUNCTION bookings.count_booking() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  sits int := (NEW.state IN ('booked', 'attended', 'no_show'))::int;
  waits int := (NEW.state = 'waiting')::int;
  comes int := (NEW.state = 'attended')::int;
  misses int := (NEW.state = 'no_show')::int;
  lates int := (NEW.state = 'cancelled' AND NEW.late)::int;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    sits := sits - (OLD.state IN ('booked', 'attended', 'no_show'))::int;
    waits := waits - (OLD.state = 'waiting')::int;
    comes := comes - (OLD.state = 'attended')::int;
    misses := misses - (OLD.state = 'no_show')::int;
    lates := lates - (OLD.state = 'cancelled' AND OLD.late)::int;
  END IF;
  IF (sits, waits, comes, misses, lates) <> (0, 0, 0, 0, 0) THEN
    UPDATE bookings.session SET taken = taken + sits, waiting = waiting + waits, came = came + comes, missed = missed + misses,
      cancelled_late = cancelled_late + lates WHERE id = NEW.session_id;
  END IF;
  RETURN NULL;
END $$;
DROP TRIGGER count_booking ON bookings.booking;
CREATE TRIGGER count_booking AFTER INSERT OR UPDATE OF state, late ON bookings.booking FOR EACH ROW EXECUTE FUNCTION bookings.count_booking();

-- What began and what was asked on a day, over all clubs.
CREATE INDEX membership_began ON memberships.membership (starts_on) WHERE void_from IS NULL;
CREATE INDEX membership_began_at ON memberships.membership (club_id, starts_on) WHERE void_from IS NULL;
-- Who left on a day, and who stood at another club or on another plan before one.
CREATE INDEX membership_left ON memberships.membership (ends_on) WHERE void_from IS NULL AND ends_on IS NOT NULL;
CREATE INDEX membership_change_placed ON memberships.membership_change (effective_on, membership_id) WHERE kind IN ('transfer_club', 'change_plan') AND state = 'done';
CREATE INDEX membership_change_leaving ON memberships.membership_change (made_at) WHERE kind IN ('cancel', 'buy_out', 'cool_off');
CREATE INDEX membership_change_moved ON memberships.membership_change (membership_id, number) WHERE kind = 'transfer_club' AND state = 'done';

-- The classes of a few weeks at every club, without reading the years before.
CREATE INDEX session_day ON bookings.session (on_date, club_id) WHERE state = 'published';

-- What a report counted for a club on one day, for days that are over. `things` is how many rows it was counted from.
-- A day without a row is counted from its source, so a missing one costs time and never makes a wrong number.
CREATE TABLE platform.report_day (
  number   text NOT NULL,
  on_date  date NOT NULL,
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  value    bigint NOT NULL,
  things   bigint NOT NULL,
  parts    bigint[] NOT NULL DEFAULT '{}',
  PRIMARY KEY (number, on_date, club_id)
);

-- The classes of a day at all clubs together, for each class and for each hour. Written with the sums of that day, and
-- good for as long as those are.
CREATE TABLE platform.report_day_split (
  split    text NOT NULL CHECK (split IN ('class', 'hour')),
  on_date  date NOT NULL,
  key      text NOT NULL,
  value    bigint NOT NULL,
  parts    bigint[] NOT NULL,
  PRIMARY KEY (split, on_date, key)
);

-- The days on which something changed after they were counted. They are counted from their source until the next hour
-- has written them again. Only added to by those who change something, so two of them never wait for each other.
CREATE TABLE platform.report_day_changed (
  number   text NOT NULL,
  on_date  date NOT NULL,
  club_id  uuid
);
CREATE INDEX report_day_changed_day ON platform.report_day_changed (number, on_date);
COMMENT ON COLUMN platform.report_day_changed.club_id IS 'Empty is every club.';

-- Keeps a sum from being written while a change that it does not see yet is on its way. Those who change something share it.
CREATE FUNCTION platform.report_lock(day date) RETURNS bigint LANGUAGE sql IMMUTABLE AS $$
  SELECT 6000000000 + extract(year FROM day)::bigint * 12 + extract(month FROM day)::bigint
$$;
CREATE FUNCTION platform.report_changed(what text, day date, club uuid) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  IF day < (now() AT TIME ZONE 'UTC')::date THEN
    PERFORM pg_advisory_xact_lock_shared(platform.report_lock(day));
    IF NOT EXISTS (SELECT 1 FROM platform.report_day_changed WHERE number = what AND on_date = day AND (club_id IS NULL OR club_id = club)) THEN
      INSERT INTO platform.report_day_changed (number, on_date, club_id) VALUES (what, day, club);
    END IF;
  END IF;
END $$;

CREATE FUNCTION bookings.report_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'INSERT' THEN PERFORM platform.report_changed('attendance', OLD.on_date, OLD.club_id); END IF;
  IF TG_OP <> 'DELETE' THEN PERFORM platform.report_changed('attendance', NEW.on_date, NEW.club_id); END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER report_changed AFTER INSERT OR DELETE OR UPDATE OF club_id, on_date, starts_at, ends_at, activity_id, state, capacity, taken, came, missed, cancelled_late ON bookings.session
  FOR EACH ROW EXECUTE FUNCTION bookings.report_changed();

-- A membership counts at the club where it was then, which can be another one than today. So it is the day at every club.
CREATE FUNCTION memberships.report_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'INSERT' THEN PERFORM platform.report_changed('joined', OLD.starts_on, NULL); END IF;
  IF TG_OP <> 'DELETE' THEN PERFORM platform.report_changed('joined', NEW.starts_on, NULL); END IF;
  IF TG_OP = 'UPDATE' AND OLD.club_id <> NEW.club_id THEN
    PERFORM platform.report_changed('cancelled', (made_at AT TIME ZONE 'UTC')::date + n, NULL)
      FROM memberships.membership_change CROSS JOIN generate_series(-1, 1) n WHERE membership_id = NEW.id AND kind IN ('cancel', 'buy_out', 'cool_off');
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER report_changed AFTER INSERT OR DELETE OR UPDATE OF club_id, starts_on, void_from ON memberships.membership
  FOR EACH ROW EXECUTE FUNCTION memberships.report_changed();

-- The day of a club can be the one before or after the day in UTC.
CREATE FUNCTION memberships.report_change_changed() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  it memberships.membership_change;
BEGIN
  FOREACH it IN ARRAY CASE TG_OP WHEN 'INSERT' THEN ARRAY[NEW] WHEN 'DELETE' THEN ARRAY[OLD] ELSE ARRAY[OLD, NEW] END LOOP
    IF it.kind IN ('cancel', 'buy_out', 'cool_off') THEN
      PERFORM platform.report_changed('cancelled', (it.made_at AT TIME ZONE 'UTC')::date + n, NULL) FROM generate_series(-1, 1) n;
    ELSIF it.kind = 'transfer_club' THEN
      PERFORM platform.report_changed('joined', starts_on, NULL) FROM memberships.membership WHERE id = it.membership_id;
      PERFORM platform.report_changed('cancelled', (made_at AT TIME ZONE 'UTC')::date + n, NULL)
        FROM memberships.membership_change CROSS JOIN generate_series(-1, 1) n WHERE membership_id = it.membership_id AND kind IN ('cancel', 'buy_out', 'cool_off');
    END IF;
  END LOOP;
  RETURN NULL;
END $$;
CREATE TRIGGER report_changed AFTER INSERT OR DELETE OR UPDATE ON memberships.membership_change
  FOR EACH ROW EXECUTE FUNCTION memberships.report_change_changed();

-- A new club had nothing on the days before, so no day has to be counted again for all the others.
CREATE FUNCTION platform.report_new_club() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO platform.report_day (number, on_date, club_id, value, things) SELECT DISTINCT number, on_date, NEW.id, 0, 0 FROM platform.report_day ON CONFLICT DO NOTHING;
  RETURN NULL;
END $$;
CREATE TRIGGER report_new_club AFTER INSERT ON platform.club FOR EACH ROW EXECUTE FUNCTION platform.report_new_club();

-- Both are rare, and touch every day there is.
CREATE FUNCTION platform.report_all_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  LOCK TABLE platform.report_day IN SHARE ROW EXCLUSIVE MODE;
  DELETE FROM platform.report_day;
  RETURN NULL;
END $$;
CREATE TRIGGER report_changed AFTER UPDATE OF kind ON bookings.activity FOR EACH ROW WHEN (OLD.kind <> NEW.kind) EXECUTE FUNCTION platform.report_all_changed();
CREATE TRIGGER report_changed AFTER UPDATE OF time_zone ON platform.club FOR EACH ROW WHEN (OLD.time_zone <> NEW.time_zone) EXECUTE FUNCTION platform.report_all_changed();
