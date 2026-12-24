-- Packs of sessions: sold at the desk or brought over, good at one club, some or all, and every session accounted for.

ALTER TABLE bookings.pack
  -- where it was bought, whose current system may still run it
  ADD COLUMN club_id       uuid REFERENCES platform.club (id),
  ADD COLUMN every_club    boolean NOT NULL DEFAULT true,
  -- others in the household may use it too
  ADD COLUMN shared        boolean NOT NULL DEFAULT false,
  ADD COLUMN bought_on     date,
  -- what was sold, as it was published then
  ADD COLUMN product_id    uuid REFERENCES catalog.item (id),
  ADD COLUMN version_id    uuid REFERENCES catalog.version (id),
  ADD COLUMN sale_line_id  uuid UNIQUE REFERENCES desk.sale_line (id),
  ADD COLUMN source        text NOT NULL DEFAULT 'before' CHECK (source IN ('before', 'sale', 'import')),
  ADD COLUMN made_by       jsonb NOT NULL DEFAULT '{"kind": "harbor", "name": "Harbor"}',
  -- given back or ended by a person. What was used stays in its history
  ADD COLUMN ended_on      date,
  -- the last day somebody was told about
  ADD COLUMN told_of       date,
  ADD COLUMN version       int NOT NULL DEFAULT 1,
  ADD COLUMN updated_at    timestamptz NOT NULL DEFAULT now(),
  ADD CHECK ((source = 'sale') = (sale_line_id IS NOT NULL)),
  ADD CHECK (source <> 'sale' OR (club_id IS NOT NULL AND product_id IS NOT NULL AND version_id IS NOT NULL)),
  ADD CHECK (every_club OR club_id IS NOT NULL);
CREATE INDEX pack_bought_at ON bookings.pack (club_id, id);
CREATE INDEX pack_ends ON bookings.pack (expires_on, id) WHERE ended_on IS NULL AND used < sessions AND expires_on IS NOT NULL;
CREATE INDEX booking_pack ON bookings.booking (pack_id) WHERE pack_id IS NOT NULL;

-- The other clubs of a pack that is not good at every club.
CREATE TABLE bookings.pack_club (
  id          uuid PRIMARY KEY,
  pack_id     uuid NOT NULL REFERENCES bookings.pack (id),
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT pack_club_once UNIQUE (pack_id, club_id)
);

-- What the sessions of a published pack are for.
CREATE TABLE bookings.pack_covers (
  product_id   uuid PRIMARY KEY REFERENCES catalog.item (id),
  entitlement  text NOT NULL REFERENCES bookings.entitlement (code),
  version      int NOT NULL DEFAULT 1,
  updated_at   timestamptz NOT NULL DEFAULT now()
);

-- Everything that ever happened to the sessions of a pack. A line is never changed or removed.
CREATE TABLE bookings.pack_line (
  number        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  pack_id       uuid NOT NULL REFERENCES bookings.pack (id),
  kind          text NOT NULL CHECK (kind IN ('before', 'bought', 'brought', 'followed', 'taken', 'given_back', 'added', 'taken_away', 'end_moved', 'returned', 'ended')),
  -- how many sessions the pack has more or fewer, and how many more or fewer are used
  sessions      int NOT NULL DEFAULT 0,
  used          int NOT NULL DEFAULT 0,
  -- empty once the booking is erased. The line and its numbers stay
  booking_id    uuid REFERENCES bookings.booking (id) ON DELETE SET NULL,
  sale_line_id  uuid REFERENCES desk.sale_line (id),
  ends_was      date,
  ends_now      date,
  reason        text,
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (booking_id IS NULL OR kind IN ('taken', 'given_back')),
  CHECK (kind <> 'taken' OR (sessions, used) = (0, 1)),
  CHECK (kind <> 'given_back' OR (sessions, used) = (0, -1)),
  CHECK (kind <> 'added' OR (sessions > 0 AND used = 0)),
  CHECK (kind <> 'taken_away' OR (sessions < 0 AND used = 0)),
  CHECK (kind NOT IN ('end_moved', 'returned', 'ended') OR (sessions, used) = (0, 0)),
  CHECK (kind NOT IN ('added', 'taken_away', 'end_moved', 'returned', 'ended') OR btrim(coalesce(reason, '')) <> '')
);
CREATE INDEX pack_line_pack ON bookings.pack_line (pack_id, number);
CREATE INDEX pack_line_booking ON bookings.pack_line (booking_id) WHERE booking_id IS NOT NULL;

-- A new line about a session names its booking.
CREATE FUNCTION bookings.pack_line_names_booking() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'a session of pack % is taken or given back without a booking', NEW.pack_id USING ERRCODE = 'check_violation', CONSTRAINT = 'pack_line_names_booking';
END $$;
CREATE TRIGGER pack_line_names_booking BEFORE INSERT ON bookings.pack_line FOR EACH ROW
  WHEN (NEW.kind IN ('taken', 'given_back') AND NEW.booking_id IS NULL) EXECUTE FUNCTION bookings.pack_line_names_booking();

