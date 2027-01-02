-- Courts, lanes and fields that members book by themselves. A space without a row here is not open to them.
CREATE TABLE spaces.online (
  space_id        uuid PRIMARY KEY REFERENCES bookings.space (id),
  members         boolean NOT NULL,
  -- From and until what time of day, in minutes of the club's clock.
  from_minute     int NOT NULL,
  until_minute    int NOT NULL,
  every_minutes   int NOT NULL CHECK (every_minutes IN (5, 10, 15, 20, 30, 60)),
  lengths         int[] NOT NULL CHECK (cardinality(lengths) BETWEEN 1 AND 8 AND 5 <= ALL (lengths) AND 1440 >= ALL (lengths)),
  days_ahead      int NOT NULL CHECK (days_ahead BETWEEN 0 AND 365),
  -- For one person: bookings that have not begun, and bookings on one day, in spaces of this club.
  most_ahead      int NOT NULL CHECK (most_ahead BETWEEN 1 AND 100),
  most_a_day      int NOT NULL CHECK (most_a_day BETWEEN 1 AND 24),
  cancel_minutes  int NOT NULL CHECK (cancel_minutes BETWEEN 0 AND 20160),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT online_hours CHECK (from_minute >= 0 AND until_minute <= 1440 AND from_minute < until_minute)
);

INSERT INTO bookings.hold_kind (code, name) VALUES ('member', 'Booked by a member') ON CONFLICT DO NOTHING;

-- Who booked it. The time is kept by an ordinary row in bookings.space_hold, so the rule about one use holds for it as well.
CREATE TABLE spaces.booking (
  id            uuid PRIMARY KEY,
  hold_id       uuid NOT NULL UNIQUE REFERENCES bookings.space_hold (id),
  person_id     uuid NOT NULL REFERENCES people.person (id),
  booked_by_id  uuid NOT NULL REFERENCES people.person (id),
  -- As it was agreed when it was booked. A later change of the settings does not move it.
  cancel_until  timestamptz NOT NULL,
  ended_at      timestamptz,
  ended_by      text CHECK (ended_by IN ('member', 'club')),
  reason        text,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((ended_at IS NULL) = (ended_by IS NULL))
);
CREATE INDEX space_booking_person ON spaces.booking (person_id);
CREATE INDEX space_booking_by ON spaces.booking (booked_by_id);

-- Whoever frees the room ends the booking with it, also the program from before, which knows of none.
CREATE FUNCTION spaces.hold_ends() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
BEGIN
  UPDATE spaces.booking SET ended_at = now(), ended_by = 'club' WHERE hold_id = NEW.id AND ended_at IS NULL;
  RETURN NULL;
END $$;
REVOKE ALL ON FUNCTION spaces.hold_ends() FROM PUBLIC;
CREATE TRIGGER hold_ends AFTER UPDATE OF removed_at ON bookings.space_hold FOR EACH ROW
  WHEN (OLD.removed_at IS NULL AND NEW.removed_at IS NOT NULL) EXECUTE FUNCTION spaces.hold_ends();
