-- Who did what, to whom and why, found in a log of any length.

-- The id in a text that may hold anything.
CREATE FUNCTION platform.as_id(said text) RETURNS uuid LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT CASE WHEN said ~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$' THEN said::uuid END
$$;

-- Where a line belongs when it does not say so itself. What is about a person belongs to their home club.
CREATE FUNCTION platform.club_of(subject_type text, subject_id uuid, person_id uuid) RETURNS uuid LANGUAGE plpgsql STABLE AS $$
DECLARE club uuid;
BEGIN
  CASE $1
    WHEN 'club' THEN RETURN $2;
    WHEN 'move' THEN SELECT x.club_id INTO club FROM platform.move x WHERE x.id = $2;
    WHEN 'membership' THEN SELECT x.club_id INTO club FROM memberships.membership x WHERE x.id = $2;
    WHEN 'price_increase' THEN SELECT x.club_id INTO club FROM memberships.price_increase x WHERE x.id = $2;
    WHEN 'session' THEN SELECT x.club_id INTO club FROM bookings.session x WHERE x.id = $2;
    WHEN 'booking' THEN SELECT s.club_id INTO club FROM bookings.booking x JOIN bookings.session s ON s.id = x.session_id WHERE x.id = $2;
    WHEN 'pattern' THEN SELECT x.club_id INTO club FROM bookings.pattern x WHERE x.id = $2;
    WHEN 'season' THEN SELECT x.club_id INTO club FROM bookings.season x WHERE x.id = $2;
    WHEN 'offering' THEN SELECT s.club_id INTO club FROM bookings.offering x JOIN bookings.season s ON s.id = x.season_id WHERE x.id = $2;
    WHEN 'enrolment' THEN SELECT s.club_id INTO club FROM bookings.enrolment x JOIN bookings.offering o ON o.id = x.offering_id JOIN bookings.season s ON s.id = o.season_id WHERE x.id = $2;
    WHEN 'team' THEN SELECT s.club_id INTO club FROM bookings.team x JOIN bookings.offering o ON o.id = x.offering_id JOIN bookings.season s ON s.id = o.season_id WHERE x.id = $2;
    WHEN 'space' THEN SELECT x.club_id INTO club FROM bookings.space x WHERE x.id = $2;
    WHEN 'space_hold' THEN SELECT s.club_id INTO club FROM bookings.space_hold x JOIN bookings.space s ON s.id = x.space_id WHERE x.id = $2;
    WHEN 'rental_request' THEN SELECT s.club_id INTO club FROM bookings.rental_request x JOIN bookings.space s ON s.id = x.space_id WHERE x.id = $2;
    WHEN 'activity' THEN SELECT x.club_id INTO club FROM bookings.activity x WHERE x.id = $2;
    WHEN 'account' THEN SELECT x.club_id INTO club FROM billing.account x WHERE x.id = $2;
    WHEN 'invoice' THEN SELECT x.club_id INTO club FROM billing.invoice x WHERE x.id = $2;
    WHEN 'payment' THEN SELECT x.club_id INTO club FROM billing.payment x WHERE x.id = $2;
    WHEN 'billing_run' THEN SELECT x.club_id INTO club FROM billing.run x WHERE x.id = $2;
    WHEN 'gift_card' THEN SELECT x.club_id INTO club FROM billing.gift_card x WHERE x.id = $2;
    WHEN 'deposit' THEN SELECT x.club_id INTO club FROM billing.deposit x WHERE x.id = $2;
    WHEN 'drawer' THEN SELECT x.club_id INTO club FROM desk.drawer x WHERE x.id = $2;
    ELSE NULL;
  END CASE;
  IF club IS NULL AND $3 IS NOT NULL THEN
    SELECT p.home_club_id INTO club FROM people.person p WHERE p.id = $3;
  END IF;
  RETURN club;
END $$;

ALTER TABLE platform.audit_log ADD COLUMN club_id uuid;

CREATE FUNCTION platform.audit_club() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  NEW.club_id := coalesce(NEW.club_id, platform.as_id(NEW.after->>'club_id'), platform.club_of(NEW.subject_type, NEW.subject_id, NEW.person_id));
  RETURN NEW;
END $$;
CREATE TRIGGER audit_log_club BEFORE INSERT ON platform.audit_log FOR EACH ROW EXECUTE FUNCTION platform.audit_club();

-- One line stands for an action on many. The lines of each of them are found by what they share.
CREATE FUNCTION platform.in_another_line(action text, part_of text) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT part_of IS NOT NULL AND action IN ('move.person_switched', 'move.person_returned', 'document.recorded', 'method_link.made', 'switch_exception.accepted',
    'cover.given', 'cover.asked', 'session.cancelled', 'content.published', 'content.taken_away')
$$;

CREATE INDEX audit_log_action ON platform.audit_log (action, occurred_at DESC, id DESC);
CREATE INDEX audit_log_actor ON platform.audit_log (platform.as_id(actor->>'id'), occurred_at DESC, id DESC);
CREATE INDEX audit_log_club_time ON platform.audit_log (club_id, occurred_at DESC, id DESC) WHERE club_id IS NOT NULL;
CREATE INDEX audit_log_subject ON platform.audit_log (subject_id, occurred_at DESC, id DESC);
CREATE INDEX audit_log_part ON platform.audit_log ((after->>'part_of'), occurred_at DESC, id DESC) WHERE after->>'part_of' IS NOT NULL;

-- How often the same was refused to the same caller in an hour. The line is written the first time only.
CREATE TABLE platform.refusal (
  caller_id  uuid NOT NULL,
  what       text NOT NULL,
  hour       timestamptz NOT NULL,
  line_id    uuid UNIQUE,
  times      int NOT NULL DEFAULT 1,
  last_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (caller_id, what, hour)
);
