-- A screen at the entrance that nobody is signed in at. It sends a scan and hears whether that person may come in.
INSERT INTO access.machine_kind VALUES ('screen', 'Screen at the entrance');

-- Its key is kept apart from the keys of desks and doors, which may also read who comes in, so that nothing takes one for the other.
ALTER TABLE access.machine
  ADD COLUMN screen_key_hash text UNIQUE,
  ADD CONSTRAINT machine_key_of_its_kind CHECK (CASE kind WHEN 'screen' THEN key_hash IS NULL ELSE screen_key_hash IS NULL END);
