-- Which install this database belongs to, as a fingerprint. Empty until a server that knows its own has looked. `older` is true for a
-- database that had clubs before it could say so. One made from a snapshot of such a database was put back.
-- `mark` is a random id that stands in the folder of files as well, so a database and a folder that do not belong together are found.
CREATE TABLE billing.home (
  one     boolean PRIMARY KEY DEFAULT true CHECK (one),
  install text,
  mark    uuid,
  older   boolean NOT NULL
);
INSERT INTO billing.home (older) SELECT EXISTS (SELECT 1 FROM platform.club);

-- The database was put back to an earlier state. While `resumed_at` is empty, Harbor charges nobody by itself.
CREATE TABLE billing.put_back (
  id          uuid PRIMARY KEY,
  -- `older` when Harbor's files hold a payment or run that is not here, `elsewhere` when the database came to another install, and
  -- `restored` when somebody said so with a command. `files` when the files of this database are not where Harbor looked.
  why         text NOT NULL CHECK (why IN ('older', 'elsewhere', 'restored', 'files')),
  looked_in   text CHECK ((looked_in IS NOT NULL) = (why = 'files')),
  found_at    timestamptz NOT NULL DEFAULT now(),
  -- The newest payment that was here then. What came after it may be missing.
  knows_until timestamptz,
  resumed_at  timestamptz,
  resumed_by  jsonb,
  CHECK ((resumed_at IS NULL) = (resumed_by IS NULL))
);
CREATE UNIQUE INDEX put_back_now ON billing.put_back ((true)) WHERE resumed_at IS NULL;

CREATE FUNCTION billing.is_put_back() RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT EXISTS (SELECT 1 FROM billing.put_back WHERE resumed_at IS NULL) $$;

-- Whether Harbor's files hold what was asked for beside the runs of a club.
ALTER TABLE billing.on_record ADD COLUMN asked_kept boolean NOT NULL DEFAULT false;
