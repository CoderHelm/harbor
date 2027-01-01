-- From now on each payment Harbor asks for also stands in a file that a restore of the database does not take back.
ALTER TABLE billing.home ADD COLUMN lists_since timestamptz NOT NULL DEFAULT now();

ALTER TABLE billing.put_back
  ADD COLUMN files_read_at timestamptz,
  ADD COLUMN files_failure text,
  -- The list of lost payments misses nothing from then on. Empty when it misses nothing at all.
  ADD COLUMN complete_from timestamptz;

-- How far a provider's own list of payments was read after a restore.
CREATE TABLE billing.put_back_list (
  put_back_id          uuid NOT NULL REFERENCES billing.put_back (id),
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  since                timestamptz NOT NULL,
  -- A payment that has to stand in the list when it is the list of the same account at the provider.
  sign                 uuid,
  sign_seen            boolean NOT NULL DEFAULT false,
  begun_at             timestamptz NOT NULL DEFAULT now(),
  asked_at             timestamptz,
  -- The last one that was read, as the provider names it.
  after                text,
  read_at              timestamptz,
  failure              text,
  PRIMARY KEY (put_back_id, provider_account_id)
);

-- Payments that were asked for after the backup, so the restored database did not know them.
CREATE TABLE billing.lost_payment (
  id                   uuid PRIMARY KEY,
  put_back_id          uuid NOT NULL REFERENCES billing.put_back (id),
  club_id              uuid NOT NULL,
  -- Who pays, as it was written down. Somebody who joined after the backup is not in this database, and then there is no account.
  payer                uuid,
  account_id           uuid REFERENCES billing.account (id),
  provider_account_id  uuid REFERENCES billing.provider_account (id),
  provider             text,
  provider_ref         text,
  amount_minor         bigint NOT NULL,
  currency             char(3) NOT NULL,
  asked_at             timestamptz NOT NULL,
  cause                text,
  -- What it takes to write the payment down again.
  asked                jsonb,
  -- What the provider's list said, when money was taken or is on its way.
  said                 jsonb,
  state                text NOT NULL DEFAULT 'not_known' CHECK (state IN ('not_known', 'paid', 'booked', 'not_taken', 'settled')),
  answered_by          jsonb,
  answered_why         text,
  answered_at          timestamptz,
  created_at           timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX lost_payment_open ON billing.lost_payment (asked_at, id) WHERE state IN ('not_known', 'paid');
CREATE INDEX lost_payment_account ON billing.lost_payment (account_id) WHERE state IN ('not_known', 'paid');

-- Whether nobody knows yet what became of a payment of this payer. Until then Harbor charges them nothing by itself.
CREATE FUNCTION billing.may_have_paid(uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.lost_payment WHERE account_id = $1 AND state IN ('not_known', 'paid'))
$$;
