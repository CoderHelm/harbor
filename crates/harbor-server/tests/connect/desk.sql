CREATE SCHEMA frontdesk;
CREATE TABLE frontdesk.refreshes (finished timestamptz NOT NULL);
CREATE TABLE frontdesk.sites (site_no int PRIMARY KEY, title text NOT NULL, clock text NOT NULL);
CREATE TABLE frontdesk.folk (no bigint PRIMARY KEY, names text NOT NULL, born timestamptz, mail text, mobile text, regular_site int, touched timestamptz NOT NULL);
CREATE TABLE frontdesk.products (sku text PRIMARY KEY, label text NOT NULL, cycle char(3) NOT NULL);
CREATE TABLE frontdesk.agreements (no bigint PRIMARY KEY, sku text NOT NULL, site_no int NOT NULL, holder bigint NOT NULL, status smallint NOT NULL,
  begins timestamp NOT NULL, finishes timestamp, cents int NOT NULL, touched timestamptz NOT NULL);
CREATE TABLE frontdesk.entries (no bigint PRIMARY KEY, folk_no bigint NOT NULL, site_no int NOT NULL, cents int NOT NULL, voided boolean NOT NULL DEFAULT false);
CREATE TABLE frontdesk.firms (firm_no int PRIMARY KEY, title text NOT NULL, days_to_pay int);
CREATE TABLE frontdesk.sharing (no bigint PRIMARY KEY, agreement bigint NOT NULL, folk_no bigint, firm_no int, part text NOT NULL, cents int, hundredths numeric(7, 4));
CREATE TABLE frontdesk.products_to_come (LIKE frontdesk.products);

INSERT INTO frontdesk.refreshes VALUES (now() - interval '10 minutes');
INSERT INTO frontdesk.sites VALUES (1, 'Tidewater Pier', 'America/New_York'), (2, 'Tidewater Mission', 'America/Los_Angeles');
INSERT INTO frontdesk.products VALUES ('ALL', 'All clubs', 'MON'), ('KID', 'Swim school', 'MON'), ('YR', 'One year', 'ANN');
-- born and begins are days, kept as the midnight they began at in New York
INSERT INTO frontdesk.folk SELECT n, 'Moss, Ada ' || n, (date '1970-01-01' + n * 7)::timestamp AT TIME ZONE 'America/New_York',
    CASE WHEN n % 3 > 0 THEN 'Ada.' || n || '@Tidewater.example' END, CASE WHEN n % 2 = 0 THEN '+1212555' || lpad(n::text, 4, '0') END,
    1 + n % 2, now() - interval '40 days' FROM generate_series(1, 300) n;
INSERT INTO frontdesk.agreements SELECT 9000 + n, (ARRAY['ALL', 'KID', 'YR'])[1 + n % 3], 1 + n % 2, n, CASE WHEN n % 10 = 0 THEN 9 ELSE 1 END,
    (date '2024-01-01' + n)::timestamp AT TIME ZONE 'America/New_York' AT TIME ZONE 'UTC',
    CASE WHEN n % 10 = 0 THEN (date '2024-01-01' + n + 30)::timestamp AT TIME ZONE 'America/New_York' AT TIME ZONE 'UTC' END,
    9900 + n * 7, now() - interval '40 days' FROM generate_series(1, 200) n;
INSERT INTO frontdesk.entries SELECT n, 1 + n % 50, 1 + (n % 50) % 2, CASE WHEN n % 4 = 0 THEN -333 ELSE 1019 END, n % 11 = 0 FROM generate_series(1, 400) n;
INSERT INTO frontdesk.firms VALUES (1, 'Quayside Books', 30);
INSERT INTO frontdesk.sharing VALUES (1, 9004, NULL, 1, 'SUM', 4000, NULL), (2, 9004, 4, NULL, 'REST', NULL, NULL),
  (3, 9005, 6, NULL, 'PCT', NULL, 33.3333), (4, 9005, 5, NULL, 'REST', NULL, NULL);
