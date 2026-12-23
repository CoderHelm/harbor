-- How to reach a member, and whom to call when something happens to them.

-- What staff wrote down about how this person likes to be reached.
ALTER TABLE people.person ADD COLUMN contact_by text CHECK (contact_by IN ('email', 'phone', 'text'));

COMMENT ON COLUMN people.person_contact.value IS
  'A phone here is what somebody wrote down. Nobody has shown that it is theirs, so it never signs anybody in, never gives an account back and never gets a link that opens or pays something.';

-- Somebody else, who gave Harbor nothing themselves. So there is no more here than a call needs, it is not searched, and a
-- row that is no longer right is deleted.
CREATE TABLE people.emergency_contact (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  name        text NOT NULL CHECK (name <> ''),
  -- what they are to the member, such as mother or neighbor
  relation    text,
  phone       text NOT NULL CHECK (phone <> ''),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX emergency_contact_person ON people.emergency_contact (person_id);
CREATE TRIGGER emergency_contact_run_by BEFORE INSERT OR UPDATE ON people.emergency_contact FOR EACH ROW EXECUTE FUNCTION platform.guard_person('people');
