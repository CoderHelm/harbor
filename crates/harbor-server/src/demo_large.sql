-- An invented organization with hundreds of clubs, for finding out what is slow. Only for an empty database.
-- `large.people` says how many members, `large.back` and `large.ahead` how many weeks of classes there are.
-- Everything is picked by number, so it is the same every time.

-- One of a list, by any number.
CREATE FUNCTION pg_temp.pick(list text[], n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$ SELECT list[1 + abs(n) % cardinality(list)] $$;
-- A number that looks thrown, from another one.
CREATE FUNCTION pg_temp.dice(n bigint, sides int) RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT ((n * 7919 + (n / 13) * 104729) % sides)::int $$;
CREATE FUNCTION pg_temp.id(what text, n bigint) RETURNS uuid LANGUAGE sql IMMUTABLE AS $$ SELECT md5(what || ' ' || n)::uuid $$;
CREATE FUNCTION pg_temp.first_name(n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT pg_temp.pick('{Ada,Amir,Ana,Ben,Bianca,Caleb,Carmen,Chidi,Clara,Dara,Diego,Elena,Eli,Emre,Esme,Farah,Felix,Grace,Hana,Hugo,Ines,Isaac,Ivy,Jamal,Jonas,June,Kai,Kira,Leo,Lena,Lucia,Mads,Maya,Milo,Mina,Nadia,Noor,Omar,Owen,Paula,Priya,Quinn,Rafael,Rosa,Rowan,Sami,Sofia,Talia,Theo,Tomas,Uma,Vera,Viktor,Wren,Yara,Yusuf,Zoe}'::text[], n) $$;
CREATE FUNCTION pg_temp.last_name(n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT pg_temp.pick('{Abbot,Ames,Barlow,Bell,Birch,Bright,Calder,Carver,Cole,Crane,Dale,Dunn,Ellery,Fenn,Field,Fisk,Garner,Glass,Gray,Hale,Harrow,Hart,Holm,Ives,Jarvis,Keane,Kerr,Lamb,Lark,Lowe,Marsh,Mercer,Moss,Nash,North,Oakes,Orr,Park,Pell,Penn,Quill,Reed,Ridge,Rowe,Rush,Sable,Shaw,Stone,Swan,Tate,Thorn,Vale,Voss,Wade,Wells,West,Wick,Wild,York,Zeller}'::text[], n)
    -- Two names in one make thousands of different ones.
    || CASE WHEN n % 3 = 0 THEN '' ELSE pg_temp.pick('{by,den,field,ford,ham,ley,man,more,ridge,sen,son,ton,wick,wood,worth}'::text[], n / 7) END $$;

CREATE TEMP TABLE large_club AS
  SELECT pg_temp.id('club', n) AS id, n, CASE n WHEN 1 THEN 40 ELSE 6 + n % 5 END AS rooms, CASE n WHEN 1 THEN 180 ELSE 9 + (n % 3 = 0)::int END AS coaches,
    CASE n WHEN 1 THEN 129 ELSE 20 + n % 11 END AS classes, CASE WHEN n <= 160 THEN 'US' WHEN n <= 200 THEN 'GB' WHEN n <= 230 THEN 'CA' ELSE 'IE' END AS country
  FROM generate_series(1, 250) n;

INSERT INTO platform.club (id, name, time_zone, currency, country)
SELECT id, 'Tidewater ' || CASE n WHEN 1 THEN 'Harbour' ELSE pg_temp.pick('{Anchor,Beacon,Birch,Bridge,Canal,Cedar,Chapel,Clover,Copper,Dock,Eastgate,Elm,Ferry,Foundry,Granary,Hill,Island,Juniper,Lakeside,Lantern,Market,Meadow,Mill,North Shore,Orchard,Park,Pier,Quarry,Rail,River,Sail,Signal,South Bank,Spring,Station,Summit,Union,Valley,Wharf,Willow}'::text[], n)
    || pg_temp.pick('{"",""," East"," West"," Central"," Row"," Yard"," Square"}'::text[], n / 40) || CASE WHEN n >= 160 AND n % 40 < 10 THEN ' ' || n / 40 ELSE '' END END,
  CASE country WHEN 'US' THEN pg_temp.pick('{America/New_York,America/Chicago,America/Denver,America/Los_Angeles}'::text[], n / 12) WHEN 'GB' THEN 'Europe/London' WHEN 'CA' THEN 'America/Toronto' ELSE 'Europe/Dublin' END,
  CASE country WHEN 'US' THEN 'USD' WHEN 'GB' THEN 'GBP' WHEN 'CA' THEN 'CAD' ELSE 'EUR' END, country
FROM large_club;

-- ------------------------------------------------------------------- staff

INSERT INTO platform.role (id, name, about, permissions)
SELECT pg_temp.id('role', n), pg_temp.pick('{Tennis,Aquatics,Studio,Sales,Kids,Spa,Events,Facilities,Finance,Retail,Rink}'::text[], n) || ' '
    || pg_temp.pick('{lead,assistant,manager,coordinator,trainee}'::text[], n / 11), 'Invented.', ARRAY['people.read', 'schedule.read']
FROM generate_series(0, 54) n ON CONFLICT DO NOTHING;

INSERT INTO platform.staff_user (id, email, name, number, last_sign_in_at, disabled_at, created_at)
SELECT pg_temp.id('staff', n), 'staff' || n || '@tidewater.example.com', pg_temp.first_name(n) || ' ' || pg_temp.last_name(n / 3 + n * 11), 'T' || (10000 + n),
  CASE WHEN n % 29 <> 0 THEN now() - make_interval(mins => pg_temp.dice(n, 60000)) END, CASE WHEN n % 41 = 0 THEN now() - interval '30 days' END, now() - make_interval(days => 40 + n % 900)
FROM generate_series(1, 6000) n;
INSERT INTO platform.role_grant (staff_user_id, role_id, clubs)
SELECT pg_temp.id('staff', n), r.id, CASE WHEN n <= 12 THEN NULL WHEN n % 23 = 0 THEN ARRAY(SELECT id FROM large_club WHERE large_club.n BETWEEN x.n % 230 AND x.n % 230 + 19) ELSE ARRAY[pg_temp.id('club', 1 + n % 250)] END
FROM generate_series(1, 6000) x(n) JOIN (SELECT id, row_number() OVER (ORDER BY name) - 1 AS k, count(*) OVER () AS many FROM platform.role WHERE NOT everything) r ON r.k = x.n % r.many
WHERE n % 31 <> 0;
INSERT INTO platform.staff_session (token_hash, staff_user_id, expires_at, ended_at, created_at, last_seen_at, device)
SELECT 'none ' || n || ' ' || d, pg_temp.id('staff', n), now() + interval '8 hours', CASE WHEN d > 0 THEN now() - make_interval(days => d) END, now() - make_interval(days => d), now() - make_interval(days => d, mins => n % 400), 'Chrome on Windows'
FROM generate_series(1, 6000) n CROSS JOIN generate_series(0, 29) d WHERE n % 29 <> 0 AND (n + d) % 3 = 0;

-- ---------------------------------------------------------------- schedule

INSERT INTO bookings.activity_group (id, name) SELECT pg_temp.id('group', n), pg_temp.pick('{Studio,Strength,Water,Racket,Kids,Mind and body}'::text[], n) FROM generate_series(0, 5) n;
INSERT INTO bookings.qualification_kind (id, name) SELECT pg_temp.id('kind', n), pg_temp.pick('{Ride,Yoga,Strength,Swim,Tennis,Pilates,Boxing,Dance,Climb,Row,First aid,Barre}'::text[], n) FROM generate_series(0, 11) n;
INSERT INTO bookings.activity (id, group_id, kind, name, minutes, capacity, waitlist_size, rule_id, qualification_id, entitlement)
SELECT pg_temp.id('activity', n), pg_temp.id('group', n % 6), 'class', pg_temp.pick('{Ride,Yoga,Strength,Swim,Tennis,Pilates,Boxing,Dance,Climb,Row,Stretch,Barre}'::text[], n) || ' '
    || pg_temp.pick('{45,Express,Power,Flow,Basics,Club,Late,Early,Plus,Tempo}'::text[], n / 12), CASE WHEN n % 3 = 0 THEN 45 ELSE 60 END, 12 + n % 4 * 6, 10,
  '01900000-0000-7000-8000-000000000001', CASE WHEN n % 12 = 10 THEN NULL ELSE pg_temp.id('kind', n % 12) END, 'classes'
FROM generate_series(0, 119) n;
INSERT INTO bookings.space (id, club_id, kind, name, holds)
SELECT pg_temp.id('room ' || c.n, k), c.id, pg_temp.pick('{studio,room,court,pool}'::text[], k / 4), pg_temp.pick('{Studio,Room,Court,Pool}'::text[], k / 4) || ' ' || 1 + k, 20 + k % 5 * 5
FROM large_club c CROSS JOIN LATERAL generate_series(0, c.rooms - 1) k;

CREATE TEMP TABLE large_coach AS
  SELECT pg_temp.id('coach', row_number() OVER (ORDER BY c.n, k)) AS id, c.id AS club_id, c.n AS club, k, row_number() OVER (ORDER BY c.n, k) AS n
  FROM large_club c CROSS JOIN LATERAL generate_series(0, c.coaches - 1) k;
INSERT INTO bookings.instructor (id, name, staff_user_id, state)
SELECT id, coalesce((SELECT name FROM platform.staff_user WHERE id = pg_temp.id('staff', 100 + n)), 'Ada Moss'), pg_temp.id('staff', 100 + n), 'active' FROM large_coach;
INSERT INTO bookings.instructor_club (instructor_id, club_id) SELECT id, club_id FROM large_coach;
-- Some teach at the next club as well.
INSERT INTO bookings.instructor_club (instructor_id, club_id) SELECT id, pg_temp.id('club', 2 + club % 249) FROM large_coach WHERE n % 6 = 0 ON CONFLICT DO NOTHING;
INSERT INTO bookings.instructor_qualification (id, instructor_id, qualification_id, level, issued_on, expires_on)
SELECT pg_temp.id('holds ' || q, n), id, pg_temp.id('kind', (n + q * 5) % 12), 1 + (n % 4 = 0)::int, current_date - 400, CASE WHEN n % 5 = 0 THEN NULL ELSE current_date - 20 + pg_temp.dice(n * 3 + q, 700) END
FROM large_coach CROSS JOIN generate_series(0, 4) q;
INSERT INTO bookings.instructor_hours (id, instructor_id, club_id, weekday, from_time, to_time)
SELECT pg_temp.id('hours ' || d, n), id, club_id, d, CASE WHEN n % 2 = 0 THEN time '06:00' ELSE time '09:00' END, CASE WHEN n % 2 = 0 THEN time '15:00' ELSE time '21:30' END FROM large_coach CROSS JOIN generate_series(1, 7) d WHERE (n + d) % 7 > 1;

-- Row by row these would keep the use of rooms and people right. Here it is worked out once below.
ALTER TABLE bookings.session DISABLE TRIGGER session_fills;
ALTER TABLE bookings.session_staff DISABLE TRIGGER staff_fills;
CREATE TEMP TABLE large_class AS
SELECT pg_temp.id('class ' || c.n || ' ' || d.day, k) AS id, pg_temp.id('activity', (k * 7 + d.g * 3 + c.n + 6000) % 120) AS activity_id, c.id AS club_id, pg_temp.id('room ' || c.n, k % r.used) AS space_id,
  (d.day + make_interval(hours => 6 + (k / r.used)::int)) AT TIME ZONE cl.time_zone AS starts_at, d.day AS on_date, c.n AS club, (k + d.g * 7 + 7000) % c.coaches AS coach
FROM large_club c JOIN platform.club cl ON cl.id = c.id
CROSS JOIN LATERAL (SELECT least(c.rooms, CASE c.n WHEN 1 THEN 12 ELSE 5 END) AS used) r
CROSS JOIN LATERAL (SELECT g, (now() AT TIME ZONE cl.time_zone)::date + g AS day FROM generate_series(-7 * current_setting('large.back')::int, 7 * current_setting('large.ahead')::int - 1) g) d
CROSS JOIN LATERAL generate_series(0, c.classes - 1) k;
INSERT INTO bookings.session (id, activity_id, club_id, space_id, starts_at, ends_at, on_date, capacity, waitlist_size, state, published_at)
SELECT l.id, l.activity_id, l.club_id, l.space_id, l.starts_at, l.starts_at + make_interval(mins => a.minutes), l.on_date, a.capacity, a.waitlist_size, 'published', now()
FROM large_class l JOIN bookings.activity a ON a.id = l.activity_id;
INSERT INTO bookings.session_staff (id, session_id, instructor_id, role) SELECT md5('teaches ' || l.id)::uuid, l.id, c.id, 'lead' FROM large_class l JOIN large_coach c ON c.club = l.club AND c.k = l.coach;
INSERT INTO bookings.space_use SELECT id, space_id, tstzrange(starts_at, ends_at), true FROM bookings.session WHERE space_id IS NOT NULL;
INSERT INTO bookings.instructor_use SELECT st.id, st.instructor_id, tstzrange(s.starts_at, s.ends_at), true FROM bookings.session_staff st JOIN bookings.session s ON s.id = st.session_id;
ALTER TABLE bookings.session ENABLE TRIGGER session_fills;
ALTER TABLE bookings.session_staff ENABLE TRIGGER staff_fills;
