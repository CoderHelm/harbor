-- The days of a plan and the fee on joining are two things that somebody decides about, each by itself. Both go by the id of the
-- membership, so the kind is compared as well. Everything that was allowed before still is. The table is locked while its rows
-- are checked. It has one for each month that somebody had to decide about, so that is short.
ALTER TABLE billing.missed_days
  DROP CONSTRAINT missed_once,
  ADD CONSTRAINT missed_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, change_id, membership_id)) WITH =,
    ((change_id IS NOT NULL)::int) WITH =, daterange(first_day, last_day, '[]') WITH &&);
