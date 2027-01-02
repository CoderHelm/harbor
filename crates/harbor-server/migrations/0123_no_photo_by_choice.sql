-- Somebody does not want a photo of them, or a parent does not want one of their child. No reason is asked and none is kept.
CREATE TABLE people.photo_refusal (
  person_id  uuid PRIMARY KEY REFERENCES people.person (id),
  -- said for a child, so it ends when they are an adult and can say it themselves
  by_parent  boolean NOT NULL,
  actor      jsonb NOT NULL,
  said_at    timestamptz NOT NULL DEFAULT now()
);
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON people.photo_refusal
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('person_id');

-- The refusals that hold now.
CREATE VIEW people.no_photo AS
  SELECT r.person_id, r.by_parent, r.actor, r.said_at FROM people.photo_refusal r
  WHERE NOT r.by_parent OR NOT (SELECT a.adult FROM people.adult_now a WHERE a.person_id = r.person_id);
