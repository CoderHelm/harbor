-- While a club's current system still decides, a member who is signed in there in the club's own app can come over to
-- Harbor without typing anything. An administrator switches it on for one connection, and it is off until then.
CREATE TABLE platform.hand_over (
  connection_id  uuid PRIMARY KEY REFERENCES platform.app_connection (id) ON DELETE CASCADE,
  -- where the members' own app asks there. A member's sign-in is shown to this address and to no other
  address        text NOT NULL CHECK (address ~ '^https://[a-z0-9-]+(\.[a-z0-9-]+)+$' AND length(address) <= 260),
  on_since       timestamptz,
  -- how many sign-ins in a row that system did not know, and until when nobody comes over after too many
  refused        int NOT NULL DEFAULT 0,
  refused_since  timestamptz,
  paused_until   timestamptz,
  version        int NOT NULL DEFAULT 1,
  updated_at     timestamptz NOT NULL DEFAULT now()
);

-- Who came over, and on which phone. One person comes over once and on one phone. Any other phone goes by email. The row
-- stays when the sign-in was ended, so that the phone does not come back by itself.
CREATE TABLE members.handed_over (
  person_id      uuid PRIMARY KEY REFERENCES people.person (id),
  connection_id  uuid NOT NULL REFERENCES platform.hand_over (connection_id) ON DELETE CASCADE,
  -- the club whose switch ends it
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  -- written first, since a sign-in of this kind has to find it
  session_id     uuid NOT NULL UNIQUE REFERENCES members.session (id) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
  -- the key of the phone
  key_print      text NOT NULL,
  made_at        timestamptz NOT NULL DEFAULT now(),
  renewed_at     timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX handed_over_club ON members.handed_over (club_id);
CREATE INDEX handed_over_connection ON members.handed_over (connection_id);

ALTER TABLE members.session DROP CONSTRAINT session_ended_why_check, ADD CONSTRAINT session_ended_why_check
  CHECK (ended_why IN ('signed_out', 'reused', 'app_ended', 'by_member', 'by_staff', 'email_ended', 'email_objected', 'person_closed', 'person_merged', 'not_adult', 'right_ended', 'hand_over_off'));
-- Another system said who this is, and Harbor never asked the member. So it is for coming in and for bookings, and tied to a key.
ALTER TABLE members.session ADD CONSTRAINT session_handed_over
  CHECK (NOT ('handed_over' = ANY (ways)) OR (ways = ARRAY['handed_over'] AND scopes <@ ARRAY['entry', 'bookings'] AND key_print IS NOT NULL));

-- Its tokens are of their own kinds. A release that does not know how little they are good for finds no token in them.
ALTER TABLE members.token DROP CONSTRAINT token_kind_check, ADD CONSTRAINT token_kind_check
  CHECK (kind IN ('access', 'refresh', 'over_access', 'over_refresh'));

-- The latest such a sign-in can last: a week while the other system decides, and 30 days from the switch.
CREATE FUNCTION members.handed_over_until(session uuid) RETURNS timestamptz LANGUAGE sql STABLE AS $$
  SELECT coalesce(least(
    (SELECT max(t.switched_at) FROM platform.move_turn t JOIN platform.move m ON m.id = t.move_id
      WHERE m.club_id = h.club_id AND t.what = 'club' AND NOT t.rehearsal AND t.state IN ('switched', 'closed')),
    -- somebody who was switched before the rest of the club
    (SELECT min(p.since) FROM platform.person_here p JOIN platform.move_turn t ON t.id = p.turn_id
      WHERE p.person_id = h.person_id AND p.club_id = h.club_id AND p.ended_at IS NULL AND NOT t.rehearsal)
  ) + interval '30 days', now() + interval '7 days')
  FROM members.handed_over h WHERE h.session_id = session
$$;

CREATE FUNCTION members.handed_over_ends() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
  latest timestamptz := members.handed_over_until(NEW.id);
BEGIN
  IF latest IS NULL OR NOT EXISTS (SELECT 1 FROM members.handed_over WHERE session_id = NEW.id AND person_id = NEW.person_id AND key_print = NEW.key_print) THEN
    RAISE EXCEPTION 'nobody was handed over to this sign-in' USING ERRCODE = 'check_violation';
  END IF;
  NEW.expires_at := least(NEW.expires_at, latest);
  RETURN NEW;
END $$;
CREATE TRIGGER handed_over_ends BEFORE INSERT OR UPDATE OF expires_at, person_id, key_print, ways ON members.session
  FOR EACH ROW WHEN ('handed_over' = ANY (NEW.ways)) EXECUTE FUNCTION members.handed_over_ends();

-- A switch gives the sign-ins that stand their 30 days. Going back leaves them a week again.
CREATE FUNCTION members.handed_over_switched() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE members.session s SET expires_at = CASE WHEN NEW.state = 'switched' THEN 'infinity' ELSE s.expires_at END
  FROM members.handed_over h JOIN platform.move m ON m.club_id = h.club_id
  WHERE m.id = NEW.move_id AND s.id = h.session_id AND s.ended_at IS NULL AND s.expires_at > now()
    AND (NEW.what = 'club' OR EXISTS (SELECT 1 FROM platform.person_here p WHERE p.turn_id = NEW.id AND p.person_id = h.person_id));
  RETURN NULL;
END $$;
CREATE TRIGGER handed_over_switched AFTER UPDATE OF state ON platform.move_turn
  FOR EACH ROW WHEN (NEW.state <> OLD.state AND NEW.state IN ('switched', 'returning', 'back') AND NEW.what <> 'classes' AND NOT NEW.rehearsal)
  EXECUTE FUNCTION members.handed_over_switched();

-- Switched off, or the connection is gone: nobody stays signed in by it.
CREATE FUNCTION members.hand_over_off() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE members.session s SET ended_at = now(), ended_why = 'hand_over_off' FROM members.handed_over h
  WHERE h.connection_id = OLD.connection_id AND s.id = h.session_id AND s.ended_at IS NULL;
  RETURN CASE WHEN TG_OP = 'DELETE' THEN OLD ELSE NEW END;
END $$;
CREATE TRIGGER hand_over_off BEFORE UPDATE OF on_since ON platform.hand_over
  FOR EACH ROW WHEN (OLD.on_since IS NOT NULL AND NEW.on_since IS NULL) EXECUTE FUNCTION members.hand_over_off();
CREATE TRIGGER hand_over_gone BEFORE DELETE ON platform.hand_over FOR EACH ROW EXECUTE FUNCTION members.hand_over_off();

-- What the switch ended opens again with it, and whoever signed out in the app can come over again with that phone. What the
-- club or the member ended everywhere does not open again, also when nobody was signed in at that time.
CREATE OR REPLACE FUNCTION members.end_sessions(who uuid, why text) RETURNS bigint LANGUAGE plpgsql VOLATILE AS $$
DECLARE
  n bigint;
BEGIN
  UPDATE members.session SET ended_at = now(), ended_why = why WHERE person_id = who AND ended_at IS NULL;
  GET DIAGNOSTICS n = ROW_COUNT;
  UPDATE members.session SET ended_why = why WHERE person_id = who AND ended_why IN ('hand_over_off', 'signed_out') AND 'handed_over' = ANY (ways);
  DELETE FROM members.visit WHERE person_id = who;
  -- What was set up by whoever should not have been in goes too.
  IF why IN ('email_objected', 'person_closed', 'person_merged', 'not_adult') THEN
    PERFORM members.forget_ways(who, NULL);
  END IF;
  RETURN n;
END $$;
