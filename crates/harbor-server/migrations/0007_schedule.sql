-- The schedule, bookings and programs.
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE SCHEMA bookings;

-- ------------------------------------------------------------ what is offered

CREATE TABLE bookings.activity_group (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX activity_group_name ON bookings.activity_group (lower(name));

-- What a person books: a place among others, or an instructor's time.
CREATE TABLE bookings.activity_kind (
  code   text PRIMARY KEY,
  name   text NOT NULL,
  books  text NOT NULL CHECK (books IN ('place', 'time'))
);
INSERT INTO bookings.activity_kind VALUES
  ('class', 'Class', 'place'), ('course', 'Course', 'place'), ('camp', 'Camp', 'place'), ('league', 'League', 'place'),
  ('open_time', 'Open time', 'place'), ('appointment', 'Appointment', 'time');

CREATE TABLE bookings.qualification_kind (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX qualification_kind_name ON bookings.qualification_kind (lower(name));

-- When booking opens and closes, and what a late cancel or a no show costs.
CREATE TABLE bookings.booking_rule (
  id                      uuid PRIMARY KEY,
  name                    text NOT NULL CHECK (name <> ''),
  who                     text NOT NULL DEFAULT 'members' CHECK (who IN ('members', 'everyone', 'staff')),
  opens_days              int NOT NULL DEFAULT 14 CHECK (opens_days BETWEEN 0 AND 730),
  closes_minutes          int NOT NULL DEFAULT 0 CHECK (closes_minutes >= 0),
  cancel_minutes          int NOT NULL DEFAULT 720 CHECK (cancel_minutes >= 0),
  waitlist_cutoff_minutes int NOT NULL DEFAULT 60 CHECK (waitlist_cutoff_minutes >= 0),
  late_cancel             text NOT NULL DEFAULT 'lose_session' CHECK (late_cancel IN ('none', 'lose_session', 'fee')),
  no_show                 text NOT NULL DEFAULT 'lose_session' CHECK (no_show IN ('none', 'lose_session', 'fee')),
  fee_minor               bigint CHECK (fee_minor > 0),
  is_default              boolean NOT NULL DEFAULT false,
  version                 int NOT NULL DEFAULT 1,
  created_at              timestamptz NOT NULL DEFAULT now(),
  updated_at              timestamptz NOT NULL DEFAULT now(),
  CHECK ('fee' NOT IN (late_cancel, no_show) OR fee_minor IS NOT NULL)
);
CREATE UNIQUE INDEX booking_rule_default ON bookings.booking_rule (is_default) WHERE is_default;
INSERT INTO bookings.booking_rule (id, name, is_default) VALUES ('01900000-0000-7000-8000-000000000001', 'Usual', true);

-- Something a plan or a pack can include.
CREATE TABLE bookings.entitlement (
  code        text PRIMARY KEY CHECK (code <> ''),
  name        text NOT NULL,
  -- every plan includes it. Otherwise only the plans listed below do
  every_plan  boolean NOT NULL DEFAULT true
);
INSERT INTO bookings.entitlement VALUES ('classes', 'Classes', true), ('coaching', 'Coaching sessions', false);
CREATE TABLE bookings.plan_entitlement (
  plan_id      uuid NOT NULL REFERENCES catalog.plan (id),
  entitlement  text NOT NULL REFERENCES bookings.entitlement (code),
  PRIMARY KEY (plan_id, entitlement)
);

CREATE TABLE bookings.pack (
  id           uuid PRIMARY KEY,
  person_id    uuid NOT NULL REFERENCES people.person (id),
  entitlement  text NOT NULL REFERENCES bookings.entitlement (code),
  name         text NOT NULL,
  sessions     int NOT NULL CHECK (sessions > 0),
  used         int NOT NULL DEFAULT 0,
  expires_on   date,
  created_at   timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pack_not_overdrawn CHECK (used BETWEEN 0 AND sessions)
);
CREATE INDEX pack_person ON bookings.pack (person_id);

CREATE TABLE bookings.booking_block (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  reason      text NOT NULL CHECK (reason <> ''),
  starts_on   date NOT NULL DEFAULT current_date,
  ends_on     date,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX booking_block_person ON bookings.booking_block (person_id);

CREATE TABLE bookings.document_on_file (
  id           uuid PRIMARY KEY,
  person_id    uuid NOT NULL REFERENCES people.person (id),
  name         text NOT NULL,
  received_on  date NOT NULL,
  expires_on   date,
  created_at   timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX document_on_file_person ON bookings.document_on_file (person_id);

CREATE TABLE bookings.activity (
  id                   uuid PRIMARY KEY,
  group_id             uuid NOT NULL REFERENCES bookings.activity_group (id),
  kind                 text NOT NULL REFERENCES bookings.activity_kind (code),
  -- empty when it is offered at every club
  club_id              uuid REFERENCES platform.club (id),
  name                 text NOT NULL CHECK (name <> ''),
  description          text,
  min_age              int CHECK (min_age >= 0),
  max_age              int CHECK (max_age >= 0),
  minutes              int NOT NULL CHECK (minutes BETWEEN 5 AND 1440),
  capacity             int NOT NULL CHECK (capacity > 0),
  waitlist_size        int NOT NULL DEFAULT 0 CHECK (waitlist_size >= 0),
  -- kept free in the room afterwards
  turnover_minutes     int NOT NULL DEFAULT 0 CHECK (turnover_minutes BETWEEN 0 AND 240),
  rule_id              uuid NOT NULL REFERENCES bookings.booking_rule (id),
  qualification_id     uuid REFERENCES bookings.qualification_kind (id),
  qualification_level  int NOT NULL DEFAULT 1 CHECK (qualification_level BETWEEN 1 AND 9),
  entitlement          text REFERENCES bookings.entitlement (code),
  document_needed      text,
  picks_spot           boolean NOT NULL DEFAULT false,
  state                text NOT NULL DEFAULT 'offered' CHECK (state IN ('offered', 'retired')),
  version              int NOT NULL DEFAULT 1,
  created_at           timestamptz NOT NULL DEFAULT now(),
  updated_at           timestamptz NOT NULL DEFAULT now(),
  CHECK (max_age >= min_age)
);

-- Only what one club does differently. An empty column means the same as everywhere.
CREATE TABLE bookings.activity_club (
  activity_id       uuid NOT NULL REFERENCES bookings.activity (id),
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  offered           boolean NOT NULL DEFAULT true,
  minutes           int CHECK (minutes BETWEEN 5 AND 1440),
  capacity          int CHECK (capacity > 0),
  waitlist_size     int CHECK (waitlist_size >= 0),
  turnover_minutes  int CHECK (turnover_minutes BETWEEN 0 AND 240),
  min_age           int CHECK (min_age >= 0),
  max_age           int CHECK (max_age >= 0),
  rule_id           uuid REFERENCES bookings.booking_rule (id),
  version           int NOT NULL DEFAULT 1,
  updated_at        timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (activity_id, club_id)
);

-- What an activity is at one club, with that club's differences applied.
CREATE VIEW bookings.activity_at AS
  SELECT a.id, c.id AS club_id, a.group_id, a.kind, a.name, k.books, a.qualification_id, a.qualification_level, a.entitlement, a.document_needed, a.picks_spot,
    coalesce(d.minutes, a.minutes) AS minutes, coalesce(d.capacity, a.capacity) AS capacity, coalesce(d.waitlist_size, a.waitlist_size) AS waitlist_size,
    coalesce(d.turnover_minutes, a.turnover_minutes) AS turnover_minutes, coalesce(d.min_age, a.min_age) AS min_age, coalesce(d.max_age, a.max_age) AS max_age,
    coalesce(d.rule_id, a.rule_id) AS rule_id,
    a.state = 'offered' AND coalesce(d.offered, true) AND (a.club_id IS NULL OR a.club_id = c.id) AS offered
  FROM bookings.activity a CROSS JOIN platform.club c JOIN bookings.activity_kind k ON k.code = a.kind
  LEFT JOIN bookings.activity_club d ON d.activity_id = a.id AND d.club_id = c.id;

CREATE TABLE bookings.space_kind (code text PRIMARY KEY, name text NOT NULL);
INSERT INTO bookings.space_kind VALUES
  ('room', 'Room'), ('studio', 'Studio'), ('court', 'Court'), ('rink', 'Rink'), ('pool', 'Pool'), ('field', 'Field');

CREATE TABLE bookings.space (
  id          uuid PRIMARY KEY,
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  kind        text NOT NULL REFERENCES bookings.space_kind (code),
  name        text NOT NULL CHECK (name <> ''),
  holds       int CHECK (holds > 0),
  state       text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'closed')),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX space_name ON bookings.space (club_id, lower(name));

-- A seat, a bike or a mat, where it stands in the room.
CREATE TABLE bookings.spot (
  id        uuid PRIMARY KEY,
  space_id  uuid NOT NULL REFERENCES bookings.space (id),
  label     text NOT NULL CHECK (label <> ''),
  row_no    int NOT NULL CHECK (row_no BETWEEN 1 AND 40),
  col_no    int NOT NULL CHECK (col_no BETWEEN 1 AND 40),
  open      boolean NOT NULL DEFAULT true,
  UNIQUE (space_id, label)
);

-- ---------------------------------------------------------------- instructors

CREATE TABLE bookings.instructor (
  id             uuid PRIMARY KEY,
  name           text NOT NULL CHECK (name <> ''),
  bio            text,
  photo_key      text,
  staff_user_id  uuid UNIQUE REFERENCES platform.staff_user (id),
  state          text NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'left')),
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE bookings.instructor_club (
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  live           boolean NOT NULL DEFAULT true,
  PRIMARY KEY (instructor_id, club_id)
);

CREATE TABLE bookings.instructor_qualification (
  id                uuid PRIMARY KEY,
  instructor_id     uuid NOT NULL REFERENCES bookings.instructor (id),
  qualification_id  uuid NOT NULL REFERENCES bookings.qualification_kind (id),
  level             int NOT NULL DEFAULT 1 CHECK (level BETWEEN 1 AND 9),
  -- empty when it counts at every club
  club_id           uuid REFERENCES platform.club (id),
  issued_on         date,
  expires_on        date,
  warned_at         timestamptz,
  ended_at          timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now(),
  CHECK (expires_on >= issued_on)
);
CREATE INDEX instructor_qualification_instructor ON bookings.instructor_qualification (instructor_id) WHERE ended_at IS NULL;

-- When people may book their time, on the club's own clock.
CREATE TABLE bookings.instructor_hours (
  id             uuid PRIMARY KEY,
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  weekday        int NOT NULL CHECK (weekday BETWEEN 1 AND 7),
  from_time      time NOT NULL,
  to_time        time NOT NULL,
  ended_at       timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (to_time > from_time)
);
CREATE INDEX instructor_hours_instructor ON bookings.instructor_hours (instructor_id) WHERE ended_at IS NULL;

CREATE TABLE bookings.instructor_away (
  id             uuid PRIMARY KEY,
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  starts_at      timestamptz NOT NULL,
  ends_at        timestamptz NOT NULL,
  reason         text,
  ended_at       timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_at > starts_at)
);

CREATE TABLE bookings.pay_rate (
  id             uuid PRIMARY KEY,
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  -- empty for everything they teach
  activity_id    uuid REFERENCES bookings.activity (id),
  basis          text NOT NULL CHECK (basis IN ('session', 'hour')),
  amount_minor   bigint NOT NULL CHECK (amount_minor >= 0),
  currency       char(3) NOT NULL,
  starts_on      date NOT NULL,
  created_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE NULLS NOT DISTINCT (instructor_id, activity_id, starts_on)
);

-- ------------------------------------------------------------------- programs

CREATE TABLE bookings.season_kind (code text PRIMARY KEY, name text NOT NULL);
INSERT INTO bookings.season_kind VALUES ('term', 'Term'), ('camp', 'Camp'), ('league', 'League'), ('year', 'Year');

CREATE TABLE bookings.season (
  id                 uuid PRIMARY KEY,
  club_id            uuid NOT NULL REFERENCES platform.club (id),
  kind               text NOT NULL REFERENCES bookings.season_kind (code),
  name               text NOT NULL CHECK (name <> ''),
  starts_on          date NOT NULL,
  ends_on            date NOT NULL,
  -- the season before, whose people may sign up first
  follows_id         uuid REFERENCES bookings.season (id),
  returning_opens_at timestamptz,
  members_open_at    timestamptz,
  everyone_opens_at  timestamptz,
  state              text NOT NULL DEFAULT 'planned' CHECK (state IN ('planned', 'published', 'closed')),
  version            int NOT NULL DEFAULT 1,
  created_at         timestamptz NOT NULL DEFAULT now(),
  updated_at         timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on),
  CHECK (members_open_at >= returning_opens_at),
  CHECK (everyone_opens_at >= members_open_at),
  CHECK (follows_id <> id)
);

