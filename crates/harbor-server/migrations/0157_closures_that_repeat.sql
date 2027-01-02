-- Rooms that are closed or kept more than once, or several at a time. Every date in every room is an ordinary row in
-- bookings.space_hold, so the rule about one use holds for it, and a program from before can free it.
CREATE TABLE spaces.closure (
  id                uuid PRIMARY KEY,
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  kind              text NOT NULL REFERENCES bookings.hold_kind (code),
  title             text NOT NULL CHECK (title <> ''),
  -- Monday is 1. Empty is one stretch of time, which begins on starts_on.
  weekdays          int[] NOT NULL CONSTRAINT closure_days CHECK (weekdays <@ ARRAY[1, 2, 3, 4, 5, 6, 7]),
  -- On the club's own clock, and so is the end.
  at_time           time NOT NULL,
  minutes           int NOT NULL CONSTRAINT closure_lasts CHECK (minutes BETWEEN 5 AND 86400),
  starts_on         date NOT NULL,
  ends_on           date,
  -- Empty is what each room asks for.
  setup_minutes     int CONSTRAINT closure_setup CHECK (setup_minutes BETWEEN 0 AND 240),
  turnover_minutes  int CONSTRAINT closure_turnover CHECK (turnover_minutes BETWEEN 0 AND 240),
  made_through      date,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX closure_club ON spaces.closure (club_id);

CREATE TABLE spaces.closure_room (
  closure_id  uuid NOT NULL REFERENCES spaces.closure (id),
  space_id    uuid NOT NULL REFERENCES bookings.space (id),
  PRIMARY KEY (closure_id, space_id)
);
CREATE INDEX closure_room_space ON spaces.closure_room (space_id);

-- The closure a date belongs to. A date that somebody opened again keeps it, so it is not closed a second time.
ALTER TABLE bookings.space_hold
  ADD COLUMN closure_id   uuid REFERENCES spaces.closure (id),
  ADD COLUMN closure_date date,
  ADD CONSTRAINT hold_of_closure CHECK (closure_id IS NULL OR closure_date IS NOT NULL) NOT VALID;
CREATE UNIQUE INDEX hold_closure_date ON bookings.space_hold (closure_id, space_id, closure_date) WHERE closure_id IS NOT NULL;
