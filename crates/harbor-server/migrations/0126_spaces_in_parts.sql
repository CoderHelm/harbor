-- A field, a rink or a hall can have parts. Whatever takes the whole takes every part it touches, and the other way round.
-- The rule on bookings.space_use stays as it is. A space without parts has no pieces, and nothing here writes a row for it.
CREATE SCHEMA spaces;

-- A space that is divided, drawn as a picture of squares. They are counted from 1, row by row.
CREATE TABLE spaces.floor (
  space_id  uuid PRIMARY KEY REFERENCES bookings.space (id),
  rows      smallint NOT NULL CONSTRAINT floor_size CHECK (rows BETWEEN 1 AND 12 AND across BETWEEN 1 AND 24),
  across    smallint NOT NULL
);

-- A part is a space of its own that covers some of the squares. It belongs to one floor.
CREATE TABLE spaces.part (
  space_id  uuid PRIMARY KEY REFERENCES bookings.space (id),
  floor_id  uuid NOT NULL REFERENCES spaces.floor (space_id),
  cells     smallint[] NOT NULL CONSTRAINT part_covers CHECK (cardinality(cells) > 0),
  CONSTRAINT part_of_another CHECK (space_id <> floor_id)
);
CREATE INDEX part_floor ON spaces.part (floor_id);

-- Worked out from the picture. Squares that the same parts cover are one piece. The whole takes every piece of its floor.
-- A piece has an id that no other database gives, so rows brought from one to another never meet.
CREATE TABLE spaces.piece (
  space_id  uuid NOT NULL REFERENCES bookings.space (id),
  piece_id  uuid NOT NULL,
  floor_id  uuid NOT NULL REFERENCES spaces.floor (space_id),
  PRIMARY KEY (space_id, piece_id)
);
CREATE INDEX piece_shared ON spaces.piece (piece_id, space_id);
CREATE INDEX piece_floor ON spaces.piece (floor_id);

-- A row for every piece that something takes. The rule has the name of the other one, which the program puts into words.
CREATE TABLE spaces.piece_use (
  source_id  uuid NOT NULL,
  piece_id   uuid NOT NULL,
  during     tstzrange NOT NULL,
  PRIMARY KEY (source_id, piece_id),
  CONSTRAINT space_in_one_use EXCLUDE USING gist (piece_id WITH =, during WITH &&)
);

CREATE FUNCTION spaces.use_fills() RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  was uuid;
  is_now uuid;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF OLD IS NOT DISTINCT FROM NEW THEN RETURN NULL; END IF;
  END IF;
  IF TG_OP <> 'INSERT' THEN was := OLD.space_id; END IF;
  IF TG_OP <> 'DELETE' THEN is_now := NEW.space_id; END IF;
  -- Before anything is read or written here. Nobody divides the floor while this goes on, and what follows sees its last division.
  PERFORM 1 FROM bookings.space WHERE id IN (was, is_now) ORDER BY id FOR SHARE;
  IF TG_OP <> 'INSERT' THEN DELETE FROM spaces.piece_use WHERE source_id = OLD.source_id; END IF;
  IF TG_OP <> 'DELETE' THEN
    IF NEW.live THEN
      INSERT INTO spaces.piece_use (source_id, piece_id, during)
        SELECT NEW.source_id, p.piece_id, NEW.during FROM spaces.piece p WHERE p.space_id = NEW.space_id ORDER BY p.piece_id;
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER use_fills AFTER INSERT OR UPDATE OR DELETE ON bookings.space_use FOR EACH ROW EXECUTE FUNCTION spaces.use_fills();

-- Says how a floor is divided, and is the only way to say it. `parts` is a list of {"space_id", "cells"}.
-- An empty list makes the floor one space again. A division under which two bookings ahead would meet is refused by the rule above.
CREATE FUNCTION spaces.divide(whole uuid, its_rows int, its_across int, parts jsonb) RETURNS void LANGUAGE plpgsql
  SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  touched uuid[];