CREATE TABLE bookings.level (
  id        uuid PRIMARY KEY,
  group_id  uuid NOT NULL REFERENCES bookings.activity_group (id),
  name      text NOT NULL CHECK (name <> ''),
  rank      int NOT NULL,
  UNIQUE (group_id, rank)
);

CREATE TABLE bookings.offering (
  id               uuid PRIMARY KEY,
  season_id        uuid NOT NULL REFERENCES bookings.season (id),
  activity_id      uuid NOT NULL REFERENCES bookings.activity (id),
  name             text NOT NULL CHECK (name <> ''),
  description      text,
  level_taught_id  uuid REFERENCES bookings.level (id),
  level_needed_id  uuid REFERENCES bookings.level (id),
  min_age          int CHECK (min_age >= 0),
  max_age          int CHECK (max_age >= 0),
  capacity         int NOT NULL CHECK (capacity > 0),
  waitlist_size    int NOT NULL DEFAULT 0 CHECK (waitlist_size >= 0),
  -- fixed starts with everyone together, rolling can be joined at any time
  timing           text NOT NULL DEFAULT 'fixed' CHECK (timing IN ('fixed', 'rolling')),
  -- set for a league: how many may play for one team
  team_size        int CHECK (team_size > 0),
  win_points       int NOT NULL DEFAULT 3 CHECK (win_points >= 0),
  draw_points      int NOT NULL DEFAULT 1 CHECK (draw_points >= 0),
  state            text NOT NULL DEFAULT 'planned' CHECK (state IN ('planned', 'published', 'cancelled')),
  taken            int NOT NULL DEFAULT 0,
  waiting          int NOT NULL DEFAULT 0,
  version          int NOT NULL DEFAULT 1,
  created_at       timestamptz NOT NULL DEFAULT now(),
  updated_at       timestamptz NOT NULL DEFAULT now(),
  CHECK (max_age >= min_age),
  CONSTRAINT offering_not_oversold CHECK (taken BETWEEN 0 AND capacity),
  CONSTRAINT offering_waitlist_full CHECK (waiting BETWEEN 0 AND waitlist_size)
);
CREATE INDEX offering_season ON bookings.offering (season_id);

