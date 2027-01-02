-- A place that came free in a program with a price, offered to the next in line. It is kept for them while the offer is open, and nobody is
-- billed by it.
CREATE TABLE bookings.offer (
  id            uuid PRIMARY KEY,
  enrolment_id  uuid NOT NULL,
  offering_id   uuid NOT NULL,
  -- what the message about it is written for
  event_id      uuid NOT NULL,
  made_at       timestamptz NOT NULL DEFAULT now(),
  -- when the message about it was handed on, or when it was clear that none can be. The day they have begins here, and it only ever moves later
  told_at       timestamptz,
  ended_at      timestamptz,
  -- taken: they have the place. left: they left the waitlist. let_pass: their time was up. given_on: staff gave it to the next one.
  -- too_late: the program began before anybody could be told. no_price: Harbor asks for no money any more, so people move up by themselves
  ended_how     text CONSTRAINT offer_ended_how CHECK (ended_how IN ('taken', 'left', 'let_pass', 'given_on', 'too_late', 'no_price')),
  FOREIGN KEY (enrolment_id, offering_id) REFERENCES bookings.enrolment (id, offering_id),
  CONSTRAINT offer_ended CHECK ((ended_at IS NULL) = (ended_how IS NULL))
);
CREATE UNIQUE INDEX offer_once ON bookings.offer (enrolment_id) WHERE ended_at IS NULL;
CREATE INDEX offer_open ON bookings.offer (offering_id) WHERE ended_at IS NULL;

-- However somebody leaves the waitlist, the place is no longer kept for them.
CREATE FUNCTION bookings.offer_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE bookings.offer SET ended_at = now(), ended_how = CASE WHEN NEW.state = 'enrolled' THEN 'taken' ELSE 'left' END WHERE enrolment_id = NEW.id AND ended_at IS NULL;
  RETURN NULL;
END $$;
CREATE TRIGGER offer_ends AFTER UPDATE OF state ON bookings.enrolment FOR EACH ROW WHEN (OLD.state = 'waiting' AND NEW.state <> 'waiting')
  EXECUTE FUNCTION bookings.offer_ends();
