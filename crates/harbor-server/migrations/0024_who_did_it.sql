-- Who did what, to whom, where and why, so that it can be asked.

-- Where a line belongs. A person's own record belongs to their home club.
CREATE FUNCTION platform.club_of(subject_type text, subject_id uuid, person_id uuid) RETURNS uuid LANGUAGE sql STABLE AS $$
  SELECT coalesce(CASE $1
    WHEN 'club' THEN $2
    WHEN 'move' THEN (SELECT club_id FROM platform.move WHERE id = $2)
    WHEN 'membership' THEN (SELECT club_id FROM memberships.membership WHERE id = $2)
    WHEN 'price_increase' THEN (SELECT club_id FROM memberships.price_increase WHERE id = $2)
    WHEN 'session' THEN (SELECT club_id FROM bookings.session WHERE id = $2)
    WHEN 'booking' THEN (SELECT s.club_id FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE b.id = $2)
    WHEN 'pattern' THEN (SELECT club_id FROM bookings.pattern WHERE id = $2)
    WHEN 'season' THEN (SELECT club_id FROM bookings.season WHERE id = $2)
    WHEN 'offering' THEN (SELECT s.club_id FROM bookings.offering o JOIN bookings.season s ON s.id = o.season_id WHERE o.id = $2)
    WHEN 'enrolment' THEN (SELECT s.club_id FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id JOIN bookings.season s ON s.id = o.season_id WHERE e.id = $2)
    WHEN 'team' THEN (SELECT s.club_id FROM bookings.team t JOIN bookings.offering o ON o.id = t.offering_id JOIN bookings.season s ON s.id = o.season_id WHERE t.id = $2)
    WHEN 'space' THEN (SELECT club_id FROM bookings.space WHERE id = $2)
    WHEN 'space_hold' THEN (SELECT s.club_id FROM bookings.space_hold h JOIN bookings.space s ON s.id = h.space_id WHERE h.id = $2)
    WHEN 'rental_request' THEN (SELECT s.club_id FROM bookings.rental_request r JOIN bookings.space s ON s.id = r.space_id WHERE r.id = $2)
    WHEN 'activity' THEN (SELECT club_id FROM bookings.activity WHERE id = $2)
    WHEN 'account' THEN (SELECT club_id FROM billing.account WHERE id = $2)
    WHEN 'invoice' THEN (SELECT club_id FROM billing.invoice WHERE id = $2)
    WHEN 'payment' THEN (SELECT club_id FROM billing.payment WHERE id = $2)
    WHEN 'billing_run' THEN (SELECT club_id FROM billing.run WHERE id = $2)
    WHEN 'gift_card' THEN (SELECT club_id FROM billing.gift_card WHERE id = $2)
    WHEN 'deposit' THEN (SELECT club_id FROM billing.deposit WHERE id = $2)
    WHEN 'payout_line' THEN (SELECT a.club_id FROM billing.payout_line l JOIN billing.payout p ON p.id = l.payout_id JOIN billing.provider_account a ON a.id = p.provider_account_id WHERE l.id = $2)
    -- one who teaches at several clubs belongs to none of them
    WHEN 'instructor' THEN (SELECT (array_agg(club_id))[1] FROM bookings.instructor_club WHERE instructor_id = $2 HAVING count(*) = 1)
  END, (SELECT home_club_id FROM people.person WHERE id = $3))
$$;