-- A camp week, or one of the choices for the afternoon.
CREATE TABLE bookings.offering_part (
  id           uuid PRIMARY KEY,
  offering_id  uuid NOT NULL REFERENCES bookings.offering (id),
  name         text NOT NULL CHECK (name <> ''),
  -- parts with the same choice name are alternatives: one is picked
  choice       text,
  starts_on    date,
  ends_on      date,
  capacity     int CHECK (capacity > 0),
  taken        int NOT NULL DEFAULT 0,
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, offering_id),
  CHECK (ends_on >= starts_on),
  CONSTRAINT part_not_oversold CHECK (taken >= 0 AND (capacity IS NULL OR taken <= capacity))
);
CREATE INDEX offering_part_offering ON bookings.offering_part (offering_id);

CREATE TABLE bookings.enrolment (
  id             uuid PRIMARY KEY,
  offering_id    uuid NOT NULL REFERENCES bookings.offering (id),
  person_id      uuid NOT NULL REFERENCES people.person (id),
  booked_by_id   uuid REFERENCES people.person (id),
  state          text NOT NULL CHECK (state IN ('enrolled', 'waiting', 'cancelled')),
  starts_on      date,
  -- why staff let them in, or why it was cancelled
  reason         text,
  waiting_since  timestamptz,
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, offering_id)
);
CREATE UNIQUE INDEX enrolment_once ON bookings.enrolment (offering_id, person_id) WHERE state <> 'cancelled';
CREATE INDEX enrolment_person ON bookings.enrolment (person_id);

