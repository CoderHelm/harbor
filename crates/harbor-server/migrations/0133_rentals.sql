-- Rentals: one renter and many dates. Each date keeps its space with an ordinary row in bookings.space_hold.
-- The tables are new and empty. The trigger on space_hold takes its lock for a moment and reads no row.
CREATE SCHEMA rentals;

CREATE TABLE rentals.agreement (
  id          uuid PRIMARY KEY,
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  -- counted for each club, from 1
  number      int NOT NULL CHECK (number > 0),
  person_id   uuid REFERENCES people.person (id),
  company_id  uuid REFERENCES people.company (id),
  title       text NOT NULL CHECK (title <> ''),
  people      int CHECK (people > 0),
  state       text NOT NULL CONSTRAINT agreement_state CHECK (state IN ('held', 'confirmed', 'cancelled', 'ended')),
  held_until  timestamptz,
  bills       text NOT NULL DEFAULT 'outside' CONSTRAINT agreement_bills CHECK (bills = 'outside'),
  -- staff said that the renter is an adult, where nothing else tells
  adult_said  boolean NOT NULL DEFAULT false,
  reason      text,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT agreement_one_renter CHECK (num_nonnulls(person_id, company_id) = 1),
  CONSTRAINT agreement_held CHECK ((state = 'held') = (held_until IS NOT NULL)),
  CONSTRAINT agreement_number UNIQUE (club_id, number)
);
CREATE INDEX agreement_ends ON rentals.agreement (club_id, held_until) WHERE state = 'held';
CREATE INDEX agreement_person ON rentals.agreement (person_id) WHERE person_id IS NOT NULL;
CREATE INDEX agreement_company ON rentals.agreement (company_id) WHERE company_id IS NOT NULL;

CREATE TABLE rentals.date (
  id            uuid PRIMARY KEY,
  agreement_id  uuid NOT NULL REFERENCES rentals.agreement (id),
  hold_id       uuid NOT NULL UNIQUE REFERENCES bookings.space_hold (id),
  space_id      uuid NOT NULL REFERENCES bookings.space (id),
  starts_at     timestamptz NOT NULL,
  ends_at       timestamptz NOT NULL,
  -- called_off is by the club
  state         text NOT NULL DEFAULT 'kept' CONSTRAINT date_state CHECK (state IN ('kept', 'cancelled', 'called_off')),
  -- changed by itself after it was agreed
  by_hand       boolean NOT NULL DEFAULT false,
  reason        text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_at > starts_at)
);
CREATE INDEX date_of ON rentals.date (agreement_id, starts_at);

-- A date is kept exactly while its space is. Looked at when the change is saved, so both can be written one after the other.
CREATE FUNCTION rentals.keeps_its_space() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM rentals.date d JOIN bookings.space_hold h ON h.id = d.hold_id
             WHERE d.hold_id = CASE TG_TABLE_NAME WHEN 'date' THEN (to_jsonb(NEW) ->> 'hold_id')::uuid ELSE NEW.id END
               AND ((d.state = 'kept') <> (h.removed_at IS NULL) OR (d.space_id, d.starts_at, d.ends_at) IS DISTINCT FROM (h.space_id, h.starts_at, h.ends_at))) THEN
    RAISE EXCEPTION 'This time is kept for a rental. Change it there.' USING ERRCODE = '23514', CONSTRAINT = 'rental_keeps_its_space';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER keeps_its_space AFTER INSERT OR UPDATE ON rentals.date DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION rentals.keeps_its_space();
CREATE CONSTRAINT TRIGGER rental_keeps_its_space AFTER UPDATE ON bookings.space_hold DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION rentals.keeps_its_space();

-- When the rules of a time zone change, a date goes with the time kept for it, and a hold still ends at the latest when it begins.
CREATE FUNCTION rentals.goes_with_its_space() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE rentals.date SET starts_at = NEW.starts_at, ends_at = NEW.ends_at, updated_at = now() WHERE hold_id = NEW.id AND state = 'kept';
  UPDATE rentals.agreement SET held_until = NEW.starts_at, updated_at = now()
    WHERE id = (SELECT agreement_id FROM rentals.date WHERE hold_id = NEW.id) AND state = 'held' AND held_until > NEW.starts_at;
  RETURN NULL;
END $$;
CREATE TRIGGER rental_goes_with_its_space AFTER UPDATE OF starts_at, ends_at ON bookings.space_hold
  FOR EACH ROW WHEN (current_setting('harbor.puts_right', true) = 'on') EXECUTE FUNCTION rentals.goes_with_its_space();
