-- What begins, ends or falls due goes by the day it is at the club, never by the day in UTC.
-- For no club in particular it is the earliest day at any of them: what begins then has begun at every club,
-- and what ends then has not ended too soon at one of them.
CREATE FUNCTION platform.today(at_club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT coalesce(min((now() AT TIME ZONE c.time_zone)::date), current_date) FROM platform.club c WHERE at_club IS NULL OR c.id = at_club
$$;

ALTER TABLE people.company_employee ALTER COLUMN added_on SET DEFAULT platform.today(NULL);
ALTER TABLE bookings.booking_block ALTER COLUMN starts_on SET DEFAULT platform.today(NULL);
