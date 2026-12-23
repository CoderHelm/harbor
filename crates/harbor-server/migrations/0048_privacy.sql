-- What a club needs to answer people about their data. docs/spec/19-privacy.md says why.

-- A copy for a person: which notes were left out because they name another person, and who got it for a child.
ALTER TABLE platform.export ADD COLUMN left_out text[] NOT NULL DEFAULT '{}', ADD COLUMN given_to uuid REFERENCES people.person (id);
