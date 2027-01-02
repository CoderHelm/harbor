-- Makes the invented clubs of `harbor demo --people 100000` busy: 50 classes a day at each of the four,
-- half a year back and twelve days ahead, with members in them. Only for a database made to be thrown away.
\set ON_ERROR_STOP on
BEGIN;
-- Adding half a million places one by one would only measure the counting.
ALTER TABLE bookings.booking DISABLE TRIGGER count_booking;

CREATE TEMP TABLE class AS
  SELECT id, minutes, capacity, waitlist_size, row_number() OVER (ORDER BY name) - 1 AS n, count(*) OVER () AS total
  FROM bookings.activity WHERE kind = 'class';

INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, waitlist_size, state, published_at)
SELECT gen_random_uuid(), a.id, c.id, at.starts, at.starts + make_interval(mins => a.minutes), d.day, a.capacity, a.waitlist_size, 'published', now()
FROM platform.club c
CROSS JOIN LATERAL (SELECT ((now() AT TIME ZONE c.time_zone)::date + g) AS day FROM generate_series(-180, 12) g) d
CROSS JOIN generate_series(0, 49) i
JOIN class a ON a.n = (i + extract(doy FROM d.day)::int) % a.total
-- From six in the morning, every 18 minutes, so that the last one begins before nine.
CROSS JOIN LATERAL (SELECT (d.day + time '06:00' + make_interval(mins => i * 18)) AT TIME ZONE c.time_zone AS starts) at
WHERE c.name IN ('Tidewater Harbour', 'Tidewater North Shore', 'Tidewater Lakeside', 'Tidewater Foundry');

CREATE TEMP TABLE member AS
  SELECT p.id, p.home_club_id AS club_id, row_number() OVER (PARTITION BY p.home_club_id ORDER BY p.id) - 1 AS n, count(*) OVER (PARTITION BY p.home_club_id) AS total
  FROM people.person p WHERE p.status = 'active' AND p.birth_date < now() - interval '17 years'
    AND EXISTS (SELECT 1 FROM memberships.membership_person x JOIN memberships.membership m ON m.id = x.membership_id WHERE x.person_id = p.id AND m.state = 'active');
CREATE INDEX ON member (club_id, n);
ANALYZE member;

-- Seven in ten places are taken, up to three days ahead. The days after that have not been booked yet.
INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by, created_at)
SELECT gen_random_uuid(), s.id, m.id,
  CASE WHEN s.ends_at > now() THEN 'booked' WHEN (s.start + k) % 13 = 0 THEN 'no_show' ELSE 'attended' END, 'membership', least(now(), s.starts_at - interval '2 days')
FROM (SELECT x.id, x.club_id, x.starts_at, x.ends_at, x.capacity, abs(hashtext(x.id::text)::bigint) AS start FROM bookings.session x
      WHERE x.pattern_id IS NULL AND x.offering_id IS NULL AND x.taken = 0 AND x.on_date <= current_date + 3) s
JOIN (SELECT DISTINCT club_id, total FROM member) c ON c.club_id = s.club_id
CROSS JOIN LATERAL generate_series(1, s.capacity * 7 / 10) k
JOIN member m ON m.club_id = s.club_id AND m.n = (s.start + k * 97) % c.total
ON CONFLICT DO NOTHING;

UPDATE bookings.session s SET taken = b.n FROM
  (SELECT session_id, count(*) AS n FROM bookings.booking WHERE state IN ('booked', 'attended', 'no_show') GROUP BY session_id) b
WHERE b.session_id = s.id AND s.taken <> b.n;
ALTER TABLE bookings.booking ENABLE TRIGGER count_booking;
COMMIT;
VACUUM ANALYZE;

SELECT (SELECT count(*) FROM people.person) AS people, (SELECT count(*) FROM memberships.membership) AS memberships,
  (SELECT count(*) FROM bookings.session) AS sessions, (SELECT count(*) FROM bookings.session WHERE on_date = current_date) AS today,
  (SELECT count(*) FROM bookings.booking) AS places, pg_size_pretty(pg_database_size(current_database())) AS size;