CREATE TABLE bookings.enrolment_part (
  enrolment_id  uuid NOT NULL,
  offering_id   uuid NOT NULL,
  part_id       uuid NOT NULL,
  -- follows the enrolment, so a waiting or cancelled one takes no place
  counts        boolean NOT NULL,
  PRIMARY KEY (enrolment_id, part_id),
  FOREIGN KEY (enrolment_id, offering_id) REFERENCES bookings.enrolment (id, offering_id),
  FOREIGN KEY (part_id, offering_id) REFERENCES bookings.offering_part (id, offering_id)
);

CREATE TABLE bookings.person_level (
  id           uuid PRIMARY KEY,
  person_id    uuid NOT NULL REFERENCES people.person (id),
  level_id     uuid NOT NULL REFERENCES bookings.level (id),
  offering_id  uuid REFERENCES bookings.offering (id),
  passed_on    date NOT NULL,
  recorded_by  text NOT NULL,
  note         text,
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (person_id, level_id)
);

CREATE TABLE bookings.team (
  id           uuid PRIMARY KEY,
  offering_id  uuid NOT NULL REFERENCES bookings.offering (id),
  name         text NOT NULL CHECK (name <> ''),
  captain_id   uuid REFERENCES people.person (id),
  version      int NOT NULL DEFAULT 1,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (id, offering_id)
);
CREATE UNIQUE INDEX team_name ON bookings.team (offering_id, lower(name));

