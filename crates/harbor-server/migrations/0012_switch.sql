-- Who runs what while a club moves here from another system, and the move itself.

-- No row means the club never followed another system: files may be loaded and staff may edit.
CREATE TABLE platform.run_by (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  area         text NOT NULL CHECK (area IN ('people', 'memberships', 'payments', 'classes', 'documents', 'access')),
  -- one type of class. Empty for all that have no row of their own
  activity_id  uuid,
  -- there: the current system, and Harbor follows it. here: Harbor
  runner       text NOT NULL CHECK (runner IN ('there', 'here')),
  since        timestamptz NOT NULL DEFAULT now(),
  -- set for payments once the club confirmed that nobody is billed there any more
  charge_from  timestamptz,
  version      int NOT NULL DEFAULT 1,
  UNIQUE NULLS NOT DISTINCT (club_id, area, activity_id),
  CHECK (activity_id IS NULL OR area = 'classes'),
  CHECK (charge_from IS NULL OR (area = 'payments' AND runner = 'here'))
);

CREATE TABLE platform.move (
  id             uuid PRIMARY KEY,
  -- what the club is called, also before it is in Harbor
  name           text NOT NULL CHECK (name <> ''),
  club_id        uuid REFERENCES platform.club (id),
  -- the short name of the current system, the same as in its imports
  source         text CHECK (source ~ '^[a-z0-9-]{1,60}$' AND source <> 'harbor'),
  size           text NOT NULL CHECK (size IN ('small', 'large')),
  switch_on      date NOT NULL,
  billing_day    int NOT NULL CHECK (billing_day BETWEEN 1 AND 31),
  lead           text NOT NULL DEFAULT '',
  state          text NOT NULL DEFAULT 'preparing' CHECK (state IN ('preparing', 'switched', 'closed', 'dropped')),
  -- from here on only the last import may change this club
  frozen_at      timestamptz,
  last_import_id uuid REFERENCES platform.import_batch (id),
  -- how many members staff compare by eye
  sample         int NOT NULL DEFAULT 20 CHECK (sample BETWEEN 5 AND 200),
  switched_at    timestamptz,
  keep_files     boolean NOT NULL DEFAULT false,
  closed_at      timestamptz,
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (state NOT IN ('switched', 'closed') OR (club_id IS NOT NULL AND switched_at IS NOT NULL))
);
CREATE UNIQUE INDEX move_club ON platform.move (club_id) WHERE state IN ('preparing', 'switched');
CREATE INDEX move_source ON platform.move (source) WHERE state IN ('preparing', 'switched');

-- Harbor taking over a club, some of its people or some of its classes, in earnest or as a rehearsal.
CREATE TABLE platform.move_turn (
  id            uuid PRIMARY KEY,
  move_id       uuid NOT NULL REFERENCES platform.move (id),
  what          text NOT NULL CHECK (what IN ('club', 'people', 'classes')),
  name          text NOT NULL,
  rehearsal     boolean NOT NULL DEFAULT false,
  activities    uuid[] NOT NULL DEFAULT '{}',
  -- the rows of run_by it changed, which is what going back returns
  took          uuid[] NOT NULL DEFAULT '{}',
  state         text NOT NULL DEFAULT 'switching' CHECK (state IN ('switching', 'switched', 'returning', 'back', 'stopped', 'closed')),
  -- all it covers as it was at the switch, as a file
  snapshot_key  text,
  failure       text,
  started_by    jsonb NOT NULL,
  started_at    timestamptz NOT NULL DEFAULT now(),
  switched_at   timestamptz,
  -- who said that the current system no longer bills them, and which payers were on the list then
  off_by        jsonb,
  off_at        timestamptz,
  off_payers    uuid[] NOT NULL DEFAULT '{}',
  -- who let Harbor charge them, after an export made since then agreed
  confirmed_by  jsonb,
  confirmed_at  timestamptz,
  returned_by   jsonb,
  why_back      text,
  returned_at   timestamptz,
  CHECK (state NOT IN ('switched', 'returning', 'back', 'closed') OR (switched_at IS NOT NULL AND snapshot_key IS NOT NULL)),
  CHECK (NOT rehearsal OR confirmed_at IS NULL),
  CHECK (confirmed_at IS NULL OR off_at IS NOT NULL),
  CHECK (what = 'classes' OR activities = '{}')
);
CREATE UNIQUE INDEX move_turn_club ON platform.move_turn (move_id) WHERE what = 'club' AND state IN ('switching', 'switched', 'returning');

