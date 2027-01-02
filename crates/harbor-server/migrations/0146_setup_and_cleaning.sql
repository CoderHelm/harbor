-- Minutes a room is kept free around what is in it: to set it up before, and to clear it after.
-- They only add to what `turnover_minutes` of a class does already. With 0, every row below is what it was.
ALTER TABLE bookings.space
  ADD COLUMN setup_minutes    int NOT NULL DEFAULT 0 CONSTRAINT space_setup CHECK (setup_minutes BETWEEN 0 AND 240),
  ADD COLUMN clearing_minutes int NOT NULL DEFAULT 0 CONSTRAINT space_clearing CHECK (clearing_minutes BETWEEN 0 AND 240);

-- What a class or a closure was made with. It keeps that when the room's minutes change later.
ALTER TABLE bookings.session ADD COLUMN setup_minutes int NOT NULL DEFAULT 0;
-- The classes there are have 0. Nobody needs to wait while they are read.
ALTER TABLE bookings.session ADD CONSTRAINT session_setup CHECK (setup_minutes BETWEEN 0 AND 240) NOT VALID;
ALTER TABLE bookings.space_hold
  ADD COLUMN setup_minutes    int NOT NULL DEFAULT 0 CONSTRAINT hold_setup CHECK (setup_minutes BETWEEN 0 AND 240),
  ADD COLUMN turnover_minutes int NOT NULL DEFAULT 0 CONSTRAINT hold_turnover CHECK (turnover_minutes BETWEEN 0 AND 240);

-- Empty is what the room and the activity ask for, on every date it makes.
ALTER TABLE bookings.pattern
  ADD COLUMN setup_minutes    int CONSTRAINT pattern_setup CHECK (setup_minutes BETWEEN 0 AND 240),
  ADD COLUMN turnover_minutes int CONSTRAINT pattern_turnover CHECK (turnover_minutes BETWEEN 0 AND 240);

CREATE OR REPLACE FUNCTION bookings.session_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.space_id IS NOT NULL THEN
    INSERT INTO bookings.space_use VALUES (NEW.id, NEW.space_id,
      tstzrange(NEW.starts_at - make_interval(mins => NEW.setup_minutes), NEW.ends_at + make_interval(mins => NEW.turnover_minutes)), NEW.state <> 'cancelled')
    ON CONFLICT (source_id) DO UPDATE SET space_id = excluded.space_id, during = excluded.during, live = excluded.live;
  ELSE
    UPDATE bookings.space_use SET live = false WHERE source_id = NEW.id;
  END IF;
  UPDATE bookings.instructor_use u SET during = tstzrange(NEW.starts_at, NEW.ends_at), live = NEW.state <> 'cancelled'
    FROM bookings.session_staff s WHERE s.session_id = NEW.id AND s.removed_at IS NULL AND u.source_id = s.id;
  RETURN NULL;
END $$;
CREATE OR REPLACE TRIGGER session_fills AFTER INSERT OR UPDATE OF space_id, starts_at, ends_at, setup_minutes, turnover_minutes, state ON bookings.session
  FOR EACH ROW EXECUTE FUNCTION bookings.session_fills();

CREATE OR REPLACE FUNCTION bookings.hold_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.space_use VALUES (NEW.id, NEW.space_id,
    tstzrange(NEW.starts_at - make_interval(mins => NEW.setup_minutes), NEW.ends_at + make_interval(mins => NEW.turnover_minutes)), NEW.removed_at IS NULL)
  ON CONFLICT (source_id) DO UPDATE SET space_id = excluded.space_id, during = excluded.during, live = excluded.live;
  RETURN NULL;
END $$;
