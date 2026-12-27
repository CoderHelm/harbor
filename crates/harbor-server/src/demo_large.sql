-- An invented organization with hundreds of clubs, for finding out what is slow. Only for an empty database.
-- `large.people` says how many members, `large.back` and `large.ahead` how many weeks of classes, `large.bills` how many
-- months of bills there are. The first four clubs have `large.busy` weeks of classes behind them, with people in them.
-- staff1@tidewater.example.com may do everything.
-- Everything is picked by number, so it is the same every time.

-- One of a list, by any number.
CREATE FUNCTION pg_temp.pick(list text[], n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$ SELECT list[1 + abs(n) % cardinality(list)] $$;
-- A number that looks thrown, from another one.
CREATE FUNCTION pg_temp.dice(n bigint, sides int) RETURNS int LANGUAGE sql IMMUTABLE AS $$ SELECT ((n * 7919 + (n / 13) * 104729) % sides)::int $$;
CREATE FUNCTION pg_temp.id(what text, n bigint) RETURNS uuid LANGUAGE sql IMMUTABLE AS $$ SELECT md5(what || ' ' || n)::uuid $$;
CREATE FUNCTION pg_temp.first_name(n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT pg_temp.pick('{Ada,Amir,Ana,Ben,Bianca,Caleb,Carmen,Chidi,Clara,Dara,Diego,Elena,Eli,Emre,Esme,Farah,Felix,Grace,Hana,Hugo,Ines,Isaac,Ivy,Jamal,Jonas,June,Kai,Kira,Leo,Lena,Lucia,Mads,Maya,Milo,Mina,Nadia,Noor,Omar,Owen,Paula,Priya,Quinn,Rafael,Rosa,Rowan,Sami,Sofia,Talia,Theo,Tomas,Uma,Vera,Viktor,Wren,Yara,Yusuf,Zoe}'::text[], n) $$;
CREATE FUNCTION pg_temp.last_name(n bigint) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT regexp_replace(pg_temp.pick('{Abbot,Ames,Barlow,Bell,Birch,Bright,Calder,Carver,Cole,Crane,Dale,Dunn,Ellery,Fenn,Field,Fisk,Garner,Glass,Gray,Hale,Harrow,Hart,Holm,Ives,Jarvis,Keane,Kerr,Lamb,Lark,Lowe,Marsh,Mercer,Moss,Nash,North,Oakes,Orr,Park,Pell,Penn,Quill,Reed,Ridge,Rowe,Rush,Sable,Shaw,Stone,Swan,Tate,Thorn,Vale,Voss,Wade,Wells,West,Wick,Wild,York,Zeller}'::text[], n)
    -- Two names in one make thousands of different ones.
    || CASE WHEN n % 3 = 0 THEN '' ELSE pg_temp.pick('{by,den,gate,ford,ham,ley,man,more,ridge,sen,son,ton,well,wood,worth}'::text[], n / 7) END, '(.)\1\1', '\1\1') $$;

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

INSERT INTO platform.staff_user (id, email, name, number, last_sign_in_at, disabled_at, created_at, invited_to)
SELECT pg_temp.id('staff', n), 'staff' || n || '@tidewater.example.com', pg_temp.first_name(n) || ' ' || pg_temp.last_name(n / 3 + n * 11), 'T' || (10000 + n),
  CASE WHEN n % 29 <> 0 THEN now() - make_interval(days => CASE WHEN n % 37 = 0 THEN 95 ELSE 0 END, mins => pg_temp.dice(n, 60000)) END, CASE WHEN n % 41 = 0 THEN now() - interval '30 days' END, now() - make_interval(days => 140 + n % 900),
  CASE WHEN n % 29 = 0 THEN 'password' END
FROM generate_series(1, 6000) n;
INSERT INTO platform.role_grant (staff_user_id, role_id, clubs)
SELECT pg_temp.id('staff', n), r.id, CASE WHEN n <= 12 THEN NULL WHEN n % 23 = 0 THEN ARRAY(SELECT id FROM large_club WHERE large_club.n BETWEEN x.n % 230 AND x.n % 230 + 19) ELSE ARRAY[pg_temp.id('club', 1 + n % 250)] END
FROM generate_series(1, 6000) x(n) JOIN (SELECT id, row_number() OVER (ORDER BY name) - 1 AS k, count(*) OVER () AS many FROM platform.role WHERE NOT everything) r ON r.k = x.n % r.many
WHERE n % 31 <> 0;
INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT pg_temp.id('staff', 1), id FROM platform.role WHERE everything;
-- Twelve regions in four countries, and 40 people who look after one of them.
INSERT INTO platform.region (id, name)
VALUES (pg_temp.id('country', 1), 'United States'), (pg_temp.id('country', 2), 'United Kingdom'), (pg_temp.id('country', 3), 'Canada'), (pg_temp.id('country', 4), 'Ireland');
INSERT INTO platform.region (id, name, inside)
SELECT pg_temp.id('region', n), name, pg_temp.id('country', CASE WHEN n <= 6 THEN 1 WHEN n <= 9 THEN 2 WHEN n <= 11 THEN 3 ELSE 4 END)
FROM unnest('{Northeast,Mid Atlantic,Southeast,Midwest,Mountain,Pacific,London,Midlands,Scotland,Ontario,Quebec,Leinster}'::text[]) WITH ORDINALITY x (name, n);
INSERT INTO platform.club_region (club_id, region_id)
SELECT id, pg_temp.id('region', CASE country WHEN 'US' THEN 1 + n % 6 WHEN 'GB' THEN 7 + n % 3 WHEN 'CA' THEN 10 + n % 2 ELSE 12 END) FROM large_club;
INSERT INTO platform.club_set (id, name) VALUES (pg_temp.id('set', 1), 'Clubs with a pool'), (pg_temp.id('set', 2), 'Open all night');
INSERT INTO platform.club_in_set (set_id, club_id) SELECT pg_temp.id('set', 1 + n % 2), id FROM large_club WHERE n % 7 < 3;
INSERT INTO platform.role_over (staff_user_id, role_id, region_id)
SELECT pg_temp.id('staff', n), r.id, CASE WHEN n % 10 = 0 THEN pg_temp.id('country', 1 + n / 10 % 4) ELSE pg_temp.id('region', 1 + n % 12) END
FROM generate_series(13, 52) n JOIN platform.role r ON r.name = 'Club manager';
INSERT INTO platform.staff_session (token_hash, staff_user_id, expires_at, ended_at, created_at, last_seen_at, device)
SELECT 'none ' || n || ' ' || d, pg_temp.id('staff', n), now() + interval '8 hours', CASE WHEN d > 0 THEN now() - make_interval(days => d) END, now() - make_interval(days => d), now() - make_interval(days => d, mins => n % 400), 'Chrome on Windows'
FROM generate_series(1, 6000) n CROSS JOIN generate_series(0, 29) d WHERE n % 29 <> 0 AND n % 37 <> 0 AND (n + d) % 3 = 0;
-- Most come with the company directory. A few have only a password, and those in Finance wait for the directory.
INSERT INTO platform.sign_in_provider (id, kind, name, issuer, client_id, address, domains, checked_at, tried_at, on_at)
VALUES (pg_temp.id('directory', 1), 'openid', 'Microsoft', 'https://login.tidewater.example.com', 'harbor', 'https://desk.tidewater.example.com/sign-in', '{tidewater.example.com}', now(), now(), now());
INSERT INTO platform.staff_identity (id, staff_user_id, provider_id, issuer, subject, email, two_step, last_sign_in_at)
SELECT pg_temp.id('way', n), u.id, CASE WHEN n % 19 <> 0 THEN pg_temp.id('directory', 1) END, 'https://login.tidewater.example.com', u.number, u.email, true, u.last_sign_in_at
FROM generate_series(2, 6000) n JOIN platform.staff_user u ON u.id = pg_temp.id('staff', n) WHERE u.last_sign_in_at IS NOT NULL;
UPDATE platform.role SET needs_directory = true WHERE name = 'Finance';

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
CROSS JOIN LATERAL (SELECT g, (now() AT TIME ZONE cl.time_zone)::date + g AS day FROM generate_series(-7 * CASE WHEN c.n <= 4 THEN current_setting('large.busy')::int ELSE current_setting('large.back')::int END, 7 * current_setting('large.ahead')::int - 1) g) d
CROSS JOIN LATERAL generate_series(0, c.classes - 1) k;
INSERT INTO bookings.session (id, activity_id, club_id, space_id, starts_at, ends_at, on_date, capacity, waitlist_size, state, published_at)
SELECT l.id, l.activity_id, l.club_id, l.space_id, l.starts_at, l.starts_at + make_interval(mins => a.minutes), l.on_date, a.capacity, a.waitlist_size, 'published', now()
FROM large_class l JOIN bookings.activity a ON a.id = l.activity_id;
INSERT INTO bookings.session_staff (id, session_id, instructor_id, role) SELECT md5('teaches ' || l.id)::uuid, l.id, c.id, 'lead' FROM large_class l JOIN large_coach c ON c.club = l.club AND c.k = l.coach;
INSERT INTO bookings.space_use SELECT id, space_id, tstzrange(starts_at, ends_at), true FROM bookings.session WHERE space_id IS NOT NULL;
INSERT INTO bookings.instructor_use SELECT st.id, st.instructor_id, tstzrange(s.starts_at, s.ends_at), true FROM bookings.session_staff st JOIN bookings.session s ON s.id = st.session_id;
ALTER TABLE bookings.session ENABLE TRIGGER session_fills;
ALTER TABLE bookings.session_staff ENABLE TRIGGER staff_fills;

-- ------------------------------------------------------------ plans and firms

INSERT INTO catalog.plan (id, name, description, billing_cadence, commitment_months, notice_days, people_covered)
SELECT pg_temp.id('plan', n), pg_temp.pick('{One Club,All Clubs,Off Peak,Weekend,Student,Family,Junior,Swim,Racket,Studio,Senior,Corporate,Founder,Day Pass,Remote,Couple}'::text[], n)
    || pg_temp.pick('{""," Plus"," Flex"," Annual"," Lite"}'::text[], n / 16) || CASE WHEN n >= 80 THEN ' ' || 2020 + n / 80 ELSE '' END,
  'Access to the club, with classes.', CASE WHEN n / 16 % 5 = 3 THEN 'yearly' WHEN n % 16 = 13 THEN 'once' ELSE 'monthly' END, CASE WHEN n % 3 = 0 THEN 12 END, 30, CASE n % 16 WHEN 5 THEN 5 WHEN 15 THEN 2 ELSE 1 END
FROM generate_series(0, 399) n;

INSERT INTO people.company (id, name, contact_name, contact_email)
SELECT pg_temp.id('company', n), pg_temp.last_name(n * 17 + 3) || ' ' || pg_temp.pick('{Partners,Labs,Studio,Freight,Dental,Legal,Foods,Press,Design,Marine}'::text[], n) || ' ' || n, pg_temp.first_name(n) || ' ' || pg_temp.last_name(n), 'office' || n || '@example.com'
FROM generate_series(1, 3000) n;
INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, plan_id, basis_points, starts_on)
SELECT pg_temp.id('agreement', n), pg_temp.id('company', n * 10), 'Staff rate', 'Everybody who works there.', pg_temp.id('plan', n % 400), 1000 + n % 4 * 500, current_date - 300 FROM generate_series(1, 300) n;

-- ----------------------------------------------------------------- members

-- Row by row the rules of the tables would take hours. What is written below keeps to them.
SET session_replication_role = replica;

-- What each plan costs, in the money of each country. Some change soon.
INSERT INTO catalog.item (id, kind) SELECT pg_temp.id('list price ' || currency, n), 'price' FROM generate_series(0, 399) n CROSS JOIN (SELECT DISTINCT currency FROM platform.club) c;
INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by, published_at)
SELECT pg_temp.id('list price ' || currency || ' ' || number, n), pg_temp.id('list price ' || currency, n), number, 'List price ' || currency,
  jsonb_build_object('name', 'List price ' || currency, 'product', pg_temp.id('plan', n), 'amount', jsonb_build_object('amount_minor', 2900 + n % 40 * 500 + number * 300 - 300, 'currency', trim(currency)), 'clubs', to_jsonb(clubs)),
  clubs, CASE number WHEN 1 THEN current_date - 900 ELSE (date_trunc('month', current_date) + interval '2 months')::date END, 'harbor', '{"kind": "system", "name": "Demo"}', '{"kind": "system", "name": "Demo"}', now()