-- People Harbor runs before the rest of their club, for what they hold at that club. Another club of
-- theirs stays with whoever runs it, and may still bill them.
CREATE TABLE platform.person_here (
  turn_id      uuid NOT NULL REFERENCES platform.move_turn (id),
  person_id    uuid NOT NULL REFERENCES people.person (id),
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  -- why this person comes along, when nobody chose them by name
  why          text,
  since        timestamptz,
  charge_from  timestamptz,
  ended_at     timestamptz,
  PRIMARY KEY (turn_id, person_id)
);
CREATE UNIQUE INDEX person_here_live ON platform.person_here (person_id, club_id) WHERE ended_at IS NULL;

CREATE TABLE platform.move_ask (
  move_id  uuid NOT NULL REFERENCES platform.move (id),
  kind     text NOT NULL,
  state    text NOT NULL CHECK (state IN ('asked', 'here', 'none')),
  note     text,
  actor    jsonb NOT NULL,
  at       timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (move_id, kind),
  CHECK (state <> 'none' OR (note IS NOT NULL AND note <> ''))
);

-- Why something may stay as it is, with a name under it.
CREATE TABLE platform.move_reason (
  id          uuid PRIMARY KEY,
  move_id     uuid NOT NULL REFERENCES platform.move (id),
  about       text NOT NULL CHECK (about IN ('refused', 'billing', 'payer', 'gone', 'due', 'who_pays')),
  key         text NOT NULL,
  reason      text NOT NULL CHECK (reason <> ''),
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  ended_at    timestamptz
);
CREATE UNIQUE INDEX move_reason_live ON platform.move_reason (move_id, about, key) WHERE ended_at IS NULL;

-- What one of several payers still owes for days the current system billed only to somebody else.
CREATE TABLE platform.move_part (
  id             uuid PRIMARY KEY,
  move_id        uuid NOT NULL REFERENCES platform.move (id),
  turn_id        uuid NOT NULL REFERENCES platform.move_turn (id),
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  account_id     uuid NOT NULL REFERENCES billing.account (id),
  first_day      date NOT NULL,
  last_day       date NOT NULL CHECK (last_day >= first_day),
  amount_minor   bigint NOT NULL CHECK (amount_minor > 0),
  currency       char(3) NOT NULL,
  -- the lines of its bill, as they were worked out when the answer was given
  lines          jsonb NOT NULL,
  because        text NOT NULL CHECK (because <> ''),
  invoice_id     uuid UNIQUE REFERENCES billing.invoice (id),
  waived_why     text CHECK (waived_why <> ''),
  settled_by     jsonb,
  settled_at     timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(invoice_id, waived_why) <= 1),
  CHECK ((num_nonnulls(invoice_id, waived_why) = 1) = (settled_at IS NOT NULL AND settled_by IS NOT NULL))
);
CREATE INDEX move_part_move ON platform.move_part (move_id);
CREATE INDEX move_part_membership ON platform.move_part (membership_id);

CREATE TABLE platform.move_look (
  id          uuid PRIMARY KEY,
  move_id     uuid NOT NULL REFERENCES platform.move (id),
  person_id   uuid NOT NULL REFERENCES people.person (id),
  position    int NOT NULL,
  why         text[] NOT NULL,
  state       text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'right', 'wrong')),
  note        text,
  actor       jsonb,
  looked_at   timestamptz,
  -- a fingerprint of what was on the screen, to tell whether it changed since
  seen        text,
  version     int NOT NULL DEFAULT 1,
  UNIQUE (move_id, person_id),
  CHECK (state <> 'wrong' OR (note IS NOT NULL AND note <> ''))
);

