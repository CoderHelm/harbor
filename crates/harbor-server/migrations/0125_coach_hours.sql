-- Whether a coach is free is asked of classes and absences together, and neither of the two indexes has both, so every hour of
-- every coach was read. Without the index of absences alone the release before answers the same, only slower.
CREATE INDEX instructor_use_hours ON bookings.instructor_use USING gist (instructor_id, during) WHERE live;
DROP INDEX bookings.instructor_use_away;