FROM generate_series(0, 399) n CROSS JOIN (SELECT currency, array_agg(id ORDER BY id) AS clubs FROM platform.club GROUP BY currency) c CROSS JOIN generate_series(1, 2) number WHERE number = 1 OR n % 20 = 0;
INSERT INTO catalog.item (id, kind) SELECT pg_temp.id('next plan', n), 'plan' FROM generate_series(1, 6) n;
INSERT INTO catalog.draft (item_id, title, body, writers)
SELECT pg_temp.id('next plan', n), 'Summer ' || n, jsonb_build_object('name', 'Summer ' || n, 'billing_cadence', 'monthly', 'people_covered', 1), '[]' FROM generate_series(1, 6) n;

CREATE TEMP TABLE large_member AS
SELECT m.n, pg_temp.id('person', m.n) AS id, c.id AS club_id, c.n AS club, cl.currency, m.n % 9 = 0 AS child,
  -- A child is on the membership of the grown up before.
  pg_temp.id('person', CASE WHEN m.n % 9 = 0 THEN m.n - 1 ELSE m.n END) AS payer_id,
  CASE WHEN x.d < 62 THEN 'active' WHEN x.d < 65 THEN 'frozen' WHEN x.d < 67 THEN 'pending' WHEN x.d < 85 THEN 'ended' END AS state,
  current_date - 10 - pg_temp.dice(m.n, 3000) AS joined_on
