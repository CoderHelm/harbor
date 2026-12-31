-- Harbor in front of a club's current system. Who decides stays in platform.run_by and platform.person_here.
-- This only says that Harbor may act there, and keeps what it asked for.

-- Some clubs open booking 25 hours before a class, which whole days cannot say.
ALTER TABLE bookings.booking_rule ADD COLUMN opens_hours int NOT NULL DEFAULT 0 CHECK (opens_hours BETWEEN 0 AND 23);

CREATE TABLE platform.connected (
  club_id        uuid PRIMARY KEY REFERENCES platform.club (id),
  connection_id  uuid NOT NULL REFERENCES platform.app_connection (id) ON DELETE CASCADE,
  -- what Harbor passes on. The program allows payments only for the invented system so far
  areas          text[] NOT NULL DEFAULT '{}' CHECK (areas <@ ARRAY['people', 'memberships', 'classes', 'access', 'payments']),
  -- the longest a door waits for the other system
  door_ms        int NOT NULL DEFAULT 3000 CHECK (door_ms BETWEEN 200 AND 3000),
  -- an answer asked ahead is used at the door for this long
  fresh_minutes  int NOT NULL DEFAULT 10 CHECK (fresh_minutes BETWEEN 1 AND 60),
  -- a copy older than this opens no door
  copy_hours     int NOT NULL DEFAULT 48 CHECK (copy_hours BETWEEN 1 AND 336),
  -- who decides when the other system does not answer
  without_answer text NOT NULL DEFAULT 'desk' CHECK (without_answer IN ('copy', 'desk')),
  -- where that system answers only for doors it knows, whether a gate it does not know opens by the copy
  gates_without_id boolean NOT NULL DEFAULT false,
  -- that system says that a class is not open yet only when somebody tries to book it. With this, Harbor's booking rules say when
  opens_by_rules boolean NOT NULL DEFAULT false,
  -- a switch is waiting for the last answers, and new actions are held until then
  holding_until  timestamptz,
  -- questions in a row that nobody answered, and until when none is asked
  missed         int NOT NULL DEFAULT 0,
  quiet_until    timestamptz,
  -- the invented system itself, where that is what the club is connected to
  pretend        jsonb,
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  updated_at     timestamptz NOT NULL DEFAULT now()
);

-- Which club there is which one here, as somebody said before the first data came.
CREATE TABLE platform.connected_match (
  connection_id  uuid NOT NULL REFERENCES platform.app_connection (id) ON DELETE CASCADE,
  -- its id there
  key            text NOT NULL,
  -- nothing, when Harbor makes a new one for it
  club_id        uuid REFERENCES platform.club (id),
  left_out       boolean NOT NULL DEFAULT false,
  -- the move that began when it was connected
  move_id        uuid REFERENCES platform.move (id),
  PRIMARY KEY (connection_id, key),
  CHECK (NOT left_out OR (club_id IS NULL AND move_id IS NULL))
);
CREATE UNIQUE INDEX connected_match_club ON platform.connected_match (club_id) WHERE club_id IS NOT NULL;
CREATE UNIQUE INDEX connected_match_move ON platform.connected_match (move_id) WHERE move_id IS NOT NULL;
-- how often that was saved
ALTER TABLE platform.app_connection ADD COLUMN matches int NOT NULL DEFAULT 0;

-- The calls under way to each connection. There are only a few places, so that a slow system does not take up what the
-- others need. A place is free again at its time, whatever became of the program that had it.
CREATE TABLE platform.connected_call (
  connection_id  uuid NOT NULL REFERENCES platform.app_connection (id) ON DELETE CASCADE,
  place          int NOT NULL,
  call_id        uuid NOT NULL,
  until          timestamptz NOT NULL,
  PRIMARY KEY (connection_id, place)
);