-- Every column repeats what the line itself says, so that it says nothing the line does not.
ALTER TABLE platform.audit_log
  ADD COLUMN club_id uuid GENERATED ALWAYS AS (coalesce((after->>'club_id')::uuid, CASE WHEN subject_type = 'club' THEN subject_id END)) STORED,
  ADD COLUMN actor_kind text GENERATED ALWAYS AS (actor->>'kind') STORED,
  ADD COLUMN actor_id uuid GENERATED ALWAYS AS (CASE WHEN actor->>'id' ~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' THEN (actor->>'id')::uuid END) STORED,
  -- a second thing it is about, such as the class of a booking
  ADD COLUMN with_id uuid GENERATED ALWAYS AS ((after->>'with_id')::uuid) STORED,
  -- shared by the lines of one action on many. The one with a count stands for them all.
  ADD COLUMN part_of uuid GENERATED ALWAYS AS ((after->>'part_of')::uuid) STORED,
  ADD COLUMN stands_for int GENERATED ALWAYS AS (CASE WHEN after ? 'part_of' THEN (after->>'count')::int END) STORED,
  ADD COLUMN amount_minor bigint GENERATED ALWAYS AS (coalesce((after->>'amount_minor')::bigint, (after->>'price_minor')::bigint, (after->>'total_minor')::bigint)) STORED;

CREATE INDEX audit_log_heads ON platform.audit_log (occurred_at DESC, id DESC) WHERE part_of IS NULL OR stands_for IS NOT NULL;
CREATE INDEX audit_log_action ON platform.audit_log (action, occurred_at DESC, id DESC);
CREATE INDEX audit_log_actor ON platform.audit_log (actor_id, occurred_at DESC, id DESC) WHERE part_of IS NULL OR stands_for IS NOT NULL;
CREATE INDEX audit_log_actor_action ON platform.audit_log (actor_id, action, occurred_at DESC, id DESC);
CREATE INDEX audit_log_amount ON platform.audit_log (amount_minor) WHERE amount_minor IS NOT NULL;
CREATE INDEX audit_log_club ON platform.audit_log (club_id, occurred_at DESC, id DESC) WHERE part_of IS NULL OR stands_for IS NOT NULL;
CREATE INDEX audit_log_subject ON platform.audit_log (subject_id, occurred_at DESC);
CREATE INDEX audit_log_with ON platform.audit_log (with_id, occurred_at DESC) WHERE with_id IS NOT NULL;
CREATE INDEX audit_log_part ON platform.audit_log (part_of, occurred_at DESC, id DESC) WHERE part_of IS NOT NULL;

-- What a line says about a person, beside the line, so that it can go when the law says so and the line stays.
CREATE TABLE platform.audit_private (
  line_id    uuid PRIMARY KEY,
  -- without a link, since a database can be put back to a day before this person was in it
  person_id  uuid NOT NULL,
  -- someone else who is named in it
  with_id    uuid,
  -- The line holds the print of these values. Without the salt nobody can find them by trying.
  salt       text NOT NULL,
  before     jsonb,
  after      jsonb
);

CREATE FUNCTION platform.print_of(salt text, before jsonb, after jsonb) RETURNS text LANGUAGE sql IMMUTABLE AS $$
  SELECT encode(sha256(convert_to(jsonb_build_array(salt, before, after)::text, 'UTF8')), 'hex')
$$;
CREATE INDEX audit_private_person ON platform.audit_private (person_id);
CREATE INDEX audit_private_with ON platform.audit_private (with_id) WHERE with_id IS NOT NULL;

CREATE FUNCTION platform.only_forgotten() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' AND current_setting('harbor.forgetting', true) = 'yes' THEN
    RETURN NULL;
  END IF;
  RAISE EXCEPTION '%.% is only added to', TG_TABLE_SCHEMA, TG_TABLE_NAME;
END $$;
CREATE TRIGGER audit_private_only_forgotten BEFORE UPDATE OR DELETE OR TRUNCATE ON platform.audit_private
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_forgotten();

-- The one way anything leaves it: everything about one person who is erased. It runs as the owner of the table,
-- because the running program may not delete there.
CREATE FUNCTION platform.forget_in_log(who uuid) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
DECLARE gone bigint;
BEGIN
  PERFORM set_config('harbor.forgetting', 'yes', true);
  DELETE FROM platform.audit_private WHERE person_id = who OR with_id = who;
  GET DIAGNOSTICS gone = ROW_COUNT;
  PERFORM set_config('harbor.forgetting', '', true);
  RETURN gone;
END $$;

-- Who gave a role, and when.
ALTER TABLE platform.role_grant ADD COLUMN given_by jsonb, ADD COLUMN given_at timestamptz;
-- An update of the rows would ask for an administrator, and not every installation has one yet.
ALTER TABLE platform.role_grant ALTER COLUMN given_at TYPE timestamptz USING created_at;
ALTER TABLE platform.role_grant ALTER COLUMN given_at SET DEFAULT now(), ALTER COLUMN given_at SET NOT NULL;

-- How often the same was refused to the same caller in an hour. The line is written the first time only.
CREATE TABLE platform.refusal (
  caller_id  uuid NOT NULL,
  what       text NOT NULL,
  hour       timestamptz NOT NULL,
  line_id    uuid NOT NULL UNIQUE,
  times      int NOT NULL DEFAULT 1,
  last_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (caller_id, what, hour)
);

-- Someone is often asked about by their first name only.
CREATE INDEX person_first_name ON people.person (lower(first_name));

-- An event goes to other systems, so of an actor it carries the kind and the id, and the same of whoever stands behind it.
CREATE FUNCTION platform.only_ids(actor jsonb) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
  SELECT coalesce(jsonb_object_agg(a.key, CASE WHEN jsonb_typeof(a.value) = 'object' THEN
      (SELECT coalesce(jsonb_object_agg(b.key, b.value), '{}') FROM jsonb_each(a.value) b WHERE b.key IN ('kind', 'id') AND jsonb_typeof(b.value) = 'string')
    ELSE a.value END), '{}')
  FROM jsonb_each(CASE WHEN jsonb_typeof($1) = 'object' THEN $1 ELSE '{}' END) a
  WHERE (a.key IN ('kind', 'id') AND jsonb_typeof(a.value) = 'string') OR (a.key IN ('made_by', 'started_by') AND jsonb_typeof(a.value) = 'object')
$$;
CREATE FUNCTION platform.outbox_only_ids() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.actor := platform.only_ids(NEW.actor);
  RETURN NEW;
END $$;
CREATE TRIGGER outbox_only_ids BEFORE INSERT ON platform.outbox_event FOR EACH ROW EXECUTE FUNCTION platform.outbox_only_ids();
UPDATE platform.outbox_event SET actor = platform.only_ids(actor) WHERE actor IS DISTINCT FROM platform.only_ids(actor);