CREATE TABLE bookings.team_member (
  id           uuid PRIMARY KEY,
  team_id      uuid NOT NULL,
  offering_id  uuid NOT NULL,
  person_id    uuid NOT NULL REFERENCES people.person (id),
  state        text NOT NULL CHECK (state IN ('invited', 'playing', 'declined', 'left')),
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (team_id, offering_id) REFERENCES bookings.team (id, offering_id)
);
CREATE UNIQUE INDEX team_member_once ON bookings.team_member (team_id, person_id);
-- Nobody plays for two teams in one league.
CREATE UNIQUE INDEX team_member_one_team ON bookings.team_member (offering_id, person_id) WHERE state = 'playing';

-- ------------------------------------------------------------------- schedule

-- A weekly pattern. It keeps making sessions this many weeks ahead.
CREATE TABLE bookings.pattern (
  id              uuid PRIMARY KEY,
  activity_id     uuid NOT NULL REFERENCES bookings.activity (id),
  club_id         uuid NOT NULL REFERENCES platform.club (id),
  space_id        uuid REFERENCES bookings.space (id),
  offering_id     uuid REFERENCES bookings.offering (id),
  part_id         uuid REFERENCES bookings.offering_part (id),
  weekdays        int[] NOT NULL CHECK (weekdays <@ ARRAY[1, 2, 3, 4, 5, 6, 7] AND cardinality(weekdays) > 0),
  -- the time on the club's own clock, whatever the season
  at_time         time NOT NULL,
  minutes         int NOT NULL CHECK (minutes BETWEEN 5 AND 1440),
  capacity        int NOT NULL CHECK (capacity > 0),
  starts_on       date NOT NULL,
  ends_on         date,
  weeks_ahead     int NOT NULL DEFAULT 8 CHECK (weeks_ahead BETWEEN 1 AND 52),
  -- its sessions need no review before people see them
  publishes       boolean NOT NULL DEFAULT false,
  -- off while the pattern is still kept in another system, which sends its sessions
  makes           boolean NOT NULL DEFAULT true,
  made_through    date,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX pattern_club ON bookings.pattern (club_id);

CREATE TABLE bookings.pattern_staff (
  pattern_id     uuid NOT NULL REFERENCES bookings.pattern (id),
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  role           text NOT NULL CHECK (role IN ('lead', 'assistant')),
  reason         text,
  live           boolean NOT NULL DEFAULT true,
  PRIMARY KEY (pattern_id, instructor_id)
);

-- A date a pattern could not fill as asked, and why. Tried again each day.
CREATE TABLE bookings.pattern_gap (
  pattern_id  uuid NOT NULL REFERENCES bookings.pattern (id),
  on_date     date NOT NULL,
  why         text NOT NULL,
  PRIMARY KEY (pattern_id, on_date)
);

CREATE TABLE bookings.session (
  id                uuid PRIMARY KEY,
  activity_id       uuid NOT NULL REFERENCES bookings.activity (id),
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  space_id          uuid REFERENCES bookings.space (id),
  pattern_id        uuid REFERENCES bookings.pattern (id),
  -- the date the pattern made it for, even if it was moved since
  pattern_date      date,
  offering_id       uuid REFERENCES bookings.offering (id),
  part_id           uuid REFERENCES bookings.offering_part (id),
  title             text,
  starts_at         timestamptz NOT NULL,
  ends_at           timestamptz NOT NULL,
  on_date           date NOT NULL,
  turnover_minutes  int NOT NULL DEFAULT 0 CHECK (turnover_minutes BETWEEN 0 AND 240),
  capacity          int NOT NULL CHECK (capacity > 0),
  waitlist_size     int NOT NULL DEFAULT 0 CHECK (waitlist_size >= 0),
  state             text NOT NULL DEFAULT 'planned' CHECK (state IN ('planned', 'published', 'cancelled')),
  cancel_reason     text,
  published_at      timestamptz,
  -- changed on its own, so a change to the pattern leaves it alone
  by_hand           boolean NOT NULL DEFAULT false,
  note              text,
  home_team_id      uuid REFERENCES bookings.team (id),
  away_team_id      uuid REFERENCES bookings.team (id),
  home_score        int CHECK (home_score >= 0),
  away_score        int CHECK (away_score >= 0),
  taken             int NOT NULL DEFAULT 0,
  waiting           int NOT NULL DEFAULT 0,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  UNIQUE (pattern_id, pattern_date),
  CHECK (ends_at > starts_at AND ends_at - starts_at <= interval '24 hours'),
  CHECK (state <> 'cancelled' OR coalesce(cancel_reason, '') <> ''),
  CHECK (home_team_id <> away_team_id),
  CHECK ((home_score IS NULL) = (away_score IS NULL)),
  CONSTRAINT session_not_oversold CHECK (taken BETWEEN 0 AND capacity),
  CONSTRAINT session_waitlist_full CHECK (waiting BETWEEN 0 AND waitlist_size)
);
CREATE INDEX session_club ON bookings.session (club_id, on_date);
CREATE INDEX session_offering ON bookings.session (offering_id) WHERE offering_id IS NOT NULL;

CREATE TABLE bookings.session_staff (
  id             uuid PRIMARY KEY,
  session_id     uuid NOT NULL REFERENCES bookings.session (id),
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  role           text NOT NULL CHECK (role IN ('lead', 'assistant', 'cover')),
  -- why somebody without a current qualification was put on it
  reason         text,
  -- the rate on the day, kept with the session
  pay_basis      text CHECK (pay_basis IN ('session', 'hour')),
  pay_minor      bigint,
  pay_currency   char(3),
  removed_at     timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX session_staff_once ON bookings.session_staff (session_id, instructor_id) WHERE removed_at IS NULL;
CREATE INDEX session_staff_instructor ON bookings.session_staff (instructor_id) WHERE removed_at IS NULL;

CREATE TABLE bookings.hold_kind (code text PRIMARY KEY, name text NOT NULL);
INSERT INTO bookings.hold_kind VALUES ('upkeep', 'Upkeep'), ('rental', 'Rental'), ('own_use', 'Own use');

-- A space kept for something that is not a session.
CREATE TABLE bookings.space_hold (
  id          uuid PRIMARY KEY,
  space_id    uuid NOT NULL REFERENCES bookings.space (id),
  kind        text NOT NULL REFERENCES bookings.hold_kind (code),
  title       text NOT NULL CHECK (title <> ''),
  starts_at   timestamptz NOT NULL,
  ends_at     timestamptz NOT NULL,
  removed_at  timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_at > starts_at)
);

CREATE TABLE bookings.rental_request (
  id           uuid PRIMARY KEY,
  space_id     uuid NOT NULL REFERENCES bookings.space (id),
  person_id    uuid NOT NULL REFERENCES people.person (id),
  purpose      text NOT NULL CHECK (purpose <> ''),
  people       int CHECK (people > 0),
  starts_at    timestamptz NOT NULL,
  ends_at      timestamptz NOT NULL,
  state        text NOT NULL DEFAULT 'asked' CHECK (state IN ('asked', 'approved', 'declined', 'withdrawn')),
  answer       text,
  hold_id      uuid REFERENCES bookings.space_hold (id),
  version      int NOT NULL DEFAULT 1,
  created_at   timestamptz NOT NULL DEFAULT now(),
  updated_at   timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_at > starts_at),
  CHECK (state <> 'declined' OR coalesce(answer, '') <> ''),
  CHECK (state <> 'approved' OR hold_id IS NOT NULL)
);

