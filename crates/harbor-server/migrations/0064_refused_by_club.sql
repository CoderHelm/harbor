-- A refused row holds up the clubs it is about, and every club of its source when that cannot be told.

ALTER TABLE platform.import_problem
  -- The clubs by their ids in the files. A first import has none in Harbor yet. NULL when it cannot be told.
  ADD COLUMN club_keys text[] CHECK (cardinality(club_keys) > 0),
  -- The same sentence for every row with this mistake, when the message names a value of its own.
  ADD COLUMN kind text,
  ADD COLUMN value text;

-- More rows were refused than are listed.
ALTER TABLE platform.import_batch ADD COLUMN more_refused boolean NOT NULL DEFAULT false;
UPDATE platform.import_batch b SET more_refused = true
  WHERE (SELECT count(*) FROM platform.import_problem p WHERE p.batch_id = b.id) >= 10000;

-- The sentences a reason was given for: about rows of the move's own club, and about rows of no club that
-- can be told. A reason without either counts for its sentence at every club of the source.
ALTER TABLE platform.move_reason ADD COLUMN seen text[], ADD COLUMN seen_everywhere text[],
  ADD CHECK ((seen IS NULL) = (seen_everywhere IS NULL));

-- The clubs that ids from a source's files stand for. NULL when any of them cannot be told, which means every club.
CREATE FUNCTION platform.clubs_of(from_source text, keys text[]) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN count(*) > 0 AND count(*) = count(found.id) THEN array_agg(DISTINCT found.id) END
  FROM unnest(keys) k(key) LEFT JOIN LATERAL (
    SELECT r.target_id AS id FROM platform.import_record r WHERE r.source = from_source AND r.file = 'clubs' AND r.source_key = k.key
    UNION ALL SELECT c.id FROM platform.club c WHERE c.id::text = k.key LIMIT 1) found ON true
$$;
