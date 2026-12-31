-- A payout report is in the books payout by payout, so whoever goes on with it begins where the last one stopped.
CREATE TABLE billing.payout_report (
  id                   uuid PRIMARY KEY,
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  payouts              int NOT NULL,
  arrived_at           timestamptz NOT NULL DEFAULT now(),
  -- when the last payout of it was in the books
  read_at              timestamptz
);
CREATE INDEX payout_report_open ON billing.payout_report (provider_account_id) WHERE read_at IS NULL;

-- Everything a line of a payout or a notice can name is found by the number the provider gave it.
CREATE INDEX IF NOT EXISTS payout_line_ref ON billing.payout_line (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS refund_ref ON billing.refund (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX IF NOT EXISTS dispute_ref ON billing.dispute (provider_ref);
CREATE INDEX IF NOT EXISTS payment_ref ON billing.payment (provider_ref) WHERE provider_ref IS NOT NULL;

-- A payout of a provider account that several clubs use under one key. Each club has its own part of it as a payout of its own.
-- What nobody knows the club of stays here and is in no club's books, so that the parts and what waits come to the whole.
CREATE TABLE billing.shared_payout (
  id                uuid PRIMARY KEY,
  provider          text NOT NULL,
  key_name          text NOT NULL,
  merchant_account  text,
  provider_ref      text NOT NULL,
  -- the accounts of the clubs that shared it when it arrived
  accounts          uuid[] NOT NULL,
  arrived_on        date NOT NULL,
  net_minor         bigint NOT NULL,
  currency          char(3) NOT NULL,
  created_at        timestamptz NOT NULL DEFAULT now(),
  UNIQUE NULLS NOT DISTINCT (provider, key_name, merchant_account, provider_ref)
);
ALTER TABLE billing.payout ADD COLUMN shared_payout_id uuid REFERENCES billing.shared_payout (id);
CREATE INDEX payout_shared ON billing.payout (shared_payout_id) WHERE shared_payout_id IS NOT NULL;
CREATE TABLE billing.shared_line (
  id                   uuid PRIMARY KEY,
  shared_payout_id     uuid NOT NULL REFERENCES billing.shared_payout (id),
  line_ref             text NOT NULL,
  kind                 text NOT NULL,
  -- the provider's own word for a fee
  what                 text,
  provider_ref         text,
  payment_ref          text,
  gross_minor          bigint NOT NULL,
  fee_minor            bigint NOT NULL,
  -- the club's account it went to in the end, and who said so
  provider_account_id  uuid REFERENCES billing.provider_account (id),
  placed_at            timestamptz,
  placed_by            jsonb,
  placed_note          text,
  UNIQUE (shared_payout_id, line_ref),
  CHECK ((provider_account_id IS NULL) = (placed_at IS NULL) AND (placed_at IS NULL) = (placed_by IS NULL))
);
CREATE INDEX shared_line_waits ON billing.shared_line (shared_payout_id) WHERE provider_account_id IS NULL;
CREATE INDEX shared_line_ref ON billing.shared_line (provider_ref) WHERE provider_account_id IS NULL;
CREATE INDEX shared_line_payment ON billing.shared_line (payment_ref) WHERE provider_account_id IS NULL;

-- Which club a kind of fee without a payment goes to from now on. Never asked for a line about a payment, a refund or a dispute.
CREATE TABLE billing.shared_fee (
  id                   uuid PRIMARY KEY,
  provider             text NOT NULL,
  key_name             text NOT NULL,
  merchant_account     text,
  what                 text NOT NULL,
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  note                 text NOT NULL,
  made_by              jsonb NOT NULL,
  made_at              timestamptz NOT NULL DEFAULT now(),
  ended_at             timestamptz
);
CREATE UNIQUE INDEX shared_fee_once ON billing.shared_fee (provider, key_name, merchant_account, what) NULLS NOT DISTINCT WHERE ended_at IS NULL;