CREATE TABLE bookings.cover_request (
  id             uuid PRIMARY KEY,
  session_id     uuid NOT NULL REFERENCES bookings.session (id),
  staff_id       uuid NOT NULL REFERENCES bookings.session_staff (id),
  note           text,
  state          text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'taken', 'withdrawn')),
  taken_by_id    uuid REFERENCES bookings.instructor (id),
  taken_at       timestamptz,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK ((state = 'taken') = (taken_by_id IS NOT NULL))
);
CREATE UNIQUE INDEX cover_request_once ON bookings.cover_request (staff_id) WHERE state = 'open';

-- ------------------------------------------------------------------- bookings

CREATE TABLE bookings.booking (
  id             uuid PRIMARY KEY,
  session_id     uuid NOT NULL REFERENCES bookings.session (id),
  person_id      uuid NOT NULL REFERENCES people.person (id),
  -- who booked it for them, when it was not themselves or staff
  booked_by_id   uuid REFERENCES people.person (id),
  enrolment_id   uuid REFERENCES bookings.enrolment (id),
  state          text NOT NULL CHECK (state IN ('booked', 'waiting', 'attended', 'no_show', 'cancelled')),
  spot_id        uuid REFERENCES bookings.spot (id),
  -- what let them in: their membership, a pack, an enrolment, staff, or nothing was needed
  covered_by     text CHECK (covered_by IN ('membership', 'pack', 'enrolment', 'staff', 'open')),
  pack_id        uuid REFERENCES bookings.pack (id),
  -- a session was taken from the pack and not given back
  pack_used      boolean NOT NULL DEFAULT false,
  late           boolean NOT NULL DEFAULT false,
  penalty        text CHECK (penalty IN ('lose_session', 'fee')),
  fee_minor      bigint,
  -- why staff let them in, or let a penalty go
  reason         text,
  waiting_since  timestamptz,
  promoted_at    timestamptz,
  cancelled_at   timestamptz,
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (state <> 'waiting' OR waiting_since IS NOT NULL),
  CHECK (NOT pack_used OR pack_id IS NOT NULL)
);
CREATE UNIQUE INDEX booking_once ON bookings.booking (session_id, person_id) WHERE state <> 'cancelled';
CREATE UNIQUE INDEX booking_spot_once ON bookings.booking (session_id, spot_id) WHERE spot_id IS NOT NULL AND state <> 'cancelled';
CREATE INDEX booking_person ON bookings.booking (person_id);
CREATE INDEX booking_enrolment ON bookings.booking (enrolment_id) WHERE enrolment_id IS NOT NULL;

