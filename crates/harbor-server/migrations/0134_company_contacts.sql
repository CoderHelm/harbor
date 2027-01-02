-- Who speaks for a company, a school or a club, and who booked a rental for it. Only adds: the columns are empty or have a fixed value.
ALTER TABLE people.company ADD COLUMN sort text NOT NULL DEFAULT 'company' CONSTRAINT company_sort CHECK (sort IN ('company', 'school', 'club', 'public', 'other'));

CREATE TABLE people.company_contact (
  id          uuid PRIMARY KEY,
  company_id  uuid NOT NULL REFERENCES people.company (id),
  person_id   uuid NOT NULL REFERENCES people.person (id),
  roles       text[] NOT NULL CONSTRAINT contact_roles CHECK (roles <> '{}' AND roles <@ ARRAY['books', 'signs', 'bills', 'on_site']),
  ended_at    timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX contact_once ON people.company_contact (company_id, person_id) WHERE ended_at IS NULL;
-- bills go to one of them
CREATE UNIQUE INDEX contact_bills ON people.company_contact (company_id) WHERE ended_at IS NULL AND 'bills' = ANY (roles);
CREATE INDEX contact_person ON people.company_contact (person_id);

ALTER TABLE rentals.agreement
  -- the contact of a company who booked it and hears of it
  ADD COLUMN booked_by_id uuid REFERENCES people.person (id),
  -- the renter knows that the hold ends soon
  ADD COLUMN hold_told_at timestamptz;
CREATE FUNCTION rentals.books_for(company uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM people.company_contact WHERE company_id = company AND person_id = person AND ended_at IS NULL AND 'books' = ANY (roles))
$$;
CREATE INDEX agreement_booked_by ON rentals.agreement (booked_by_id) WHERE booked_by_id IS NOT NULL;
ANALYZE people.company (sort);
ANALYZE rentals.agreement;