FROM generate_series(1, current_setting('large.people')::int) m(n)
CROSS JOIN LATERAL (SELECT pg_temp.dice(CASE WHEN m.n % 9 = 0 THEN m.n - 1 ELSE m.n END, 100) AS d, CASE WHEN m.n % 90 IN (8, 9) THEN 1 ELSE 1 + (CASE WHEN m.n % 9 = 0 THEN m.n - 1 ELSE m.n END) % 250 END AS club) x
JOIN large_club c ON c.n = x.club JOIN platform.club cl ON cl.id = c.id;

INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id, status, joined_on, created_at)
SELECT id, pg_temp.first_name(n * 13 + n / 57), pg_temp.last_name((CASE WHEN child THEN n - 1 ELSE n END) * 7), CASE WHEN child THEN current_date - 1500 - pg_temp.dice(n, 4600) ELSE current_date - 6700 - pg_temp.dice(n, 23000) END,
  club_id, CASE WHEN n % 37 = 0 THEN 'closed' ELSE 'active' END, joined_on, joined_on
FROM large_member;
INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) SELECT pg_temp.id('mail', n), id, 'email', 'member' || n || '@example.com', true FROM large_member WHERE NOT child;
INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) SELECT pg_temp.id('phone', n), id, 'phone', '+1555' || lpad(n::text, 7, '0'), true FROM large_member WHERE NOT child AND n % 5 <> 0;
-- One child in twelve has nobody who can sign for them.
INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT pg_temp.id('guardian', n), payer_id, id, 'guardian', '{book_for,pay_for,pick_up,sign_for,view}' FROM large_member WHERE child AND n % 108 <> 0;
INSERT INTO people.company_employee (id, company_id, person_id, name, email, added_on)
SELECT pg_temp.id('employee', m.n), pg_temp.id('company', 1 + m.n / 20 % 3000), m.id, p.first_name || ' ' || p.last_name, 'member' || m.n || '@example.com', m.joined_on FROM large_member m JOIN people.person p ON p.id = m.id WHERE m.n % 20 = 7 AND NOT m.child;