-- One action for the other system, saved before anything is sent.
CREATE TABLE platform.command (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  area         text NOT NULL CHECK (area IN ('people', 'memberships', 'classes', 'access', 'payments')),
  kind         text NOT NULL,
  person_id    uuid REFERENCES people.person (id),
  activity_id  uuid REFERENCES bookings.activity (id),
  -- who pays, when it decides what somebody pays. A payer has one of these at a time at a club, whatever it is for
  payer_id     uuid REFERENCES people.person (id),
  -- what it is about, in Harbor's ids. Only one can be open for the same
  about        text NOT NULL,
  -- the id here of what it makes or changes. It is given before anything is sent and never changes
  subject_id   uuid NOT NULL,
  -- what was asked, in Harbor's ids and in the other system's
  asked        jsonb NOT NULL,
  act          jsonb NOT NULL,
  state        text NOT NULL CHECK (state IN ('held', 'saved', 'sent', 'not_known', 'done', 'refused')),
  -- Harbor did it, because the club had switched while it was held
  here         boolean NOT NULL DEFAULT false,
  actor        jsonb NOT NULL,
  -- the member who asked, when it was no member of staff
  member_id    uuid REFERENCES people.person (id),
  asked_at     timestamptz NOT NULL DEFAULT now(),
  sent_at      timestamptz,
  decided_at   timestamptz,
  -- when to look for it, and how often that settled nothing
  look_at      timestamptz,
  -- how often the same was tried before and surely not done
  tries        int NOT NULL DEFAULT 0,
  looked       int NOT NULL DEFAULT 0,
  -- what a person has to look at there
  by_hand      text,
  -- it is there, and has no end there yet
  still        text CHECK (still IN ('on_its_way', 'too_often', 'taken_back', 'too_late')),
  settled_by   jsonb,
  note         text,
  made         jsonb,
  reason       text,
  words        text,
  -- whoever asked heard how it ended. Until then a refusal is on the list of staff
  seen_at      timestamptz,
  -- it was refused there, and somebody has to end it in the other system. Harbor looks there every day until it has a last day
  to_end_there boolean NOT NULL DEFAULT false,
  -- what the other system says it charges next
  next_charge_on    date,
  next_charge_minor bigint,
  -- it is done there, and could not be written here
  copy_problem text,
  -- when an update brought what could not be written here at once
  arrived_at   timestamptz,
  -- what Harbor would have said itself, and who looked at it when the other system said something else
  would        text CHECK (would IN ('booked', 'waiting', 'refused', 'free', 'fee', 'lose_session')),
  would_minor  bigint,
  would_words  text,
  would_note   text,
  would_looked_by jsonb,
  CHECK ((state IN ('done', 'refused')) = (decided_at IS NOT NULL)),
  CHECK (state NOT IN ('sent', 'not_known') OR (sent_at IS NOT NULL AND look_at IS NOT NULL)),
  CHECK (state <> 'refused' OR (reason IS NOT NULL AND words IS NOT NULL)),
  CHECK (NOT here OR sent_at IS NULL),
  CHECK (NOT to_end_there OR (state = 'refused' AND kind = 'cancel_membership')),
  -- nothing about money waits for later, and none is carried over a switch
  CHECK (payer_id IS NULL OR (state <> 'held' AND NOT here)),
  CHECK ((payer_id IS NOT NULL) = (kind IN ('join', 'freeze', 'end_freeze', 'cancel_membership', 'pay'))),
  CHECK (settled_by IS NULL OR coalesce(note, '') <> '')
);
CREATE UNIQUE INDEX command_one_open ON platform.command (about) WHERE state IN ('held', 'saved', 'sent', 'not_known');
CREATE UNIQUE INDEX command_one_for_a_payer ON platform.command (club_id, payer_id) WHERE state IN ('saved', 'sent', 'not_known');
CREATE INDEX command_open ON platform.command (club_id, asked_at) WHERE state IN ('held', 'saved', 'sent', 'not_known');
CREATE INDEX command_to_end ON platform.command (club_id) WHERE to_end_there;
CREATE INDEX command_to_arrive ON platform.command (club_id) WHERE copy_problem IS NOT NULL AND arrived_at IS NULL;
CREATE INDEX command_class ON platform.command ((asked ->> 'session_id'), decided_at DESC) WHERE kind = 'book';
CREATE INDEX command_club ON platform.command (club_id, asked_at DESC);
CREATE INDEX command_member ON platform.command (member_id, asked_at DESC) WHERE member_id IS NOT NULL;

