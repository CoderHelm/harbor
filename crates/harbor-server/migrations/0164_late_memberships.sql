-- A membership that could not be brought up to date is noted here as well, with when that was tried last.
-- It never has a given_up_at, because nobody has to begin it again: it is tried once a day.
ALTER TABLE platform.job_try DROP CONSTRAINT job_try_kind_check,
  ADD CONSTRAINT job_try_kind_check CHECK (kind IN ('price_increase', 'export', 'membership'));
