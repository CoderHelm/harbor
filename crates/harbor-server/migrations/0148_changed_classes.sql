-- What a member is shown of a class the club changed after they booked it.
ALTER TABLE bookings.booking
  -- when it would have started, while it starts at another time now
  ADD COLUMN moved_from timestamptz,
  -- given up because the club cancelled the class, and not by the member
  ADD COLUMN called_off boolean NOT NULL DEFAULT false;