-- A command only goes forward, and is sent once.
CREATE FUNCTION platform.command_goes_forward() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF (OLD.id, OLD.club_id, OLD.area, OLD.kind, OLD.about, OLD.subject_id, OLD.asked, OLD.actor, OLD.asked_at)
      IS DISTINCT FROM (NEW.id, NEW.club_id, NEW.area, NEW.kind, NEW.about, NEW.subject_id, NEW.asked, NEW.actor, NEW.asked_at)
      -- two records of one person become one only when nothing of theirs is open
      OR (NEW.payer_id IS DISTINCT FROM OLD.payer_id AND (OLD.state NOT IN ('done', 'refused') OR NEW.state <> OLD.state OR (OLD.payer_id IS NULL) <> (NEW.payer_id IS NULL))) THEN
      RAISE EXCEPTION 'what was asked does not change' USING ERRCODE = 'HB017';
    END IF;
    IF OLD.state <> NEW.state AND NOT (CASE OLD.state
      WHEN 'held' THEN NEW.state IN ('saved', 'done', 'refused')
      WHEN 'saved' THEN NEW.state IN ('held', 'sent', 'refused')
      WHEN 'sent' THEN NEW.state IN ('not_known', 'done', 'refused')
      WHEN 'not_known' THEN NEW.state IN ('done', 'refused')
      -- a person said that it was not done, and then it arrived there
      WHEN 'refused' THEN NEW.state = 'not_known' AND NEW.still = 'too_late' AND OLD.settled_by IS NOT NULL AND OLD.sent_at IS NOT NULL AND OLD.still IS DISTINCT FROM 'too_late'
      ELSE false END) THEN
      RAISE EXCEPTION 'a command does not go from % to %', OLD.state, NEW.state USING ERRCODE = 'HB017';
    END IF;
    IF OLD.sent_at IS NOT NULL AND NEW.sent_at IS DISTINCT FROM OLD.sent_at THEN
      RAISE EXCEPTION 'a command is sent once' USING ERRCODE = 'HB017';
    END IF;
    IF OLD.state = NEW.state THEN RETURN NEW; END IF;
  END IF;
  -- Whoever changes who decides waits for this, and then sees it.
  IF NEW.state IN ('held', 'saved', 'sent') THEN
    PERFORM platform.steady();
    IF platform.runner(NEW.club_id, NEW.area, NEW.person_id, NEW.activity_id) IS DISTINCT FROM 'there'
      OR NOT EXISTS (SELECT 1 FROM platform.connected c WHERE c.club_id = NEW.club_id AND NEW.area = ANY (c.areas)) THEN
      RAISE EXCEPTION 'Harbor does not act there for %', NEW.area USING ERRCODE = 'HB018', DETAIL = NEW.area;
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER command_goes_forward BEFORE INSERT OR UPDATE ON platform.command FOR EACH ROW EXECUTE FUNCTION platform.command_goes_forward();

