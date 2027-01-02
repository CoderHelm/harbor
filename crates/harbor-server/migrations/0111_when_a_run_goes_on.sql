-- When Harbor tries a billing run again after something went wrong. Empty while nothing has to wait.
ALTER TABLE billing.run_work ADD COLUMN next_at timestamptz;
-- Since when Harbor sees that nothing happens in a run. While the server is off nobody sees it, and that time does not count.
ALTER TABLE billing.run_work ADD COLUMN still_since timestamptz;