CREATE TABLE platform.move_proof (
  id          uuid PRIMARY KEY,
  move_id     uuid NOT NULL REFERENCES platform.move (id),
  month       date NOT NULL CHECK (extract(day FROM month) = 1),
  file_name   text NOT NULL,
  result      jsonb NOT NULL,
  causes      jsonb NOT NULL,
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX move_proof_month ON platform.move_proof (move_id, month, created_at DESC);

CREATE TABLE platform.move_staff (
  id          uuid PRIMARY KEY,
  move_id     uuid NOT NULL REFERENCES platform.move (id),
  name        text NOT NULL CHECK (name <> ''),
  email       text NOT NULL CHECK (email LIKE '%_@_%'),
  trained_at  timestamptz,
  trained_by  jsonb,
  ended_at    timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX move_staff_live ON platform.move_staff (move_id, lower(email)) WHERE ended_at IS NULL;

CREATE TABLE platform.move_pass (
  id          uuid PRIMARY KEY,
  move_id     uuid NOT NULL REFERENCES platform.move (id),
  gate        text NOT NULL CHECK (gate IN ('data', 'billing', 'payments', 'staff', 'back')),
  reason      text NOT NULL CHECK (length(reason) >= 10),
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  ended_at    timestamptz
);
CREATE UNIQUE INDEX move_pass_live ON platform.move_pass (move_id, gate) WHERE ended_at IS NULL;

CREATE TABLE platform.move_line (
  id         uuid PRIMARY KEY,
  move_id    uuid NOT NULL REFERENCES platform.move (id),
  rehearsal  boolean NOT NULL,
  -- empty for a line the club added
  key        text,
  title      text NOT NULL CHECK (title <> ''),
  detail     text NOT NULL DEFAULT '',
  day        date NOT NULL,
  starts_at  time NOT NULL,
  minutes    int NOT NULL CHECK (minutes BETWEEN 1 AND 1440),
  owner      text NOT NULL DEFAULT '',
  done_at    timestamptz,
  done_by    jsonb,
  ended_at   timestamptz,
  version    int NOT NULL DEFAULT 1
);
CREATE UNIQUE INDEX move_line_key ON platform.move_line (move_id, rehearsal, key) WHERE key IS NOT NULL AND ended_at IS NULL;

-- What changed in Harbor between a switch and going back, for bringing the current system up to date.
CREATE TABLE platform.move_change (
  id             uuid PRIMARY KEY,
  move_id        uuid NOT NULL REFERENCES platform.move (id),
  turn_id        uuid NOT NULL REFERENCES platform.move_turn (id),
  file           text NOT NULL,
  harbor_id      uuid NOT NULL,
  -- its key in the current system. Empty while it is only here
  source_key     text,
  kind           text NOT NULL CHECK (kind IN ('added', 'changed', 'removed')),
  person_id      uuid REFERENCES people.person (id),
  before         jsonb NOT NULL,
  after          jsonb NOT NULL,
  -- entered: a later export has it. harbor: that system has no place for it. theirs: its own value counts
  state          text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'entered', 'harbor', 'theirs')),
  actor          jsonb,
  settled_at     timestamptz,
  version        int NOT NULL DEFAULT 1,
  UNIQUE (turn_id, file, harbor_id)
);
CREATE INDEX move_change_live ON platform.move_change (move_id, file) WHERE state <> 'entered';

-- How a membership stood here, with every change made in Harbor, when it was given back.
CREATE TABLE platform.move_membership (
  turn_id        uuid NOT NULL REFERENCES platform.move_turn (id),
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  start          jsonb NOT NULL,
  changes        jsonb NOT NULL,
  prices         jsonb NOT NULL,
  brought        jsonb NOT NULL,
  at             timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (turn_id, membership_id)
);
CREATE TRIGGER move_membership_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON platform.move_membership
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- Harbor's own changes to a membership outrank every file. Once another system runs it again its
-- files have to count, so those changes are put away with the turn. Only the function below takes
-- them out: the program itself may not delete them.
DROP TRIGGER membership_change_is_history ON memberships.membership_change;
CREATE TRIGGER membership_change_is_history BEFORE UPDATE ON memberships.membership_change
  FOR EACH ROW EXECUTE FUNCTION memberships.change_is_history();
CREATE TRIGGER membership_change_stays BEFORE DELETE ON memberships.membership_change
  FOR EACH ROW WHEN (current_setting('harbor.gives_back', true) IS DISTINCT FROM 'on') EXECUTE FUNCTION memberships.change_is_history();
DROP TRIGGER membership_start_only_added_to ON memberships.membership_start;
CREATE TRIGGER membership_start_only_added_to BEFORE UPDATE OR TRUNCATE ON memberships.membership_start
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE TRIGGER membership_start_stays BEFORE DELETE ON memberships.membership_start
  FOR EACH STATEMENT WHEN (current_setting('harbor.gives_back', true) IS DISTINCT FROM 'on') EXECUTE FUNCTION platform.only_added_to();

-- When it was last given back to another system. Its rows follow that system from then on, so they no
-- longer say what the days cost, or who paid for them, that Harbor had billed until then.
ALTER TABLE memberships.membership ADD COLUMN given_back_at timestamptz;

-- The days Harbor billed and may still correct. What was billed before a membership was given back stays
-- as it is, with whoever was billed for it, also when Harbor runs it again.
CREATE VIEW billing.days_to_settle AS
  SELECT d.* FROM billing.billed_days d JOIN memberships.membership m ON m.id = d.membership_id
  WHERE d.billed_by = 'harbor' AND (m.given_back_at IS NULL OR d.created_at > m.given_back_at);

