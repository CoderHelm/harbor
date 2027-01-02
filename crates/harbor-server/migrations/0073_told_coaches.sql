-- The language staff are written to in. Without one it is that of the club.
CREATE TABLE messages.staff_language (
  staff_id    uuid PRIMARY KEY REFERENCES platform.staff_user (id),
  language    text CHECK (language ~ '^[a-z]{2}(-[A-Z]{2})?$'),
  updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX message_staff ON messages.message (staff_id, id DESC) WHERE staff_id IS NOT NULL;
-- What was settled at once is one message to each coach.
CREATE INDEX outbox_event_part ON platform.outbox_event ((data ->> 'part_of')) WHERE type IN ('cover.asked', 'session.covered');

-- Whether what a message told a coach is still so for at least one of its classes that is to come.
CREATE FUNCTION messages.coach_holds(h jsonb) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM jsonb_array_elements_text(h -> 'sessions') x JOIN bookings.session s ON s.id = x::uuid
    WHERE s.starts_at > now() AND s.state <> 'cancelled' AND CASE h ->> 'is'
      WHEN 'asked' THEN EXISTS (SELECT 1 FROM bookings.cover_request r WHERE r.session_id = s.id AND r.state = 'open' AND h -> 'covers' ? r.id::text)
      ELSE (h ->> 'is' = 'teaches') = EXISTS (SELECT 1 FROM bookings.session_staff t WHERE t.session_id = s.id AND t.instructor_id = (h ->> 'coach')::uuid AND t.removed_at IS NULL) END)
$$;

-- Classes settled in several parts. Coaches are told once, after the last of them.
CREATE TABLE bookings.settling (
  id          uuid PRIMARY KEY,
  set_id      uuid NOT NULL,
  by_id       uuid NOT NULL,
  actor       jsonb NOT NULL,
  classes     int NOT NULL DEFAULT 0,
  touched_at  timestamptz NOT NULL DEFAULT now(),
  ended_at    timestamptz
);
CREATE UNIQUE INDEX settling_open ON bookings.settling (set_id, by_id) WHERE ended_at IS NULL;
