-- How often a switch or a way back was begun again because its job was lost, and when it was begun last.
ALTER TABLE platform.move_turn ADD COLUMN taken_up smallint NOT NULL DEFAULT 0, ADD COLUMN begun_at timestamptz NOT NULL DEFAULT now();

-- Whether a person should look at it: it takes longer than it should, or Harbor could not come to its end.
CREATE FUNCTION platform.stands_still(t platform.move_turn) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT t.state IN ('switching', 'returning') AND (t.taken_up >= 3 OR t.failure IS NOT NULL OR t.begun_at < now() - interval '5 minutes')
$$;

-- Why a delivery that lies in the folder of this source could not be taken.
ALTER TABLE platform.feed ADD COLUMN not_taken text;