INSERT INTO bookings.pack_line (pack_id, kind, sessions, used, ends_now, actor, created_at)
  SELECT id, 'before', sessions, used, expires_on, made_by, created_at FROM bookings.pack ORDER BY created_at, id;

-- The first line comes with the pack.
CREATE FUNCTION bookings.pack_begins() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO bookings.pack_line (pack_id, kind, sessions, used, sale_line_id, ends_now, actor)
    VALUES (NEW.id, CASE NEW.source WHEN 'sale' THEN 'bought' WHEN 'import' THEN 'brought' ELSE 'before' END, NEW.sessions, NEW.used, NEW.sale_line_id, NEW.expires_on, NEW.made_by);
  RETURN NULL;
END $$;
CREATE TRIGGER pack_begins AFTER INSERT ON bookings.pack FOR EACH ROW EXECUTE FUNCTION bookings.pack_begins();

-- The release before counts what is used and writes no lines. It says on the booking whether that holds a session,
-- so the lines follow from there.
CREATE FUNCTION bookings.pack_lines_of_bookings(which uuid) RETURNS void LANGUAGE sql AS $$
  INSERT INTO bookings.pack_line (pack_id, kind, used, booking_id, actor)
    SELECT which, CASE WHEN b.pack_used THEN 'taken' ELSE 'given_back' END, b.pack_used::int - l.used, b.id, '{"kind": "harbor", "name": "Harbor"}'
    FROM bookings.booking b CROSS JOIN LATERAL (SELECT coalesce(sum(used), 0)::int AS used FROM bookings.pack_line WHERE booking_id = b.id AND pack_id = which) l
    WHERE b.pack_id = which AND abs(b.pack_used::int - l.used) = 1 ORDER BY b.id
$$;

-- The numbers of a pack are what its lines come to, whoever wrote either.
CREATE FUNCTION bookings.pack_differs(which uuid) RETURNS boolean LANGUAGE sql VOLATILE AS $$
  SELECT EXISTS (SELECT 1 FROM bookings.pack p CROSS JOIN LATERAL (SELECT coalesce(sum(l.sessions), 0) AS sessions, coalesce(sum(l.used), 0) AS used
    FROM bookings.pack_line l WHERE l.pack_id = p.id) l WHERE p.id = which AND (p.sessions, p.used) IS DISTINCT FROM (l.sessions, l.used))
$$;
CREATE FUNCTION bookings.pack_adds_up() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r jsonb := to_jsonb(CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END); which uuid;
BEGIN
  which := coalesce(r ->> 'pack_id', r ->> 'id')::uuid;
  IF bookings.pack_differs(which) THEN
    PERFORM bookings.pack_lines_of_bookings(which);
  END IF;
  IF bookings.pack_differs(which) THEN
    RAISE EXCEPTION 'pack % is not what its lines come to', which USING ERRCODE = 'check_violation', CONSTRAINT = 'pack_adds_up';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER pack_adds_up AFTER INSERT OR UPDATE OF sessions, used ON bookings.pack DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION bookings.pack_adds_up();
CREATE CONSTRAINT TRIGGER pack_adds_up AFTER INSERT OR UPDATE OR DELETE ON bookings.pack_line DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION bookings.pack_adds_up();

-- Who runs a pack: whoever runs the memberships of the club it was bought at.
CREATE FUNCTION bookings.pack_runner(club uuid, person uuid) RETURNS text LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN club IS NULL THEN platform.person_runner(person, 'memberships') ELSE platform.runner(club, 'memberships', person) END
$$;
CREATE FUNCTION bookings.guard_pack() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM platform.steady();
  IF TG_TABLE_NAME = 'pack' THEN
    PERFORM platform.guard(bookings.pack_runner(NEW.club_id, NEW.person_id), 'memberships');
    IF TG_OP = 'UPDATE' AND NEW.club_id IS DISTINCT FROM OLD.club_id THEN
      PERFORM platform.guard(bookings.pack_runner(OLD.club_id, OLD.person_id), 'memberships');
    END IF;
  ELSE
    PERFORM platform.guard(bookings.pack_runner(p.club_id, p.person_id), 'memberships') FROM bookings.pack p WHERE p.id = NEW.pack_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER run_by BEFORE INSERT OR UPDATE ON bookings.pack FOR EACH ROW EXECUTE FUNCTION bookings.guard_pack();
CREATE TRIGGER run_by BEFORE INSERT OR UPDATE ON bookings.pack_club FOR EACH ROW EXECUTE FUNCTION bookings.guard_pack();