-- What is left reads as if it had just been moved in, at the price it has now. One that was called off
-- stays called off.
CREATE FUNCTION memberships.give_back(turn uuid, ids uuid[]) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE changed uuid[] := ARRAY(SELECT s.membership_id FROM memberships.membership_start s WHERE s.membership_id = ANY(ids));
BEGIN
  INSERT INTO platform.move_membership (turn_id, membership_id, start, changes, prices, brought)
  SELECT turn, s.membership_id, to_jsonb(s),
    coalesce((SELECT jsonb_agg(to_jsonb(c) ORDER BY c.number) FROM memberships.membership_change c WHERE c.membership_id = s.membership_id), '[]'),
    coalesce((SELECT jsonb_agg(to_jsonb(l) ORDER BY l.starts_on) FROM memberships.membership_price_line l WHERE l.membership_id = s.membership_id), '[]'),
    coalesce((SELECT jsonb_agg(to_jsonb(b) ORDER BY b.starts_on) FROM memberships.brought_price b WHERE b.membership_id = s.membership_id), '[]')
  FROM memberships.membership_start s WHERE s.membership_id = ANY(changed);
  PERFORM set_config('harbor.gives_back', 'on', true);
  DELETE FROM memberships.membership_change WHERE membership_id = ANY(changed);
  DELETE FROM memberships.membership_start WHERE membership_id = ANY(changed);
  PERFORM set_config('harbor.gives_back', 'off', true);
  DELETE FROM memberships.membership_addon WHERE membership_id = ANY(changed);
  DELETE FROM memberships.membership_share WHERE membership_id = ANY(changed);
  -- These are in the price it has now. One that begins later still has to.
  DELETE FROM memberships.brought_price b USING memberships.membership m, platform.club c
    WHERE m.id = b.membership_id AND c.id = m.club_id AND m.id = ANY(changed) AND b.ends_on IS NULL AND b.starts_on <= (now() AT TIME ZONE c.time_zone)::date;
  DELETE FROM memberships.membership_price_line l WHERE l.membership_id = ANY(changed) AND l.id <>
    (SELECT x.id FROM memberships.membership_price_line x WHERE x.membership_id = l.membership_id ORDER BY x.for_a_while, x.starts_on DESC LIMIT 1);
  UPDATE memberships.membership_price_line l SET reason = 'imported', note = NULL, approved_by = NULL, for_a_while = false, starts_on = m.starts_on, ends_on = NULL
    FROM memberships.membership m WHERE m.id = l.membership_id AND m.id = ANY(changed);
  UPDATE memberships.membership m SET given_back_at = clock_timestamp(), next_on = CASE WHEN m.id = ANY(changed) THEN NULL ELSE m.next_on END,
    version = m.version + 1, updated_at = now() WHERE m.id = ANY(ids);
END $$;

CREATE TABLE platform.move_day (
  move_id  uuid NOT NULL REFERENCES platform.move (id),
  day      date NOT NULL,
  note     text NOT NULL DEFAULT '',
  actor    jsonb NOT NULL,
  at       timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (move_id, day)
);

