-- A payout with many lines is read from the provider in parts. It goes into the books once the last one is here, and whole.
ALTER TABLE billing.payout_report
  -- the account at the provider, which several clubs can share
  ADD COLUMN provider text,
  ADD COLUMN key_name text,
  ADD COLUMN merchant_account text,
  -- the payout, by the provider's name for it. Empty for a report that comes with all its lines
  ADD COLUMN provider_ref text,
  ADD COLUMN arrived_on date,
  ADD COLUMN net_minor bigint,
  ADD COLUMN currency char(3),
  -- a new one each time it is read from the beginning, so that no part of an earlier reading counts
  ADD COLUMN reading uuid,
  -- the last line that is here. The next part begins behind it
  ADD COLUMN read_until text,
  -- when the last part was here
  ADD COLUMN whole_at timestamptz,
  -- when the next part was asked for, while no answer has come
  ADD COLUMN asked_at timestamptz,
  ADD COLUMN tries int NOT NULL DEFAULT 0,
  -- the notice that named a report nobody could read
  ADD COLUMN notice_id text,
  -- why the provider did not give it, the last time
  ADD COLUMN trouble text,
  ADD CHECK (provider_ref IS NULL OR num_nulls(provider, key_name, arrived_on, net_minor, currency, reading, read_until) = 0);
CREATE UNIQUE INDEX payout_report_reads ON billing.payout_report (provider, key_name, merchant_account, provider_ref) NULLS NOT DISTINCT
  WHERE read_at IS NULL AND provider_ref IS NOT NULL;
CREATE UNIQUE INDEX payout_report_notice ON billing.payout_report (provider_account_id, notice_id) WHERE notice_id IS NOT NULL;

-- The lines that are here, with nothing in them but what is booked. They are removed once the payout is in the books.
CREATE TABLE billing.payout_part (
  report_id   uuid NOT NULL REFERENCES billing.payout_report (id),
  -- the line it begins behind, empty for the first
  after       text NOT NULL,
  -- its last line. Empty when the payout ends with it
  until       text,
  lines       jsonb NOT NULL,
  PRIMARY KEY (report_id, after)
);

ALTER TABLE billing.provider_account
  -- up to when the provider's list of payouts was read. payouts_to follows once all of them are in the books
  ADD COLUMN payouts_listed_to timestamptz,
  -- why the list could not be read, the last time
  ADD COLUMN payouts_trouble text;