-- A line of a sale is something from the shelf, or a published product with the account its price goes to.
ALTER TABLE desk.sale_line
  ADD COLUMN product_id uuid REFERENCES catalog.item (id),
  ADD COLUMN income text REFERENCES billing.ledger_account (code),
  ADD CHECK (product_id IS NULL OR item_id = product_id),
  ADD CONSTRAINT sale_line_income CHECK ((product_id IS NULL) = (income IS NULL)),
  ADD CHECK (product_id IS NULL OR quantity = 1);
-- Every line names an item, as the release before expects. The item of a product is on no shelf and is not counted.
CREATE FUNCTION desk.item_of_product() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO desk.item (id, name, counted, retired_at) VALUES (NEW.product_id, NEW.name, false, now()) ON CONFLICT (id) DO NOTHING;
  NEW.item_id := NEW.product_id;
  RETURN NEW;
END $$;
CREATE TRIGGER item_of_product BEFORE INSERT ON desk.sale_line FOR EACH ROW WHEN (NEW.product_id IS NOT NULL) EXECUTE FUNCTION desk.item_of_product();
CREATE FUNCTION desk.product_on_no_shelf() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM catalog.item WHERE id = NEW.item_id) THEN
    RAISE EXCEPTION 'a published product is not put on a shelf' USING ERRCODE = 'check_violation', CONSTRAINT = 'product_on_no_shelf';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER product_on_no_shelf BEFORE INSERT ON desk.item_club FOR EACH ROW EXECUTE FUNCTION desk.product_on_no_shelf();

-- A return is worked out like its sale. A program that does not know how is refused.
CREATE FUNCTION desk.return_is_alike() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM desk.sale_line WHERE id = NEW.returns_line_id AND (product_id, income) IS DISTINCT FROM (NEW.product_id, NEW.income)) THEN
    RAISE EXCEPTION 'line % is returned in another way than it was sold', NEW.returns_line_id USING ERRCODE = 'check_violation', CONSTRAINT = 'return_is_alike';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER return_is_alike BEFORE INSERT ON desk.sale_line FOR EACH ROW WHEN (NEW.returns_line_id IS NOT NULL) EXECUTE FUNCTION desk.return_is_alike();

-- What was sold is there, and what was given back has ended.
CREATE FUNCTION desk.sold_product_is_there() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM bookings.pack WHERE sale_line_id = coalesce(NEW.returns_line_id, NEW.id) AND (NEW.returns_line_id IS NULL OR ended_on IS NOT NULL)) THEN
    RAISE EXCEPTION 'line % sells or takes back a pack that is not so', NEW.id USING ERRCODE = 'check_violation', CONSTRAINT = 'sold_product_is_there';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER sold_product_is_there AFTER INSERT ON desk.sale_line DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW WHEN (NEW.product_id IS NOT NULL) EXECUTE FUNCTION desk.sold_product_is_there();

-- Somebody belongs to a club too when their pack was bought there, and while it can be used there.
CREATE OR REPLACE FUNCTION people.at_clubs(who uuid, clubs uuid[]) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT clubs IS NULL
    OR EXISTS (SELECT 1 FROM people.person WHERE id = who AND home_club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM billing.account WHERE person_id = who AND club_id = ANY(clubs))
    OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         WHERE mp.person_id = who AND (m.club_id = ANY(clubs)
           OR (m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= (SELECT min((now() AT TIME ZONE c.time_zone)::date) FROM platform.club c)) AND EXISTS (SELECT 1 FROM catalog.plan_reach r WHERE r.plan_id = m.plan_id AND (r.clubs = '{}' OR r.clubs && at_clubs.clubs)))))
    OR EXISTS (SELECT 1 FROM bookings.pack p WHERE p.person_id = who AND (p.club_id = ANY(clubs)
         OR (p.ended_on IS NULL AND p.used < p.sessions AND (p.expires_on IS NULL OR p.expires_on >= platform.today(p.club_id)) AND cardinality(clubs) > 0
           AND ((p.every_club AND p.source <> 'before') OR EXISTS (SELECT 1 FROM bookings.pack_club k WHERE k.pack_id = p.id AND k.club_id = ANY(clubs))))))
$$;
CREATE OR REPLACE FUNCTION platform.club_people(club uuid) RETURNS TABLE (person_id uuid) LANGUAGE sql STABLE AS $$
  SELECT id FROM people.person WHERE home_club_id = club
  UNION SELECT a.person_id FROM billing.account a WHERE a.club_id = club AND a.person_id IS NOT NULL
  UNION SELECT p.person_id FROM memberships.membership_person p JOIN memberships.membership m ON m.id = p.membership_id WHERE m.club_id = club
  UNION SELECT k.person_id FROM bookings.pack k WHERE k.club_id = club
$$;