-- Exports that arrive again and again.
CREATE TABLE platform.feed (
  id              uuid PRIMARY KEY,
  source          text NOT NULL UNIQUE CHECK (source ~ '^[a-z0-9-]{1,60}$' AND source <> 'harbor'),
  every_minutes   int NOT NULL DEFAULT 1440 CHECK (every_minutes BETWEEN 5 AND 10080),
  -- a row deleted there can be seen only by comparing everything
  full_every_days int NOT NULL DEFAULT 1 CHECK (full_every_days BETWEEN 1 AND 31),
  shrink_percent  int NOT NULL DEFAULT 20 CHECK (shrink_percent BETWEEN 1 AND 99),
  -- who to bring, when it is not everyone
  chosen          jsonb,
  stopped_at      timestamptz,
  told_late_at    timestamptz,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE platform.import_batch
  ADD COLUMN feed_id uuid REFERENCES platform.feed (id),
  -- everything there is, or only what changed since the delivery before
  ADD COLUMN whole boolean NOT NULL DEFAULT true,
  -- when the export was made, which can be long before it came
  ADD COLUMN taken_at timestamptz,
  -- why a delivery waits for a person instead of being loaded
  ADD COLUMN held_why text[] NOT NULL DEFAULT '{}',
  ADD COLUMN chosen jsonb,
  -- the last import before this move switches. It may write what the freeze holds back
  ADD COLUMN last_for uuid REFERENCES platform.move (id);

-- Somebody said that nobody was ever billed for a membership that began long ago. With another first day it is
-- another question.
CREATE TABLE platform.never_billed (
  id          uuid PRIMARY KEY,
  source      text NOT NULL,
  -- its number in the other system
  source_key  text NOT NULL,
  starts_on   date NOT NULL,
  batch_id    uuid NOT NULL REFERENCES platform.import_batch (id),
  -- as they signed it
  name        text NOT NULL CHECK (trim(name) <> ''),
  actor       jsonb NOT NULL,
  said_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (source, source_key, starts_on)
);
-- What the last check found to ask about.
ALTER TABLE platform.import_batch ADD COLUMN never_billed jsonb;
CREATE INDEX import_batch_source ON platform.import_batch (source, created_at DESC) WHERE source IS NOT NULL;

-- When a complete export no longer had it. The record itself stays.
ALTER TABLE platform.import_record ADD COLUMN gone_at timestamptz;
CREATE INDEX import_record_gone ON platform.import_record (source, file) WHERE gone_at IS NOT NULL;

-- Who pays for each membership by the last complete import of a system, in that system's own numbers. Files do not
-- change who pays at a club that Harbor runs, so this is held against Harbor before anybody is charged.
CREATE TABLE platform.payers_told (
  source          text NOT NULL,
  membership_key  text NOT NULL,
  -- null when the file does not say it clearly
  told            jsonb,
  PRIMARY KEY (source, membership_key)
);

-- A change that arrived for something Harbor runs. It is shown and not applied.
CREATE TABLE platform.incoming_change (
  id           uuid PRIMARY KEY,
  source       text NOT NULL,
  file         text NOT NULL,
  source_key   text NOT NULL,
  club_id      uuid REFERENCES platform.club (id),
  person_id    uuid REFERENCES people.person (id),
  values       jsonb NOT NULL,
  fingerprint  text NOT NULL,
  batch_id     uuid NOT NULL REFERENCES platform.import_batch (id),
  first_at     timestamptz NOT NULL DEFAULT now(),
  -- somebody read it and did what was needed here
  settled_at   timestamptz,
  settled_by   jsonb,
  UNIQUE (source, file, source_key, fingerprint)
);
CREATE INDEX incoming_change_open ON platform.incoming_change (club_id, first_at DESC) WHERE settled_at IS NULL;

CREATE FUNCTION platform.club_people(club uuid) RETURNS TABLE (person_id uuid) LANGUAGE sql STABLE AS $$
  SELECT id FROM people.person WHERE home_club_id = club
  UNION SELECT a.person_id FROM billing.account a WHERE a.club_id = club AND a.person_id IS NOT NULL
  UNION SELECT p.person_id FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id WHERE m.club_id = club
$$;

-- Who runs this for a club, and for one person or type of class when given: there, here, or nothing.
CREATE FUNCTION platform.runner(club uuid, what text, person uuid DEFAULT NULL, activity uuid DEFAULT NULL) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT coalesce(
    (SELECT 'here' FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND since IS NOT NULL AND what <> 'classes'),
    (SELECT runner FROM platform.run_by WHERE club_id = club AND area = what AND activity_id = activity),
    (SELECT runner FROM platform.run_by WHERE club_id = club AND area = what AND activity_id IS NULL))
$$;

-- The same for what belongs to a person and to no club. The home club decides, and without one any club
-- of theirs that is still run there.
CREATE FUNCTION platform.person_runner(person uuid, what text) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT coalesce(
    (SELECT platform.runner(p.home_club_id, what, person) FROM people.person p WHERE p.id = person AND p.home_club_id IS NOT NULL),
    (SELECT max(platform.runner(c.club_id, what, person)) FROM people.person p
       CROSS JOIN LATERAL (SELECT club_id FROM billing.account WHERE person_id = person UNION SELECT club_id FROM platform.person_here WHERE person_id = person AND ended_at IS NULL) c
     WHERE p.id = person AND p.home_club_id IS NULL))
$$;

-- Whether this payer may be charged by Harbor at this club.
CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT CASE
    WHEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND since IS NOT NULL)
      THEN EXISTS (SELECT 1 FROM platform.person_here WHERE person_id = person AND club_id = club AND ended_at IS NULL AND charge_from <= now())
    ELSE coalesce((SELECT runner = 'here' AND charge_from IS NOT NULL AND charge_from <= now() FROM platform.run_by WHERE club_id = club AND area = 'payments'), true)
  END
$$;