INSERT INTO billing.club_settings (club_id, legal_name) SELECT id, name FROM platform.club ON CONFLICT DO NOTHING;
INSERT INTO billing.provider_account (id, club_id, provider, key_name) SELECT pg_temp.id('provider', n), id, 'demo', 'demo' FROM large_club;

CREATE TEMP TABLE large_payer AS
SELECT m.n, m.id AS person_id, m.club_id, m.club, m.currency, m.state, m.joined_on, pg_temp.id('account', m.n) AS account_id, pg_temp.id('membership', m.n) AS membership_id, pg_temp.id('method', m.n) AS method_id, pl.id AS plan_id,
  2900 + pl.n % 40 * 500 AS price, pl.billing_cadence AS cadence, m.n % 33 = 0 AS by_invoice, m.n % 11 <> 0 AS has_method, m.n % 4 = 0 AS bank,
  CASE m.state WHEN 'ended' THEN least(m.joined_on + 30 + pg_temp.dice(m.n * 3, 1500), date_trunc('month', current_date)::date - 1) END AS ended_on
FROM large_member m JOIN LATERAL (SELECT id, billing_cadence, k AS n FROM (SELECT pg_temp.id('plan', m.n / 3 % 400) AS want, m.n / 3 % 400 AS k) w JOIN catalog.plan p ON p.id = w.want) pl ON true
WHERE NOT m.child AND m.state IS NOT NULL;