BEGIN
  -- Bookings under way are waited for, and new ones wait for this.
  PERFORM 1 FROM bookings.space WHERE id = whole FOR UPDATE;
  SELECT array_agg(id) INTO touched FROM (SELECT whole UNION SELECT (p ->> 'space_id')::uuid FROM jsonb_array_elements(parts) p
    UNION SELECT space_id FROM spaces.part WHERE floor_id = whole) t (id);
  PERFORM 1 FROM bookings.space WHERE id = ANY (touched) ORDER BY id FOR UPDATE;
  IF (SELECT count(*) FROM bookings.space s JOIN bookings.space w ON w.id = whole AND w.club_id = s.club_id WHERE s.id = ANY (touched)) <> cardinality(touched) THEN
    RAISE EXCEPTION 'a part is a space of the same club' USING ERRCODE = 'check_violation', CONSTRAINT = 'part_of_club';
  END IF;
  IF EXISTS (SELECT 1 FROM spaces.part WHERE space_id = whole OR space_id = ANY (touched) AND floor_id <> whole)
    OR EXISTS (SELECT 1 FROM spaces.floor WHERE space_id = ANY (touched) AND space_id <> whole) THEN
    RAISE EXCEPTION 'a part belongs to one floor and has no parts' USING ERRCODE = 'check_violation', CONSTRAINT = 'part_of_one_floor';
  END IF;
  IF EXISTS (SELECT 1 FROM jsonb_array_elements(parts) p, jsonb_array_elements_text(p -> 'cells') c WHERE c::int NOT BETWEEN 1 AND its_rows * its_across) THEN
    RAISE EXCEPTION 'a square is not in the picture' USING ERRCODE = 'check_violation', CONSTRAINT = 'part_in_picture';
  END IF;

  DELETE FROM spaces.piece_use WHERE piece_id IN (SELECT piece_id FROM spaces.piece WHERE floor_id = whole);
  DELETE FROM spaces.piece WHERE floor_id = whole;
  DELETE FROM spaces.part WHERE floor_id = whole;
  IF jsonb_array_length(parts) = 0 THEN
    DELETE FROM spaces.floor WHERE space_id = whole;
  ELSE
    INSERT INTO spaces.floor (space_id, rows, across) VALUES (whole, its_rows, its_across)
      ON CONFLICT (space_id) DO UPDATE SET rows = excluded.rows, across = excluded.across;
    INSERT INTO spaces.part (space_id, floor_id, cells) SELECT (p ->> 'space_id')::uuid, whole,
        coalesce((SELECT array_agg(DISTINCT c::smallint ORDER BY c::smallint) FROM jsonb_array_elements_text(p -> 'cells') c), '{}') FROM jsonb_array_elements(parts) p;
    WITH square AS (SELECT cell, array_agg(space_id ORDER BY space_id) AS covered_by FROM spaces.part, unnest(cells) cell WHERE floor_id = whole GROUP BY cell),
      piece AS MATERIALIZED (SELECT covered_by, gen_random_uuid() AS id FROM square GROUP BY covered_by)
    INSERT INTO spaces.piece (space_id, piece_id, floor_id) SELECT s, piece.id, whole FROM piece, unnest(covered_by || whole) s;
    -- What is over stays without rows. When it is moved to a day ahead, the trigger above gives it some.
    INSERT INTO spaces.piece_use (source_id, piece_id, during) SELECT u.source_id, p.piece_id, u.during
      FROM spaces.piece p JOIN bookings.space_use u ON u.space_id = p.space_id WHERE p.floor_id = whole AND u.live AND (upper_inf(u.during) OR upper(u.during) > now());
  END IF;
  UPDATE bookings.space SET version = version + 1, updated_at = now() WHERE id = ANY (touched);
END $$;

-- This space and every other that shares a piece with it.
CREATE FUNCTION spaces.touching(space uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT space UNION SELECT b.space_id FROM spaces.piece a JOIN spaces.piece b ON b.piece_id = a.piece_id WHERE a.space_id = space
$$;

-- Nobody may call these but the program, and nobody writes to the tables but the two above.
REVOKE ALL ON FUNCTION spaces.use_fills(), spaces.divide(uuid, int, int, jsonb), spaces.touching(uuid) FROM PUBLIC;