-- The same for a fee, which goes by the moment it happened and not by the day as dues do. The current system may
-- already have taken a fee from the morning of the day Harbor began, so a person decides about that one.
CREATE OR REPLACE FUNCTION platform.may_charge_for(club uuid, person uuid, happened_at timestamptz) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT platform.may_charge(club, person) AND coalesce(happened_at >= coalesce(
      (SELECT h.charge_from FROM platform.person_here h WHERE h.person_id = person AND h.club_id = club AND h.ended_at IS NULL AND h.since IS NOT NULL),
      (SELECT r.charge_from FROM platform.run_by r WHERE r.club_id = club AND r.area = 'payments')), true)
$$;

-- Why Harbor bills nobody for something that happened at a moment, or NULL when it does. A person decides what becomes of it.
-- before_harbor: Harbor did not charge this payer yet. went_back: it did, and the payer went back since.
-- theirs: the current system ran it then and charges now.
CREATE OR REPLACE FUNCTION platform.why_not_charged(club uuid, person uuid, happened_at timestamptz) RETURNS text LANGUAGE sql STABLE AS $$
  WITH ours AS (
    SELECT t.switched_at, t.returned_at, t.confirmed_at <= happened_at AS charged
    FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id
    WHERE m.club_id = club AND NOT t.rehearsal AND t.switched_at IS NOT NULL AND (t.returned_at IS NULL OR happened_at <= t.returned_at)
      AND (t.what = 'club' OR EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = t.id AND h.person_id = person AND h.club_id = club)))
  SELECT CASE
    WHEN platform.may_charge_for(club, person, happened_at) THEN NULL
    WHEN EXISTS (SELECT 1 FROM ours WHERE charged AND returned_at IS NOT NULL) THEN 'went_back'
    WHEN platform.may_charge(club, person) OR EXISTS (SELECT 1 FROM ours WHERE switched_at <= happened_at) THEN 'before_harbor'
    ELSE 'theirs'
  END
$$;

-- Everyone who pays for a membership of a club: its own payer, whoever else pays a part of the bill, and a
-- company by its agreement, which has no account before its first bill. The own payer pays the rest, and has no days.
CREATE FUNCTION platform.who_pays(club uuid) RETURNS TABLE (membership_id uuid, payer uuid, account_id uuid, person_id uuid, company_id uuid, name text, sorted_by text,
  own boolean, company_share boolean, rest boolean, share_ppm int, fixed_minor bigint, made_at timestamptz, split_id uuid, collect text, starts_on date, ends_on date) LANGUAGE sql STABLE AS $$
  SELECT x.membership_id, coalesce(p.id, co.id, x.account_id), x.account_id, p.id, co.id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name'),
    lower(coalesce(p.last_name || ' ' || p.first_name, co.name)), x.own, x.company_share, x.rest, x.share_ppm, x.fixed_minor, x.made_at, x.split_id, x.collect, x.starts_on, x.ends_on
  FROM (
    SELECT m.id AS membership_id, a.id AS account_id, a.person_id, a.company_id, true AS own, false AS company_share, true AS rest, NULL::int AS share_ppm, NULL::bigint AS fixed_minor,
        NULL::timestamptz AS made_at, NULL::uuid AS split_id, a.collect, NULL::date AS starts_on, NULL::date AS ends_on
      FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.club_id = $1
    UNION ALL
    SELECT m.id, a.id, a.person_id, a.company_id, false, false, false, s.share_ppm, s.amount_minor, s.created_at, s.id, a.collect, s.starts_on, s.ends_on
      FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account a ON a.id = s.account_id WHERE m.club_id = $1
    UNION ALL
    SELECT m.id, a.id, NULL, s.company_id, false, true, false, s.basis_points * 100, NULL, NULL, NULL, coalesce(a.collect, 'invoice'), s.starts_on, s.ends_on
      FROM memberships.membership_share s JOIN memberships.membership m ON m.id = s.membership_id JOIN billing.account o ON o.id = m.account_id
      LEFT JOIN billing.account a ON a.company_id = s.company_id AND a.club_id = m.club_id AND a.currency = o.currency WHERE m.club_id = $1
  ) x LEFT JOIN people.person p ON p.id = x.person_id LEFT JOIN people.company co ON co.id = x.company_id
$$;

-- Every account that pays, or ever paid, a part of what these people have at a club, whoever it belongs to:
-- their own, a parent's, a company's.
CREATE FUNCTION platform.pays_for(club uuid, people uuid[]) RETURNS TABLE (account_id uuid) LANGUAGE sql STABLE AS $$
  WITH theirs AS MATERIALIZED (
    SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
    WHERE m.club_id = $1 AND (a.person_id = ANY($2) OR EXISTS (SELECT 1 FROM memberships.membership_person p WHERE p.membership_id = m.id AND p.person_id = ANY($2))))
  SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND a.person_id = ANY($2)
  UNION SELECT w.account_id FROM platform.who_pays($1) w WHERE w.account_id IS NOT NULL AND w.membership_id IN (SELECT id FROM theirs)
  UNION SELECT i.account_id FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
    WHERE i.club_id = $1 AND (l.membership_id IN (SELECT id FROM theirs) OR l.person_id = ANY($2))
  UNION SELECT x.account_id FROM platform.move_part x WHERE x.membership_id IN (SELECT id FROM theirs)
