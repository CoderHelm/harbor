-- A person said until which day another system had billed a membership. One row for each time it was said, and the newest counts.
-- It is saved together with the day, so that an import can tell it from a day that came in a file.
CREATE TABLE memberships.billed_through_said (
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  through       date NOT NULL,
  said_by       jsonb NOT NULL,
  said_at       timestamptz NOT NULL DEFAULT now(),
  reason        text NOT NULL CHECK (trim(reason) <> ''),
  PRIMARY KEY (membership_id, said_at)
);
CREATE TRIGGER billed_through_said_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON memberships.billed_through_said
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