-- The id a record has in another system, so that a copy of it is found again and never made twice.
CREATE TABLE bookings.external_ref (
  kind        text NOT NULL CHECK (kind IN ('activity', 'space', 'instructor', 'pattern', 'session', 'booking', 'hold', 'away')),
  system      text NOT NULL CHECK (system <> ''),
  value       text NOT NULL CHECK (value <> ''),
  record_id   uuid NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, system, value),
  UNIQUE (kind, system, record_id)
);

-- --------------------------------------------- what the database itself refuses

-- Everything that fills a space, in one place, so two of them can never overlap.
CREATE TABLE bookings.space_use (
  source_id  uuid PRIMARY KEY,
  space_id   uuid NOT NULL REFERENCES bookings.space (id),
  during     tstzrange NOT NULL,
  live       boolean NOT NULL,
  CONSTRAINT space_in_one_use EXCLUDE USING gist (space_id WITH =, during WITH &&) WHERE (live)
);
-- The same for people who teach.
CREATE TABLE bookings.instructor_use (
  source_id      uuid PRIMARY KEY,
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  during         tstzrange NOT NULL,
  live           boolean NOT NULL,
  CONSTRAINT instructor_in_one_place EXCLUDE USING gist (instructor_id WITH =, during WITH &&) WHERE (live)
);

CREATE FUNCTION bookings.session_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.space_id IS NOT NULL THEN
    INSERT INTO bookings.space_use VALUES (NEW.id, NEW.space_id,
      tstzrange(NEW.starts_at, NEW.ends_at + make_interval(mins => NEW.turnover_minutes)), NEW.state <> 'cancelled')
    ON CONFLICT (source_id) DO UPDATE SET space_id = excluded.space_id, during = excluded.during, live = excluded.live;
  ELSE
    UPDATE bookings.space_use SET live = false WHERE source_id = NEW.id;
  END IF;
  UPDATE bookings.instructor_use u SET during = tstzrange(NEW.starts_at, NEW.ends_at), live = NEW.state <> 'cancelled'
    FROM bookings.session_staff s WHERE s.session_id = NEW.id AND s.removed_at IS NULL AND u.source_id = s.id;
  RETURN NULL;
