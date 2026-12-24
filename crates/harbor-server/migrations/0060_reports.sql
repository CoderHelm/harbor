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
CREATE INDEX membership_change_leaving ON memberships.membership_change (made_at) WHERE kind IN ('cancel', 'buy_out', 'cool_off');
CREATE INDEX membership_change_moved ON memberships.membership_change (membership_id, number) WHERE kind = 'transfer_club' AND state = 'done';

-- The classes of a few weeks at every club, without reading the years before.
CREATE INDEX session_day ON bookings.session (on_date, club_id) WHERE state = 'published';
