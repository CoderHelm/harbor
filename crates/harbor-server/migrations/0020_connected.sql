-- Harbor in front of a club's current system. Who decides stays in platform.run_by and platform.person_here.
-- This only says that Harbor may act there, and keeps what it asked for.

CREATE TABLE platform.connected (
  club_id        uuid PRIMARY KEY REFERENCES platform.club (id),
  connection_id  uuid NOT NULL REFERENCES platform.app_connection (id),
  -- what Harbor passes on. Payments are left out until a double charge is ruled out
  areas          text[] NOT NULL DEFAULT '{}' CHECK (areas <@ ARRAY['people', 'memberships', 'classes', 'access']),
  -- the longest a door waits for the other system
  door_ms        int NOT NULL DEFAULT 1200 CHECK (door_ms BETWEEN 200 AND 3000),
  -- an answer asked ahead is used at the door for this long
  fresh_minutes  int NOT NULL DEFAULT 10 CHECK (fresh_minutes BETWEEN 1 AND 60),
  -- a copy older than this opens no door
  copy_hours     int NOT NULL DEFAULT 48 CHECK (copy_hours BETWEEN 1 AND 336),
  -- who decides when the other system does not answer
  without_answer text NOT NULL DEFAULT 'copy' CHECK (without_answer IN ('copy', 'desk')),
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

-- One action for the other system, saved before anything is sent.
CREATE TABLE platform.command (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  area         text NOT NULL CHECK (area IN ('people', 'memberships', 'classes', 'access')),
  kind         text NOT NULL,
  person_id    uuid REFERENCES people.person (id),
  activity_id  uuid REFERENCES bookings.activity (id),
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
  settled_by   jsonb,
  note         text,
  made         jsonb,
  reason       text,
  words        text,
  -- whoever asked heard how it ended. Until then a refusal is on the list of staff
  seen_at      timestamptz,
  -- it is done there, and could not be written here
  copy_problem text,
  CHECK ((state IN ('done', 'refused')) = (decided_at IS NOT NULL)),
  CHECK (state NOT IN ('sent', 'not_known') OR (sent_at IS NOT NULL AND look_at IS NOT NULL)),
  CHECK (state <> 'refused' OR (reason IS NOT NULL AND words IS NOT NULL)),
  CHECK (NOT here OR sent_at IS NULL),
  CHECK (settled_by IS NULL OR coalesce(note, '') <> '')
);
CREATE UNIQUE INDEX command_one_open ON platform.command (about) WHERE state IN ('held', 'saved', 'sent', 'not_known');
CREATE INDEX command_open ON platform.command (club_id, asked_at) WHERE state IN ('held', 'saved', 'sent', 'not_known');
CREATE INDEX command_club ON platform.command (club_id, asked_at DESC);
CREATE INDEX command_member ON platform.command (member_id, asked_at DESC) WHERE member_id IS NOT NULL;

-- A command only goes forward, and is sent once.
CREATE FUNCTION platform.command_goes_forward() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF (OLD.id, OLD.club_id, OLD.area, OLD.kind, OLD.about, OLD.subject_id, OLD.asked, OLD.actor, OLD.asked_at)
      IS DISTINCT FROM (NEW.id, NEW.club_id, NEW.area, NEW.kind, NEW.about, NEW.subject_id, NEW.asked, NEW.actor, NEW.asked_at) THEN
      RAISE EXCEPTION 'what was asked does not change' USING ERRCODE = 'HB017';
    END IF;
    IF OLD.state <> NEW.state AND NOT CASE OLD.state
      WHEN 'held' THEN NEW.state IN ('saved', 'done', 'refused')
      WHEN 'saved' THEN NEW.state IN ('held', 'sent', 'refused')
      WHEN 'sent' THEN NEW.state IN ('not_known', 'done', 'refused')
      WHEN 'not_known' THEN NEW.state IN ('done', 'refused')
      ELSE false END THEN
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
CREATE TRIGGER command_stays BEFORE DELETE OR TRUNCATE ON platform.command FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- Harbor does not take over what the other system may still be working on. What is held was not sent, and goes on after.
CREATE FUNCTION platform.nothing_on_its_way() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE open int; r jsonb := to_jsonb(NEW);
BEGIN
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

-- What the current system last said about somebody at a door. It is an answer for a few minutes and no record of a visit.
CREATE TABLE access.asked (
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  person_id  uuid NOT NULL REFERENCES people.person (id),
  allowed    boolean NOT NULL,
  words      text NOT NULL,
  asked_at   timestamptz NOT NULL,
  PRIMARY KEY (club_id, person_id)
);

-- What a command made there is known by its id in both systems, and came with no delivery.
ALTER TABLE platform.import_record ALTER COLUMN batch_id DROP NOT NULL,
  ADD COLUMN command_id uuid REFERENCES platform.command (id),
  ADD CONSTRAINT import_record_came_from CHECK (num_nonnulls(batch_id, command_id) >= 1);