INSERT INTO billing.account (id, person_id, club_id, currency, collect, terms_days, created_at) SELECT account_id, person_id, club_id, currency, CASE WHEN by_invoice THEN 'invoice' ELSE 'charge' END, CASE WHEN by_invoice THEN 30 END, joined_on FROM large_payer;
INSERT INTO billing.account (id, company_id, club_id, currency, collect, terms_days) SELECT pg_temp.id('firm', f), pg_temp.id('company', f), c.id, c.currency, 'invoice', 30 FROM generate_series(1, 3000) f JOIN large_club l ON l.n = 1 + f % 250 JOIN platform.club c ON c.id = l.id;
INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, last_four, expires_on, is_default)
SELECT method_id, account_id, 'demo', 'tok_demo_' || account_id, CASE WHEN bank THEN 'bank' ELSE 'card' END, CASE WHEN bank THEN 'Bank account' ELSE pg_temp.pick('{Visa,Mastercard,Amex}'::text[], n) END, lpad((n % 10000)::text, 4, '0'),
  CASE WHEN NOT bank THEN (date_trunc('month', current_date) + make_interval(months => 1 + pg_temp.dice(n * 5, 60)))::date - 1 END, true
FROM large_payer WHERE has_method;
-- What was paid for ends with last month, so this month is still to be billed.
INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, ends_on, commitment_ends_on, billed_through, created_at)
SELECT membership_id, account_id, plan_id, club_id, state, CASE state WHEN 'pending' THEN current_date + 1 + n % 20 ELSE joined_on END,
  coalesce(ended_on, CASE WHEN state = 'active' AND n % 40 = 0 THEN current_date + n % 60 END), CASE WHEN n % 3 = 0 THEN joined_on + 365 END,
  CASE WHEN state IN ('active', 'frozen') THEN greatest(joined_on, date_trunc('month', current_date)::date) - 1 END, joined_on
FROM large_payer;
INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on, ends_on)
SELECT pg_temp.id('on it', m.n), p.membership_id, m.id, CASE WHEN m.child THEN 'covered' ELSE 'holder' END, CASE p.state WHEN 'pending' THEN current_date + 1 + p.n % 20 ELSE p.joined_on END, p.ended_on
FROM large_member m JOIN large_payer p ON p.person_id = m.payer_id;
INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on)
SELECT pg_temp.id('price', n), membership_id, price, currency, 'list_price', CASE state WHEN 'pending' THEN current_date + 1 + n % 20 ELSE joined_on END FROM large_payer;
INSERT INTO memberships.membership_freeze (id, membership_id, starts_on, ends_on, reason)
SELECT pg_temp.id('freeze', n), membership_id, greatest(joined_on, current_date - 9), CASE WHEN n % 5 > 0 THEN current_date + 20 + n % 60 END, 'Travel' FROM large_payer WHERE state = 'frozen';

-- ------------------------------------------------------------------- money

-- The months before this one: a bill for everybody who pays by the month, and most of them paid.
CREATE TEMP TABLE large_bill AS
SELECT p.*, back, (date_trunc('month', current_date) - make_interval(months => back))::date AS day, pg_temp.id('bill ' || back, p.n) AS bill_id, pg_temp.id('pay ' || back, p.n) AS payment_id,
  row_number() OVER (PARTITION BY p.club_id ORDER BY back DESC, p.n) AS number, CASE WHEN by_invoice THEN (p.n + back) % 3 > 0 ELSE has_method AND (p.n + back * 7) % 26 > 0 END AS paid
FROM large_payer p CROSS JOIN generate_series(1, current_setting('large.bills')::int) back
WHERE p.cadence = 'monthly' AND p.state IN ('active', 'frozen') AND p.joined_on < date_trunc('month', current_date) - make_interval(months => back);