$$;

-- An import says so in its own transaction. Everything else is a person or a program at work in Harbor.
CREATE FUNCTION platform.guard(runner text, what text) RETURNS void LANGUAGE plpgsql STABLE AS $$
DECLARE follows boolean := coalesce(current_setting('harbor.follows', true), '') = 'on';
BEGIN
  IF runner = 'there' AND NOT follows THEN
    RAISE EXCEPTION 'the current system still runs %', what USING ERRCODE = 'HB012', DETAIL = what;
  ELSIF runner = 'here' AND follows THEN
    RAISE EXCEPTION 'Harbor runs % now', what USING ERRCODE = 'HB013', DETAIL = what;
  END IF;
END $$;

-- Who runs what stands still while something is written. Whoever changes it waits for writes that are
-- under way, so none of them can end after the list of changes was made.
CREATE FUNCTION platform.steady() RETURNS void LANGUAGE sql AS $$
  SELECT pg_advisory_xact_lock_shared(hashtextextended('platform.run_by', 0))
$$;
CREATE FUNCTION platform.changing_hands() RETURNS void LANGUAGE sql AS $$
  SELECT pg_advisory_xact_lock(hashtextextended('platform.run_by', 0))
$$;

CREATE FUNCTION platform.guard_person() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r jsonb := to_jsonb(NEW); person uuid;
BEGIN
  PERFORM platform.steady();
  IF TG_TABLE_NAME = 'person' THEN
    IF TG_OP = 'INSERT' THEN
      -- A new person harms nobody, and rows of another club may need them.
      IF coalesce(current_setting('harbor.follows', true), '') <> 'on' THEN
        PERFORM platform.guard(platform.runner((r ->> 'home_club_id')::uuid, 'people'), 'people');
      END IF;
      RETURN NEW;
    END IF;
    person := (r ->> 'id')::uuid;
  ELSE
    person := (r ->> coalesce(TG_ARGV[1], 'person_id'))::uuid;
  END IF;
  PERFORM platform.guard(platform.person_runner(person, TG_ARGV[0]), TG_ARGV[0]);
  RETURN NEW;
END $$;

CREATE FUNCTION platform.guard_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM platform.steady();
  PERFORM platform.guard(platform.runner(a.club_id, TG_ARGV[0], a.person_id), TG_ARGV[0]) FROM billing.account a WHERE a.id = NEW.account_id;
  RETURN NEW;
END $$;

CREATE FUNCTION platform.guard_membership() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r record;
BEGIN
  IF TG_OP = 'DELETE' THEN r := OLD; ELSE r := NEW; END IF;
  PERFORM platform.steady();
  PERFORM platform.guard(platform.runner(m.club_id, 'memberships', a.person_id), 'memberships')
    FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE m.id = r.membership_id;
  RETURN r;
END $$;

-- Ways to pay are looked up and stored here before Harbor charges anybody with them, so staff may
-- always work on them. Only an import has to stop once Harbor runs the club's payments, and it always
-- did where no other system is named. The first import of such a club names the clubs it may still fill.
CREATE FUNCTION platform.guard_method() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE a record; filling uuid[];
BEGIN
  PERFORM platform.steady();
  IF coalesce(current_setting('harbor.follows', true), '') = 'on' THEN
    filling := coalesce(nullif(current_setting('harbor.first_ways', true), ''), '{}')::uuid[];
    -- the payer it is taken from has a say as well
    FOR a IN SELECT club_id, person_id FROM billing.account WHERE id = NEW.account_id OR (TG_OP = 'UPDATE' AND id = OLD.account_id) LOOP
      PERFORM platform.guard(coalesce(platform.runner(a.club_id, 'payments', a.person_id), CASE WHEN a.club_id = ANY(filling) THEN 'there' ELSE 'here' END), 'payments');
    END LOOP;
  END IF;
  RETURN NEW;
END $$;

