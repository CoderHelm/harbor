-- A coach who is away stays on their classes until somebody else takes them, so an absence can always be saved.

ALTER TABLE bookings.instructor_use DROP CONSTRAINT instructor_in_one_place;
ALTER TABLE bookings.instructor_use ADD COLUMN teaches boolean NOT NULL DEFAULT true;
UPDATE bookings.instructor_use u SET teaches = false FROM bookings.instructor_away a WHERE a.id = u.source_id;
ALTER TABLE bookings.instructor_use ADD CONSTRAINT instructor_in_one_place EXCLUDE USING gist (instructor_id WITH =, during WITH &&) WHERE (live AND teaches);
CREATE INDEX instructor_use_away ON bookings.instructor_use USING gist (instructor_id, during) WHERE (live AND NOT teaches);

CREATE OR REPLACE FUNCTION bookings.away_fills() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.instructor_use (source_id, instructor_id, during, live, teaches)
  VALUES (NEW.id, NEW.instructor_id, tstzrange(NEW.starts_at, NEW.ends_at), NEW.ended_at IS NULL, false)
  ON CONFLICT (source_id) DO UPDATE SET instructor_id = excluded.instructor_id, during = excluded.during, live = excluded.live;
  RETURN NULL;
END $$;

CREATE INDEX instructor_away_now ON bookings.instructor_away (instructor_id, ends_at) WHERE ended_at IS NULL;

-- Away for a class. An absence written down after the class began says nothing about it, so nobody loses pay for what they taught.
CREATE FUNCTION bookings.is_away(who uuid, class_starts timestamptz, class_ends timestamptz) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM bookings.instructor_away w WHERE w.instructor_id = who AND w.ended_at IS NULL
    AND w.starts_at < class_ends AND w.ends_at > class_starts AND w.created_at <= class_starts)
$$;

CREATE FUNCTION bookings.signs_in(who uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM bookings.instructor i JOIN platform.staff_user u ON u.id = i.staff_user_id WHERE i.id = who AND u.disabled_at IS NULL)
$$;

-- Empty when nobody was on the class yet.
ALTER TABLE bookings.cover_request ALTER COLUMN staff_id DROP NOT NULL;
-- Whoever asked chose to tell those it is offered to.
ALTER TABLE bookings.cover_request ADD COLUMN told boolean NOT NULL DEFAULT false;
CREATE UNIQUE INDEX cover_request_once_without ON bookings.cover_request (session_id) WHERE state = 'open' AND staff_id IS NULL;

-- Who was asked by name. No rows means everybody at the club who is qualified and free.
CREATE TABLE bookings.cover_asked (
  request_id     uuid NOT NULL REFERENCES bookings.cover_request (id),
  instructor_id  uuid NOT NULL REFERENCES bookings.instructor (id),
  PRIMARY KEY (request_id, instructor_id)
);

UPDATE platform.role SET permissions = array_append(permissions, 'schedule.away'),
    about = replace(about, 'checks people in and takes cover.', 'checks people in, takes cover and says when they are away.'), version = version + 1, updated_at = now()
  WHERE name = 'Coach' AND 'schedule.own' = ANY (permissions) AND NOT 'schedule.away' = ANY (permissions);

-- Somebody asked by name may take a class at a club where they do not work.
CREATE FUNCTION bookings.was_asked(request uuid, at_club uuid, who uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN EXISTS (SELECT 1 FROM bookings.cover_asked WHERE request_id = request)
    THEN EXISTS (SELECT 1 FROM bookings.cover_asked WHERE request_id = request AND instructor_id = who)
    ELSE EXISTS (SELECT 1 FROM bookings.instructor_club WHERE instructor_id = who AND club_id = at_club AND live) END
$$;
CREATE INDEX cover_request_open ON bookings.cover_request (session_id) WHERE state = 'open';