INSERT INTO billing.invoice (id, club_id, account_id, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, period_start, period_end, bill_to, bill_from, actor, created_at)
SELECT bill_id, club_id, account_id, number, 'INV-', currency, price, 0, price, day, CASE WHEN by_invoice THEN day + 30 ELSE day END, day, (day + interval '1 month')::date - 1, '{}', '{}', '{"kind": "system", "name": "Billing"}', day FROM large_bill;
INSERT INTO billing.billed_days (id, membership_id, first_day, last_day, billed_by, amount_minor, club_id, tax_rates, prices_include_tax, made_of)
SELECT md5('days ' || bill_id)::uuid, membership_id, day, (day + interval '1 month')::date - 1, 'harbor', price, club_id, '[]', false, '{}' FROM large_bill;
INSERT INTO billing.invoice_line (id, invoice_id, position, description, net_minor, tax_minor, tax_category, ledger_code, membership_id, plan_id, person_id, period_start, period_end, billed_days_id, once_key)
SELECT md5('line ' || bill_id)::uuid, bill_id, 1, 'Membership', price, 0, 'none', 'income', membership_id, plan_id, person_id, day, (day + interval '1 month')::date - 1, md5('days ' || bill_id)::uuid, membership_id || ' ' || day FROM large_bill;
INSERT INTO billing.payment (id, club_id, account_id, invoice_id, method_id, provider_account_id, how, amount_minor, taken_minor, currency, state, cause, provider, provider_ref, decline_code, decline_text, received_on, tried_on, actor, created_at, settled_at)
SELECT payment_id, club_id, account_id, bill_id, CASE WHEN has_method THEN method_id END, CASE WHEN how IN ('card', 'bank') THEN pg_temp.id('provider', club) END, how, price, CASE WHEN paid THEN price END, currency,
  CASE WHEN paid THEN 'paid' ELSE 'declined' END, CASE WHEN how = 'check' THEN 'staff' ELSE 'run' END, CASE WHEN how <> 'check' THEN 'demo' END, CASE WHEN how <> 'check' THEN 'ch_' || payment_id END,
  CASE WHEN NOT paid THEN 'no_funds' END, CASE WHEN NOT paid THEN 'Not enough money on the card.' END, CASE WHEN paid THEN day + 1 END, day, '{"kind": "system", "name": "Billing"}', day + interval '5 hours', day + interval '6 hours'
FROM (SELECT *, CASE WHEN by_invoice OR NOT has_method THEN 'check' WHEN bank THEN 'bank' ELSE 'card' END AS how FROM large_bill) b WHERE paid OR how <> 'check';
INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind, source_id, created_at) SELECT md5('settles ' || bill_id)::uuid, bill_id, price, 'payment', payment_id, day FROM large_bill WHERE paid;
INSERT INTO billing.ledger_txn (id, club_id, kind, source_id, created_at)
SELECT md5('book ' || bill_id)::uuid, club_id, 'invoice', bill_id, day FROM large_bill UNION ALL SELECT md5('book ' || payment_id)::uuid, club_id, 'payment', payment_id, day FROM large_bill WHERE paid;
INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, memo, actor, created_at)
SELECT md5(x.code || x.what)::uuid, md5('book ' || x.what)::uuid, b.club_id, x.on_day, x.code, x.account, x.amount, b.currency, x.memo, '{"kind": "system", "name": "Billing"}', b.day
FROM large_bill b CROSS JOIN LATERAL (VALUES ('receivable', b.bill_id, b.account_id, b.price, b.day, 'Invoice', true), ('income', b.bill_id, NULL, -b.price, b.day, 'Invoice', true),
  (CASE WHEN b.by_invoice OR NOT b.has_method THEN 'undeposited' ELSE 'clearing' END, b.payment_id, NULL, b.price, b.day + 1, 'Payment', b.paid), ('receivable', b.payment_id, b.account_id, -b.price, b.day + 1, 'Payment', b.paid))
  x (code, what, account, amount, on_day, memo, there) WHERE x.there;
INSERT INTO billing.invoice_counter (club_id, kind, last) SELECT club_id, 'invoice', max(number) FROM large_bill GROUP BY club_id ON CONFLICT DO NOTHING;