-- Clubs that were always run by Harbor and have no way to pay yet but those that this import brought itself.
CREATE FUNCTION platform.first_ways(batch uuid) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT coalesce(array_agg(c.id), '{}') FROM platform.club c
  WHERE NOT EXISTS (SELECT 1 FROM platform.run_by r WHERE r.club_id = c.id AND r.area = 'payments' AND r.activity_id IS NULL)
    AND NOT EXISTS (SELECT 1 FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = c.id
      AND NOT EXISTS (SELECT 1 FROM platform.import_record i WHERE i.target_id = m.id AND i.file = 'payment_methods' AND i.batch_id = batch))
$$;

-- How a bill is shared may be set up under either system, but not while one hands over to the other.
CREATE FUNCTION platform.guard_split() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM platform.steady();
  RETURN NEW;
END $$;
CREATE TRIGGER steady BEFORE INSERT OR UPDATE ON billing.split FOR EACH ROW EXECUTE FUNCTION platform.guard_split();

CREATE TRIGGER person_run_by BEFORE INSERT OR UPDATE ON people.person FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people');
CREATE TRIGGER person_contact_run_by BEFORE INSERT OR UPDATE ON people.person_contact FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people');
CREATE TRIGGER person_note_run_by BEFORE INSERT OR UPDATE ON people.person_note FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people');
CREATE TRIGGER household_run_by BEFORE INSERT OR UPDATE ON people.household FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people', 'primary_person_id');
CREATE TRIGGER household_member_run_by BEFORE INSERT OR UPDATE ON people.household_member FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people');
CREATE TRIGGER relationship_run_by BEFORE INSERT OR UPDATE ON people.relationship FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people', 'to_person_id');
CREATE TRIGGER membership_run_by BEFORE INSERT OR UPDATE ON memberships.membership FOR EACH ROW EXECUTE FUNCTION platform.guard_account('memberships');
CREATE TRIGGER payment_method_run_by BEFORE INSERT OR UPDATE ON billing.payment_method FOR EACH ROW EXECUTE FUNCTION platform.guard_method();
CREATE TRIGGER opening_balance_run_by BEFORE INSERT OR UPDATE ON billing.opening_balance FOR EACH ROW EXECUTE FUNCTION platform.guard_account('payments');

-- Whatever bills a period or charges a stored way to pay goes through these two tables. A credit note, a
-- sale at the desk, and cash or a check in the hand charge nobody twice, so staff can always take those.
CREATE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND r ->> 'how' NOT IN ('card', 'bank') THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
  SELECT person_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF NOT platform.may_charge(NEW.club_id, payer) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

-- A class, its times and its places belong to whoever runs that type of class at that club.
CREATE FUNCTION platform.guard_classes() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r jsonb := to_jsonb(NEW); own text[] := ARRAY['penalty', 'fee_minor', 'reason', 'version', 'updated_at'];
BEGIN
  -- Letting go of a fee is about what Harbor would bill, whoever runs the class today.
  IF TG_TABLE_NAME = 'booking' AND TG_OP = 'UPDATE' AND r ->> 'penalty' IS DISTINCT FROM 'fee' AND r - own = to_jsonb(OLD) - own
    AND coalesce(current_setting('harbor.follows', true), '') <> 'on' THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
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

-- Puts the guards on the tables that are there. Safe to call again when more of them exist.
CREATE FUNCTION platform.place_guards() RETURNS void LANGUAGE plpgsql AS $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['billing.invoice', 'billing.payment'] LOOP
    IF to_regclass(t) IS NOT NULL THEN
      EXECUTE format('CREATE OR REPLACE TRIGGER may_charge BEFORE INSERT ON %s FOR EACH ROW EXECUTE FUNCTION platform.guard_charge()', t);
    END IF;
  END LOOP;
  -- What a member pays, who else pays, who is covered and when.
  FOREACH t IN ARRAY ARRAY['membership_person', 'membership_freeze', 'membership_price_line', 'membership_change', 'membership_addon', 'membership_share', 'price_change'] LOOP
    IF to_regclass('memberships.' || t) IS NOT NULL THEN
      EXECUTE format('CREATE OR REPLACE TRIGGER run_by BEFORE INSERT OR UPDATE OR DELETE ON memberships.%I FOR EACH ROW EXECUTE FUNCTION platform.guard_membership()', t);
    END IF;
  END LOOP;
  FOREACH t IN ARRAY ARRAY['pattern', 'pattern_staff', 'pattern_gap', 'session', 'session_staff', 'booking'] LOOP
    IF to_regclass('bookings.' || t) IS NOT NULL THEN
      EXECUTE format('CREATE OR REPLACE TRIGGER run_by BEFORE INSERT OR UPDATE ON bookings.%I FOR EACH ROW EXECUTE FUNCTION platform.guard_classes()', t);
    END IF;
  END LOOP;
END $$;
SELECT platform.place_guards();