END $$;
CREATE TRIGGER session_fills AFTER INSERT OR UPDATE OF space_id, starts_at, ends_at, turnover_minutes, state ON bookings.session
  FOR EACH ROW EXECUTE FUNCTION bookings.session_fills();

CREATE FUNCTION bookings.staff_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.instructor_use SELECT NEW.id, NEW.instructor_id, tstzrange(s.starts_at, s.ends_at), NEW.removed_at IS NULL AND s.state <> 'cancelled'
    FROM bookings.session s WHERE s.id = NEW.session_id
  ON CONFLICT (source_id) DO UPDATE SET instructor_id = excluded.instructor_id, during = excluded.during, live = excluded.live;
  RETURN NULL;
END $$;
CREATE TRIGGER staff_fills AFTER INSERT OR UPDATE OF instructor_id, session_id, removed_at ON bookings.session_staff
  FOR EACH ROW EXECUTE FUNCTION bookings.staff_fills();

CREATE FUNCTION bookings.hold_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.space_use VALUES (NEW.id, NEW.space_id, tstzrange(NEW.starts_at, NEW.ends_at), NEW.removed_at IS NULL)
  ON CONFLICT (source_id) DO UPDATE SET space_id = excluded.space_id, during = excluded.during, live = excluded.live;
  RETURN NULL;
END $$;
CREATE TRIGGER hold_fills AFTER INSERT OR UPDATE ON bookings.space_hold FOR EACH ROW EXECUTE FUNCTION bookings.hold_fills();

CREATE FUNCTION bookings.away_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.instructor_use VALUES (NEW.id, NEW.instructor_id, tstzrange(NEW.starts_at, NEW.ends_at), NEW.ended_at IS NULL)
  ON CONFLICT (source_id) DO UPDATE SET instructor_id = excluded.instructor_id, during = excluded.during, live = excluded.live;
  RETURN NULL;
END $$;
CREATE TRIGGER away_fills AFTER INSERT OR UPDATE ON bookings.instructor_away FOR EACH ROW EXECUTE FUNCTION bookings.away_fills();

-- Places are counted by the database, and a count over the limit is refused above.
CREATE FUNCTION bookings.count_booking() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  sits int := (NEW.state IN ('booked', 'attended', 'no_show'))::int;
  waits int := (NEW.state = 'waiting')::int;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    sits := sits - (OLD.state IN ('booked', 'attended', 'no_show'))::int;
    waits := waits - (OLD.state = 'waiting')::int;
  END IF;
  IF sits <> 0 OR waits <> 0 THEN
    UPDATE bookings.session SET taken = taken + sits, waiting = waiting + waits WHERE id = NEW.session_id;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER count_booking AFTER INSERT OR UPDATE OF state ON bookings.booking FOR EACH ROW EXECUTE FUNCTION bookings.count_booking();

CREATE FUNCTION bookings.count_enrolment() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  sits int := (NEW.state = 'enrolled')::int;
  waits int := (NEW.state = 'waiting')::int;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    sits := sits - (OLD.state = 'enrolled')::int;
    waits := waits - (OLD.state = 'waiting')::int;
  END IF;
  IF sits <> 0 OR waits <> 0 THEN
    UPDATE bookings.offering SET taken = taken + sits, waiting = waiting + waits WHERE id = NEW.offering_id;
    UPDATE bookings.enrolment_part SET counts = (NEW.state = 'enrolled') WHERE enrolment_id = NEW.id;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER count_enrolment AFTER INSERT OR UPDATE OF state ON bookings.enrolment FOR EACH ROW EXECUTE FUNCTION bookings.count_enrolment();

CREATE FUNCTION bookings.count_part() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  sits int := NEW.counts::int;
BEGIN
  IF TG_OP = 'UPDATE' THEN sits := sits - OLD.counts::int; END IF;
  IF sits <> 0 THEN UPDATE bookings.offering_part SET taken = taken + sits WHERE id = NEW.part_id; END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER count_part AFTER INSERT OR UPDATE OF counts ON bookings.enrolment_part FOR EACH ROW EXECUTE FUNCTION bookings.count_part();