-- What Harbor would have said next to what the other system said. Only a real answer counts.
CREATE VIEW platform.compared AS
  SELECT c.*, c.would = c.there AND coalesce(c.would_minor, 0) = coalesce(c.there_minor, 0) AS agreed, c.there = 'not_said' AS not_said, c.would_looked_by IS NOT NULL AS looked
  FROM (SELECT id, club_id, activity_id, kind, person_id, asked_at, words, would, would_words, would_minor, would_looked_by, nullif((made #>> '{cost,fee_minor}')::bigint, 0) AS there_minor,
      CASE WHEN state = 'refused' THEN 'refused'
        -- what a late cancel or not coming cost
        WHEN kind IN ('cancel_booking', 'show_up') THEN CASE WHEN made ->> 'cost' IS NULL THEN 'not_said' WHEN (made #>> '{cost,fee_minor}')::bigint > 0 THEN 'fee'
          WHEN (made #>> '{cost,loses_session}')::boolean THEN 'lose_session' ELSE 'free' END
        WHEN (made ->> 'waiting')::boolean THEN 'waiting' ELSE 'booked' END AS there
    FROM platform.command
    WHERE would IS NOT NULL AND NOT here AND settled_by IS NULL AND (state = 'done' OR (state = 'refused' AND reason NOT IN ('not_reachable', 'not_possible_there')))) c;
CREATE TRIGGER command_stays BEFORE DELETE OR TRUNCATE ON platform.command FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- Harbor does not take over what the other system may still be working on. What is held was not sent, and goes on after.
CREATE FUNCTION platform.nothing_on_its_way() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE open int; payer text; r jsonb := to_jsonb(NEW);
BEGIN
  -- Whatever is about money stops every switch of the club, and says whose it is.
  SELECT p.first_name || ' ' || p.last_name INTO payer FROM platform.command c JOIN people.person p ON p.id = c.payer_id
  WHERE c.club_id = NEW.club_id AND (c.state IN ('saved', 'sent', 'not_known') OR c.to_end_there)
    AND (TG_TABLE_NAME <> 'person_here' OR (r ->> 'person_id')::uuid IN (c.payer_id, c.person_id))
  ORDER BY c.asked_at LIMIT 1;
  IF payer IS NOT NULL THEN
    RAISE EXCEPTION 'something about money is still being checked there' USING ERRCODE = 'HB019', DETAIL = payer;
  END IF;
  SELECT count(*) INTO open FROM platform.command c
  WHERE c.club_id = NEW.club_id AND c.state IN ('saved', 'sent', 'not_known')
    AND CASE TG_TABLE_NAME
      WHEN 'person_here' THEN c.person_id = (r ->> 'person_id')::uuid AND c.area <> 'classes'
      ELSE c.area = r ->> 'area' AND (r ->> 'activity_id' IS NULL OR c.activity_id = (r ->> 'activity_id')::uuid) END;
  IF open > 0 THEN
    RAISE EXCEPTION '% actions are still being checked there', open USING ERRCODE = 'HB016', DETAIL = open::text;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER nothing_on_its_way BEFORE INSERT OR UPDATE OF runner ON platform.run_by FOR EACH ROW WHEN (NEW.runner = 'here')
  EXECUTE FUNCTION platform.nothing_on_its_way();
CREATE TRIGGER nothing_on_its_way BEFORE INSERT OR UPDATE OF since ON platform.person_here FOR EACH ROW WHEN (NEW.since IS NOT NULL AND NEW.ended_at IS NULL)
  EXECUTE FUNCTION platform.nothing_on_its_way();

-- What the current system last said about somebody at a door. It is an answer for a few minutes and no record of a visit,
-- so it does not point at the person: nothing here may be in the way when two records become one.
-- Somebody's place on a waitlist, from 1. Where another system keeps the line it is what that system said when it made the
-- booking, with the time it said so and for a day. After that, and when it said nothing, there is no number: people ahead may
-- have left, and Harbor may not know everybody who waits there.
CREATE FUNCTION bookings.place_in_line(booking uuid, OUT waitlist_position bigint, OUT waitlist_told_at timestamptz) RETURNS SETOF record LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN there THEN told.place ELSE (SELECT count(*) FROM bookings.booking w
      WHERE w.session_id = s.id AND w.state = 'waiting' AND (w.waiting_since, w.id) <= (b.waiting_since, b.id)) END,
    CASE WHEN there AND told.place IS NOT NULL THEN told.decided_at END
  FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
  CROSS JOIN LATERAL (SELECT coalesce(platform.runner(s.club_id, 'classes', NULL, s.activity_id) = 'there', false) AS there) r
  LEFT JOIN LATERAL (SELECT CASE WHEN c.decided_at > now() - interval '1 day' AND (c.made ->> 'in_line')::bigint > 0 THEN (c.made ->> 'in_line')::bigint END AS place, c.decided_at
    FROM platform.command c
    WHERE there AND c.kind = 'book' AND c.asked ->> 'session_id' = s.id::text AND c.person_id = b.person_id AND c.state = 'done'
    ORDER BY c.decided_at DESC LIMIT 1) told ON true
  WHERE b.id = booking AND b.state = 'waiting'
$$;

CREATE TABLE access.asked (
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  person_id  uuid NOT NULL,
  -- its id there, where a yes is for one door only
  door       text NOT NULL DEFAULT '',
  allowed    boolean NOT NULL,
  words      text NOT NULL,
  asked_at   timestamptz NOT NULL,
  PRIMARY KEY (club_id, person_id, door)
);

-- An app can ask for the codes that open the doors.
ALTER TABLE members.app DROP CONSTRAINT app_scopes_check,
  ADD CONSTRAINT app_scopes_check CHECK (scopes <@ ARRAY['profile', 'bookings', 'entry', 'membership', 'documents', 'billing']);

-- What this desk or door is called in the current system, which knows it by an id of its own.
ALTER TABLE access.point ADD COLUMN id_there text CHECK (id_there <> '');

-- Somebody came in, and the current system may not have it among its visits. Staff see how many there are.
CREATE TABLE access.visit_not_sent (
  entry_id    uuid PRIMARY KEY REFERENCES access.entry (id),
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  why         text NOT NULL CHECK (why IN ('not_known', 'not_asked', 'not_possible', 'no_door_id')),
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX visit_not_sent_club ON access.visit_not_sent (club_id, why);

-- When a card was switched off in the system it came from. What that system does with its cards after Harbor took over
-- the doors no longer counts.
CREATE FUNCTION access.ended_there(card uuid, holder uuid) RETURNS timestamptz LANGUAGE sql STABLE AS $$
  SELECT max(r.gone_at) FROM platform.import_record r WHERE r.target_id = card AND r.file = 'old_ids' AND r.gone_at IS NOT NULL
    AND NOT EXISTS (SELECT 1 FROM platform.import_record o WHERE o.target_id = card AND o.file = 'old_ids' AND o.gone_at IS NULL)
    AND (platform.person_runner(holder, 'access') = 'there' OR r.gone_at <= (
      SELECT coalesce((SELECT h.since FROM platform.person_here h WHERE h.person_id = holder AND h.club_id = p.home_club_id AND h.ended_at IS NULL),
        (SELECT b.since FROM platform.run_by b WHERE b.club_id = p.home_club_id AND b.area = 'access' AND b.activity_id IS NULL AND b.runner = 'here'))
      FROM people.person p WHERE p.id = holder))
$$;

-- A phone that may show entry codes for somebody. It makes them with the key of its sign-in, or Harbor makes them. A pass that ended stays, to count how
-- often it changed phones. Records that become one get new passes, so these do not point at the people either.
CREATE TABLE access.pass (
  id          uuid PRIMARY KEY,
  session_id  uuid NOT NULL REFERENCES members.session (id) ON DELETE CASCADE,
  -- whose phone it is, and who comes in with it: the same person, or a child
  holder_id   uuid NOT NULL,
  person_id   uuid NOT NULL,
  -- taken from another phone
  moved       boolean NOT NULL DEFAULT false,
  good_until  timestamptz NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  ended_at    timestamptz
);
CREATE UNIQUE INDEX pass_one_phone ON access.pass (holder_id, person_id) WHERE ended_at IS NULL;
CREATE INDEX pass_person ON access.pass (person_id) WHERE ended_at IS NULL;
CREATE INDEX pass_session ON access.pass (session_id);

-- The passes that open a door now, and until when. Everything a pass stands on is looked at each time: the sign-in and
-- its key, and for a child the right of the adult and the child's age. A child who turns 18 needs a sign-in of their own.
CREATE VIEW access.live_pass AS
  SELECT p.id, p.session_id, p.holder_id, p.person_id, s.key_point,
    least(p.good_until, s.live_until, CASE WHEN p.person_id <> p.holder_id THEN least((SELECT a.adult_from FROM people.adult_now a WHERE a.person_id = c.id), t.until) END) AS until,
    -- the clubs of the app it is in. Nothing means every club
    a.clubs
  FROM access.pass p
  JOIN members.live_sign_in s ON s.session_id = p.session_id AND s.person_id = p.holder_id
  JOIN members.app a ON a.id = s.app_id
  JOIN people.person c ON c.id = p.person_id
  -- A right begins and ends with the day at the club of the child. Without one it is the club where the day begins last.
  LEFT JOIN LATERAL (
    SELECT max(coalesce(members.day_begins(r.ends_on + 1, c.home_club_id), 'infinity')) AS until FROM people.relationship r
    WHERE r.from_person_id = p.holder_id AND r.to_person_id = p.person_id AND 'book_for' = ANY (r.rights)
      AND (r.starts_on IS NULL OR r.starts_on <= members.day(c.home_club_id)) AND (r.ends_on IS NULL OR r.ends_on >= members.day(c.home_club_id))) t ON true
  WHERE p.ended_at IS NULL AND p.good_until > now()
    AND (p.person_id = p.holder_id OR (c.status = 'active' AND NOT people.is_adult(c) AND t.until IS NOT NULL));

-- Codes that opened a door in the last minutes.
CREATE TABLE access.used_code (
  pass_id    uuid NOT NULL REFERENCES access.pass (id) ON DELETE CASCADE,
  -- the second it was made in
  made_at    bigint NOT NULL,
  -- the reader where it is used up. All zeros when that is every reader, for codes that a phone made
  counts_for uuid NOT NULL,
  reader_id  uuid NOT NULL,
  used_at    timestamptz NOT NULL,
  PRIMARY KEY (pass_id, made_at, counts_for)
);

-- The list a machine took last, and until when it goes by it.
ALTER TABLE access.machine ADD COLUMN list_at timestamptz, ADD COLUMN list_until timestamptz;

-- What a command made there is known by its id in both systems, and came with no delivery.
ALTER TABLE platform.import_record ALTER COLUMN batch_id DROP NOT NULL,
  ADD COLUMN command_id uuid REFERENCES platform.command (id),
  ADD CONSTRAINT import_record_came_from CHECK (num_nonnulls(batch_id, command_id) >= 1);

-- How the last payment of a payer in the system they come from ended. A bank can take a debit back for days, so one that
-- is still open there and a bill from Harbor would both be collected. A row that was replaced stays, with its end.
CREATE TABLE platform.last_charge (
  id          uuid PRIMARY KEY,
  turn_id     uuid NOT NULL REFERENCES platform.move_turn (id),
  account_id  uuid NOT NULL REFERENCES billing.account (id),
  settled     boolean NOT NULL,
  -- the day on which it will have ended there. Harbor bills from the day after
  until       date CHECK (until IS NULL OR NOT settled),
  reason      text NOT NULL CHECK (reason <> ''),
  said_by     jsonb NOT NULL,
  said_at     timestamptz NOT NULL DEFAULT now(),
  -- when the other system was last asked again
  asked_at    timestamptz,
  ended_at    timestamptz
);
CREATE INDEX last_charge_live ON platform.last_charge (account_id) WHERE ended_at IS NULL;
CREATE TRIGGER last_charge_stays BEFORE DELETE OR TRUNCATE ON platform.last_charge FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- What counts now. What was said for a switch that was taken back does not.
CREATE VIEW platform.last_charge_now AS
  SELECT l.*, NOT l.settled AND (l.until IS NULL OR l.until >= platform.local(now(), c.zone_moments, c.zone_offsets)::date) AS open
  FROM platform.last_charge l JOIN platform.move_turn t ON t.id = l.turn_id AND t.returned_at IS NULL
  JOIN billing.account a ON a.id = l.account_id JOIN platform.club c ON c.id = a.club_id
  WHERE l.ended_at IS NULL;

CREATE FUNCTION platform.last_charge_open(account uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.last_charge_now l WHERE l.account_id = account AND l.open)
$$;

-- The same for everything a person has at a club.
CREATE FUNCTION platform.last_charge_waits(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.last_charge_now l JOIN billing.account a ON a.id = l.account_id WHERE l.open AND a.person_id = person AND a.club_id = club)
$$;

-- As before, and nobody while their last payment in the other system has no certain end. That is a reason to wait, so it is
-- not in platform.billed_by_harbor or platform.harbor_began.
CREATE OR REPLACE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT platform.harbor_began(club, person) AND NOT platform.credit_waits(club, person, NULL) AND NOT platform.last_charge_waits(club, person)
$$;

-- What a payer owes to Harbor alone, or null when nothing is billed elsewhere. A debt that the other system bills came over
-- as the opening balance. It has to be paid there, or it is charged again.
CREATE FUNCTION platform.owes_here(account uuid) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN platform.harbor_began(a.club_id, a.person_id) AND NOT platform.last_charge_waits(a.club_id, a.person_id) AND NOT platform.last_charge_open(a.id) THEN NULL
    ELSE greatest(0, (SELECT coalesce(sum(amount_minor), 0) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable')
      - greatest(0, coalesce((SELECT amount_minor FROM billing.opening_balance WHERE account_id = a.id), 0)))::bigint END
  FROM billing.account a WHERE a.id = account
$$;

-- How much money in the hand can be written down without saying for which bill. Null is any amount.
CREATE FUNCTION platform.takes_at_most(account uuid) RETURNS bigint LANGUAGE sql STABLE AS $$
  -- Without a bill it pays first what came over from there.
  SELECT CASE WHEN here IS NULL THEN NULL WHEN EXISTS (SELECT 1 FROM billing.opening_balance WHERE account_id = account AND amount_minor > 0) THEN 0 ELSE here END
  FROM platform.owes_here(account) here
$$;

-- A bill that Harbor made itself, such as for the shop or a gift card, takes money as always. A desk that takes money for
-- what was put on an account there, which has no bill, says so for its transaction.
CREATE FUNCTION platform.may_take(account uuid, amount bigint, bill uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT most IS NULL OR amount <= CASE WHEN bill IS NULL AND current_setting('harbor.at_desk', true) = 'on' THEN platform.owes_here(account) WHEN bill IS NULL THEN most
    ELSE coalesce((SELECT open_minor FROM billing.invoice_standing WHERE id = bill AND account_id = account), 0) END
  FROM platform.takes_at_most(account) most
$$;

-- Whatever bills a period, charges a stored way to pay or writes down money in the hand goes through these two tables.
-- The rules of every step before this one hold, but one: money in the hand is not always taken. Written down only here, the
-- other system would charge for it again. The same goes for a card at the desk, which is written down before the reader asks.
CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer record; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL) THEN
    RETURN NEW;
  END IF;
  IF TG_TABLE_NAME = 'invoice' AND platform.import_open(NEW.club_id) THEN
    RAISE EXCEPTION 'an import into this club is not finished' USING ERRCODE = 'HB015';
  END IF;
  -- What the other system took, and a page that was paid, have happened already and are only written down.
  IF TG_TABLE_NAME = 'payment' AND (r ->> 'cause' = 'history' OR r ->> 'cause' = 'link' AND r ->> 'state' = 'paid') THEN
    RETURN NEW;
  END IF;
  PERFORM platform.steady();
  IF TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' = 'desk') THEN
    IF NOT platform.may_take(NEW.account_id, (r ->> 'amount_minor')::bigint, (r ->> 'invoice_id')::uuid) THEN
      RAISE EXCEPTION 'the other system bills this payer' USING ERRCODE = 'HB020',
        DETAIL = CASE WHEN platform.last_charge_open(NEW.account_id) THEN 'open' ELSE 'there' END;
    END IF;
    RETURN NEW;
  END IF;
  SELECT person_id, company_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF platform.credit_waits(NEW.club_id, payer.person_id, payer.company_id) THEN
    RAISE EXCEPTION 'credit of this payer did not come in' USING ERRCODE = 'HB027';
  END IF;
  IF NOT platform.may_charge(NEW.club_id, payer.person_id) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;

-- The same at the front desk, where a payment is a sale of its own kind.
CREATE FUNCTION desk.guard_payment() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer uuid;
BEGIN
  PERFORM platform.steady();
  SELECT id INTO payer FROM billing.account WHERE person_id = NEW.person_id AND club_id = NEW.club_id AND currency = NEW.currency;
  IF NEW.total_minor > platform.owes_here(payer) THEN
    RAISE EXCEPTION 'the other system bills this payer' USING ERRCODE = 'HB020', DETAIL = CASE WHEN platform.last_charge_open(payer) THEN 'open' ELSE 'there' END;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER guard_payment BEFORE INSERT ON desk.sale FOR EACH ROW WHEN (NEW.kind = 'payment') EXECUTE FUNCTION desk.guard_payment();
