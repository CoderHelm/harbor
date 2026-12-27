-- When Harbor tries a billing run again after something went wrong. Empty while nothing has to wait.
ALTER TABLE billing.run_work ADD COLUMN next_at timestamptz;