-- Whoever did not pay is reminded, a week after and then every other week.
CREATE TEMP TABLE large_debt AS SELECT account_id, club_id, n, by_invoice, min(day) AS day, (array_agg(payment_id ORDER BY day DESC))[1] AS payment_id, has_method, method_id FROM large_bill WHERE NOT paid GROUP BY account_id, club_id, n, by_invoice, has_method, method_id;
INSERT INTO billing.debt_step (id, club_id, after_days, action, message, place)
SELECT pg_temp.id('step ' || s.nr, c.n), c.id, s.days, s.action, s.message, s.nr FROM large_club c CROSS JOIN (VALUES (1, 3, 'retry', NULL), (2, 7, 'message', 'A payment did not go through. Please look at your card.'), (3, 21, 'message', 'Your membership is still to be paid.'), (4, 45, 'person', NULL)) s (nr, days, action, message);
INSERT INTO billing.debt_case (id, club_id, account_id, opened_on, promised_on, promised_minor, created_at)
SELECT pg_temp.id('debt', n), club_id, account_id, day, CASE WHEN n % 19 = 0 THEN current_date + 5 END, CASE WHEN n % 19 = 0 THEN 2000 END, day + interval '5 hours' FROM large_debt WHERE NOT by_invoice;
INSERT INTO billing.debt_step_done (case_id, step_id, done_on, action, message, after_days)
SELECT pg_temp.id('debt', d.n), s.id, d.day + s.after_days, s.action, s.message, s.after_days FROM large_debt d JOIN billing.debt_step s ON s.club_id = d.club_id WHERE NOT d.by_invoice AND d.day + s.after_days <= current_date;
INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next, created_at, updated_at)
SELECT pg_temp.id('failure', n), payment_id, account_id, method_id, 'declined', c.code, c.cause, c.next, now(), now()
FROM large_debt JOIN LATERAL (SELECT * FROM (VALUES (0, 'no_funds', 'no_money', 'again'), (1, 'no_funds', 'no_money', 'again'), (2, 'closed', 'closed', 'another'), (3, 'expired', 'expired', 'another'), (4, 'refused', 'refused', 'again')) v (k, code, cause, next) WHERE k = n % 5) c ON true
WHERE has_method AND NOT by_invoice;


-- ---------------------------------------------------------------- bookings

-- The classes of the first four clubs have people in them, up to three days ahead.
CREATE TEMP TABLE large_guest AS SELECT m.club_id, m.id, row_number() OVER (PARTITION BY m.club_id ORDER BY m.n) - 1 AS k, count(*) OVER (PARTITION BY m.club_id) AS many
  FROM large_member m WHERE m.club <= 4 AND m.state = 'active' AND NOT m.child AND m.n % 37 <> 0;
CREATE INDEX ON large_guest (club_id, k);
ANALYZE large_guest;
CREATE TEMP TABLE large_place AS
SELECT s.id AS session_id, s.starts_at, s.ends_at, s.capacity, l.club_id, row_number() OVER (ORDER BY l.club, s.starts_at, s.id) AS n FROM large_class l JOIN bookings.session s ON s.id = l.id WHERE l.club <= 4 AND l.on_date <= current_date + 3;
INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by, created_at)
SELECT md5('seat ' || p.session_id || seat)::uuid, p.session_id, g.id, CASE WHEN p.ends_at > now() THEN 'booked' WHEN (p.n + seat) % 13 = 0 THEN 'no_show' ELSE 'attended' END, 'membership', least(now(), p.starts_at - interval '2 days')
FROM large_place p JOIN (SELECT DISTINCT club_id, many FROM large_guest) c ON c.club_id = p.club_id CROSS JOIN LATERAL generate_series(1, p.capacity * 7 / 10) seat JOIN large_guest g ON g.club_id = p.club_id AND g.k = (p.n * 31 + seat * 97) % c.many
WHERE p.n % 41 > 0 ON CONFLICT DO NOTHING;
UPDATE bookings.session s SET taken = b.n FROM (SELECT session_id, count(*) AS n FROM bookings.booking GROUP BY 1) b WHERE b.session_id = s.id;

SET session_replication_role = origin;

ANALYZE;

-- What is kept ready for the lists.
SELECT catalog.note_plan_reach();
INSERT INTO people.listed SELECT * FROM people.to_list;
SELECT billing.keep_owing(array_agg(id)) FROM billing.account;
ANALYZE billing.owing;
INSERT INTO billing.open_invoice TABLE billing.to_open;
ANALYZE billing.open_invoice;
INSERT INTO billing.unpaid SELECT * FROM billing.to_unpaid;
INSERT INTO billing.falls_due SELECT o.account_id, o.club_id, d.due_on, d.minor FROM billing.owing o CROSS JOIN LATERAL billing.due_days(o.account_id) d WHERE o.person_id IS NOT NULL AND o.open_minor > 0;
INSERT INTO billing.falls_due_kept SELECT id FROM platform.club;
ANALYZE billing.falls_due;
INSERT INTO billing.not_banked SELECT * FROM billing.not_banked_now;
ANALYZE billing.not_banked;
SELECT catalog.keep_plan_counts(platform.today(NULL));
