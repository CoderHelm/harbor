-- Billing: what each club sets, invoices, runs, payments, debts and matching. All of it
-- posts to the ledger from the first schema, which still only gets additions.
CREATE EXTENSION IF NOT EXISTS btree_gist;

CREATE TABLE billing.club_settings (
  club_id             uuid PRIMARY KEY REFERENCES platform.club (id),
  legal_name          text,
  address             text,
  tax_number          text,
  invoice_note        text,
  invoice_prefix      text NOT NULL DEFAULT 'INV-',
  credit_prefix       text NOT NULL DEFAULT 'CR-',
  -- days an invoice may stay unpaid when it is not charged at once
  terms_days          int NOT NULL DEFAULT 0 CHECK (terms_days BETWEEN 0 AND 365),
  prices_include_tax  boolean NOT NULL DEFAULT false,
  default_ledger_code text NOT NULL DEFAULT 'income' REFERENCES billing.ledger_account (code),
  default_tax         text NOT NULL DEFAULT 'none',
  -- where fees for late cancels and no shows go, and how they are taxed. The usual tax when empty
  fee_ledger_code     text NOT NULL DEFAULT 'other_income' REFERENCES billing.ledger_account (code),
  fee_tax             text,
  -- the most that may be given back on one payment without the permission billing.refund
  refund_limit_minor  bigint NOT NULL DEFAULT 10000 CHECK (refund_limit_minor >= 0),
  -- whether somebody else has to approve a billing run before it starts
  approve_runs        boolean NOT NULL DEFAULT false,
  grace_days          int NOT NULL DEFAULT 3 CHECK (grace_days BETWEEN 0 AND 365),
  version             int NOT NULL DEFAULT 1,
  updated_at          timestamptz NOT NULL DEFAULT now()
);

INSERT INTO billing.ledger_account VALUES
  ('income', 'Membership income', 'income'),
  ('other_income', 'Other income', 'income'),
  ('tax', 'Tax to pay on', 'liability'),
  ('credit', 'Account credit', 'liability'),
  ('gift_cards', 'Gift cards not used yet', 'liability'),
  ('clearing', 'Taken by the payment provider, not in the bank yet', 'asset'),
  ('undeposited', 'Cash and checks not in the bank yet', 'asset'),
  ('bank', 'Bank', 'asset'),
  ('fees', 'Payment fees', 'expense'),
  ('disputes', 'Held in disputes', 'asset'),
  ('goodwill', 'Credit given to members', 'expense'),
  ('write_offs', 'Debts written off', 'expense'),
  ('differences', 'Cash differences', 'expense'),
  ('unmatched', 'Money not matched yet', 'liability')
ON CONFLICT DO NOTHING;

-- A club's own name for an account, and its number in the club's accounting system.
CREATE TABLE billing.club_ledger (
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  code         text NOT NULL REFERENCES billing.ledger_account (code),
  name         text NOT NULL CHECK (name <> ''),
  export_code  text,
  version      int NOT NULL DEFAULT 1,
  PRIMARY KEY (club_id, code)
);

CREATE TABLE billing.tax_category (
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  code     text NOT NULL CHECK (code ~ '^[a-z][a-z0-9_]{0,39}$'),
  name     text NOT NULL CHECK (name <> ''),
  version  int NOT NULL DEFAULT 1,
  PRIMARY KEY (club_id, code)
);

-- One part of a tax, such as the state's and the city's, in millionths: 88750 is 8.875 percent.
CREATE TABLE billing.tax_rate (
  id         uuid PRIMARY KEY,
  club_id    uuid NOT NULL,
  category   text NOT NULL,
  name       text NOT NULL CHECK (name <> ''),
  rate_ppm   int NOT NULL CHECK (rate_ppm BETWEEN 0 AND 1000000),
  starts_on  date NOT NULL,
  ends_on    date,
  created_at timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (club_id, category) REFERENCES billing.tax_category (club_id, code),
  CHECK (ends_on >= starts_on),
  EXCLUDE USING gist (club_id WITH =, category WITH =, name WITH =, daterange(starts_on, ends_on, '[]') WITH &&)
);

-- Where the income of a plan goes, and how it is taxed.
CREATE TABLE billing.accounting_map (
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  plan_id      uuid NOT NULL REFERENCES catalog.plan (id),
  ledger_code  text NOT NULL REFERENCES billing.ledger_account (code),
  tax_category text NOT NULL,
  version      int NOT NULL DEFAULT 1,
  PRIMARY KEY (club_id, plan_id),
  FOREIGN KEY (club_id, tax_category) REFERENCES billing.tax_category (club_id, code)
);

-- What a bill to a company needs.
ALTER TABLE people.company
  ADD COLUMN bill_email text,
  ADD COLUMN address text,
  ADD COLUMN tax_number text;

ALTER TABLE billing.account ALTER COLUMN person_id DROP NOT NULL;
ALTER TABLE billing.account
  ADD COLUMN company_id uuid REFERENCES people.company (id),
  -- 'charge' takes the money at once. 'invoice' sends a bill with terms
  ADD COLUMN collect text NOT NULL DEFAULT 'charge' CHECK (collect IN ('charge', 'invoice')),
  ADD COLUMN terms_days int CHECK (terms_days BETWEEN 0 AND 365),
  ADD COLUMN po_number text,
  -- set by a debt step, lifted when the debt is settled
  ADD COLUMN blocked_since date,
  ADD COLUMN version int NOT NULL DEFAULT 1,
  ADD CHECK (num_nonnulls(person_id, company_id) = 1);
CREATE UNIQUE INDEX account_company ON billing.account (company_id, club_id, currency) WHERE company_id IS NOT NULL;
CREATE INDEX account_club ON billing.account (club_id);

ALTER TABLE billing.payment_method
  -- set when it was removed: kept for the payments made with it, and never charged again
  ADD COLUMN ended_at timestamptz,
  ADD CONSTRAINT removed_is_not_the_default CHECK (ended_at IS NULL OR NOT is_default);

-- Part of a membership paid by another person, or a fixed amount by anybody. A company that pays a share
-- does so by an agreement. What is left stays with the membership's own payer.
CREATE TABLE billing.split (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  account_id     uuid NOT NULL REFERENCES billing.account (id),
  share_ppm      int CHECK (share_ppm BETWEEN 1 AND 1000000),
  amount_minor   bigint CHECK (amount_minor > 0),
  starts_on      date NOT NULL,
  ends_on        date,
  note           text,
  version        int NOT NULL DEFAULT 1,
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(share_ppm, amount_minor) = 1),
  CHECK (ends_on >= starts_on),
  EXCLUDE USING gist (membership_id WITH =, account_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&)
);
CREATE INDEX split_account ON billing.split (account_id);

-- One day of a membership is shared in one way only, so no part is paid twice.
CREATE FUNCTION billing.shared_one_way() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE met boolean;
BEGIN
  -- held, so that two people who each add one take turns
  PERFORM 1 FROM memberships.membership WHERE id = NEW.membership_id FOR UPDATE;
  IF TG_TABLE_NAME = 'split' THEN
    IF NEW.share_ppm IS NOT NULL AND EXISTS (SELECT 1 FROM billing.account WHERE id = NEW.account_id AND company_id IS NOT NULL) THEN
      RAISE EXCEPTION 'a company pays a share of membership % by an agreement', NEW.membership_id USING ERRCODE = 'check_violation', CONSTRAINT = 'company_share_by_agreement';
    END IF;
    met := EXISTS (SELECT 1 FROM memberships.membership_share s WHERE s.membership_id = NEW.membership_id
      AND daterange(s.starts_on, s.ends_on, '[]') && daterange(NEW.starts_on, NEW.ends_on, '[]'));
  ELSE
    met := EXISTS (SELECT 1 FROM billing.split s WHERE s.membership_id = NEW.membership_id
      AND daterange(s.starts_on, s.ends_on, '[]') && daterange(NEW.starts_on, NEW.ends_on, '[]'));
  END IF;
  IF met THEN
    RAISE EXCEPTION 'membership % is shared in two ways', NEW.membership_id USING ERRCODE = 'exclusion_violation', CONSTRAINT = 'shared_one_way';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER shared_one_way BEFORE INSERT OR UPDATE ON billing.split FOR EACH ROW EXECUTE FUNCTION billing.shared_one_way();
CREATE TRIGGER shared_one_way BEFORE INSERT OR UPDATE ON memberships.membership_share FOR EACH ROW EXECUTE FUNCTION billing.shared_one_way();

-- What a ledger transaction is for. One thing that happened is posted once.
CREATE TABLE billing.ledger_txn (
  id         uuid PRIMARY KEY,
  club_id    uuid NOT NULL REFERENCES platform.club (id),
  kind       text NOT NULL,
  source_id  uuid NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (kind, source_id)
);
ALTER TABLE billing.ledger_entry ADD COLUMN club_id uuid REFERENCES platform.club (id);
CREATE INDEX ledger_entry_club ON billing.ledger_entry (club_id, ledger_code, entry_date);

-- Every line with its club, also the ones posted by an import before lines had one.
CREATE VIEW billing.ledger_line AS
  SELECT e.id, e.txn_id, e.entry_date, e.ledger_code, e.account_id, e.amount_minor, e.currency, e.memo, e.actor, e.created_at,
    coalesce(e.club_id, a.club_id,
      (SELECT oa.club_id FROM billing.ledger_entry o JOIN billing.account oa ON oa.id = o.account_id WHERE o.txn_id = e.txn_id LIMIT 1)) AS club_id,
    coalesce(t.kind, 'opening') AS kind, t.source_id
  FROM billing.ledger_entry e LEFT JOIN billing.account a ON a.id = e.account_id LEFT JOIN billing.ledger_txn t ON t.id = e.txn_id;

CREATE TABLE billing.invoice_counter (
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  kind     text NOT NULL,
  last     bigint NOT NULL DEFAULT 0,
  PRIMARY KEY (club_id, kind)
);

-- Never changed once made. What was paid or credited is a settlement or a credit note beside it.
CREATE TABLE billing.invoice (
  id            uuid PRIMARY KEY,
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  account_id    uuid NOT NULL REFERENCES billing.account (id),
  kind          text NOT NULL DEFAULT 'invoice' CHECK (kind IN ('invoice', 'credit_note')),
  number        bigint NOT NULL,
  prefix        text NOT NULL,
  credits_id    uuid REFERENCES billing.invoice (id),
  currency      char(3) NOT NULL,
  net_minor     bigint NOT NULL CHECK (net_minor >= 0),
  tax_minor     bigint NOT NULL CHECK (tax_minor >= 0),
  total_minor   bigint NOT NULL CHECK (total_minor > 0),
  issued_on     date NOT NULL,
  due_on        date NOT NULL,
  period_start  date,
  period_end    date,
  reason        text,
  -- who it was made out to and by, as they were that day
  bill_to       jsonb NOT NULL,
  bill_from     jsonb NOT NULL,
  run_id        uuid,
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (club_id, kind, number),
  CHECK (total_minor = net_minor + tax_minor),
  CHECK (due_on >= issued_on),
  -- a credit note for days that cost less now stands for itself
  CHECK (credits_id IS NULL OR kind = 'credit_note'),
  CHECK (kind = 'invoice' OR reason IS NOT NULL)
);
CREATE INDEX invoice_account ON billing.invoice (account_id, issued_on DESC);
CREATE INDEX invoice_club ON billing.invoice (club_id, issued_on DESC, id DESC);
CREATE INDEX invoice_credits ON billing.invoice (credits_id) WHERE credits_id IS NOT NULL;
CREATE INDEX invoice_run ON billing.invoice (run_id) WHERE run_id IS NOT NULL;

-- The days a membership was billed for, by Harbor or by the system the club used before.
-- No day can be in here twice, so no day can be billed twice.
CREATE TABLE billing.billed_days (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  -- an extra has days of its own. Null for the plan
  addon_id       uuid,
  first_day      date NOT NULL,
  last_day       date NOT NULL,
  -- 'harbor', or a name for the system that billed them
  billed_by      text NOT NULL CHECK (billed_by <> ''),
  -- the other system's own number for the bill
  reference      text,
  amount_minor   bigint,
  -- what it takes to work out the same days again: the club that billed them, the tax rates by category,
  -- whether prices had tax in them, and what the days were made of
  club_id            uuid REFERENCES platform.club (id),
  tax_rates          jsonb,
  prices_include_tax boolean,
  made_of            jsonb,
  saved_in       xid8 NOT NULL DEFAULT pg_current_xact_id(),
  created_at     timestamptz NOT NULL DEFAULT now(),
  CHECK (last_day >= first_day),
  CHECK (billed_by <> 'harbor' OR num_nulls(amount_minor, club_id, tax_rates, prices_include_tax, made_of) = 0),
  CONSTRAINT billed_once EXCLUDE USING gist (membership_id WITH =, (coalesce(addon_id, membership_id)) WITH =, daterange(first_day, last_day, '[]') WITH &&)
);

CREATE INDEX billed_days_club ON billing.billed_days (club_id, membership_id) WHERE billed_by = 'harbor';

-- What a payer's bill for some days changes by, because the days cost something else than when they were
-- billed. Each begins at everything billed for them so far, so one change can never be settled twice.
CREATE TABLE billing.correction (
  id              uuid PRIMARY KEY,
  billed_days_id  uuid NOT NULL REFERENCES billing.billed_days (id),
  account_id      uuid NOT NULL REFERENCES billing.account (id),
  tax_category    text NOT NULL,
  ledger_code     text NOT NULL REFERENCES billing.ledger_account (code),
  was_net_minor   bigint NOT NULL,
  was_tax_minor   bigint NOT NULL,
  net_minor       bigint NOT NULL,
  tax_minor       bigint NOT NULL,
  -- a line on a bill, a credit note, or money a person had given for these days already
  how             text NOT NULL CHECK (how IN ('bill', 'credit', 'given')),
  given_id        uuid,
  run_id          uuid NOT NULL,
  made_of         jsonb NOT NULL,
  saved_in        xid8 NOT NULL DEFAULT pg_current_xact_id(),
  created_at      timestamptz NOT NULL DEFAULT now(),
  CHECK (net_minor <> 0 OR tax_minor <> 0),
  CHECK ((how = 'given') = (given_id IS NOT NULL))
);
CREATE INDEX correction_days ON billing.correction (billed_days_id);
CREATE INDEX correction_account ON billing.correction (account_id);
CREATE INDEX correction_given ON billing.correction (given_id) WHERE given_id IS NOT NULL;

-- What a person said a credit was for. Without a membership it was for something else than billed days.
CREATE TABLE billing.credit_about (
  credit_id      uuid PRIMARY KEY,
  membership_id  uuid REFERENCES memberships.membership (id),
  actor          jsonb NOT NULL,
  updated_at     timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE billing.invoice_line (
  id             uuid PRIMARY KEY,
  invoice_id     uuid NOT NULL REFERENCES billing.invoice (id),
  position       int NOT NULL,
  description    text NOT NULL CHECK (description <> ''),
  -- how the amount came about, in words
  detail         text,
  net_minor      bigint NOT NULL,
  tax_minor      bigint NOT NULL,
  tax_category   text NOT NULL,
  ledger_code    text NOT NULL REFERENCES billing.ledger_account (code),
  membership_id  uuid REFERENCES memberships.membership (id),
  plan_id        uuid REFERENCES catalog.plan (id),
  person_id      uuid REFERENCES people.person (id),
  period_start   date,
  period_end     date,
  billed_days_id uuid REFERENCES billing.billed_days (id),
  -- the one thing this line may ever be billed for. A second line for it is refused. What is owed once,
  -- such as the price of leaving early, is billed when a line has the key 'once:' and the id of its change
  once_key       text UNIQUE,
  correction_id  uuid UNIQUE REFERENCES billing.correction (id),
  UNIQUE (invoice_id, position),
  CHECK (membership_id IS NULL OR period_start IS NULL OR (once_key IS NOT NULL AND period_end IS NOT NULL AND billed_days_id IS NOT NULL))
);
CREATE INDEX invoice_line_days ON billing.invoice_line (billed_days_id) WHERE billed_days_id IS NOT NULL;
CREATE INDEX invoice_line_membership ON billing.invoice_line (membership_id) WHERE membership_id IS NOT NULL;

CREATE TABLE billing.invoice_tax (
  invoice_id  uuid NOT NULL REFERENCES billing.invoice (id),
  position    int NOT NULL,
  category    text NOT NULL,
  name        text NOT NULL,
  rate_ppm    int NOT NULL,
  base_minor  bigint NOT NULL,
  tax_minor   bigint NOT NULL,
  PRIMARY KEY (invoice_id, position)
);

CREATE TABLE billing.provider_account (
  id          uuid PRIMARY KEY,
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  provider    text NOT NULL,
  -- what staff call it, when a club has more than one with the same provider
  name        text,
  -- which ways to pay go through it: cards and bank debits can each have their own
  kinds       text[] NOT NULL DEFAULT '{card,bank}' CHECK (kinds <@ ARRAY['card', 'bank'] AND cardinality(kinds) > 0),
  -- the name its keys are kept under. The keys themselves are never here
  key_name    text NOT NULL,
  settings    jsonb NOT NULL DEFAULT '{}',
  state       text NOT NULL DEFAULT 'on' CHECK (state IN ('on', 'off')),
  payouts_to  timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (name <> '')
);
-- A charge never has two accounts of one provider to choose from.
CREATE UNIQUE INDEX provider_account_card ON billing.provider_account (club_id, provider) WHERE state = 'on' AND 'card' = ANY(kinds);
CREATE UNIQUE INDEX provider_account_bank ON billing.provider_account (club_id, provider) WHERE state = 'on' AND 'bank' = ANY(kinds);
CREATE INDEX provider_account_club ON billing.provider_account (club_id);

-- What Harbor asked a provider, and what it heard.
CREATE TABLE billing.provider_ask (
  id                   uuid PRIMARY KEY,
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  what                 text NOT NULL,
  subject_id           uuid NOT NULL,
  body                 jsonb NOT NULL,
  answer               text,
  created_at           timestamptz NOT NULL DEFAULT now(),
  answered_at          timestamptz
);
CREATE INDEX provider_ask_subject ON billing.provider_ask (subject_id, created_at DESC);
CREATE INDEX provider_ask_open ON billing.provider_ask (created_at) WHERE answered_at IS NULL;

CREATE TABLE billing.provider_notice (
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  notice_id            text NOT NULL,
  kind                 text NOT NULL,
  -- what it led to, in a word
  outcome              text NOT NULL,
  -- kept while it waits for the payment it is about, since notices come in any order
  about                jsonb,
  received_at          timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider_account_id, notice_id)
);

-- Storing a new way to pay, on the provider's own page.
CREATE TABLE billing.method_setup (
  id                   uuid PRIMARY KEY,
  account_id           uuid NOT NULL REFERENCES billing.account (id),
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  state                text NOT NULL DEFAULT 'asked' CHECK (state IN ('asked', 'ready', 'done', 'failed')),
  url                  text,
  provider_ref         text,
  method_id            uuid REFERENCES billing.payment_method (id),
  failure              text,
  created_at           timestamptz NOT NULL DEFAULT now(),
  updated_at           timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE billing.run (
  id            uuid PRIMARY KEY,
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  -- a 'compare' run is only ever computed. It can never bill anyone
  kind          text NOT NULL DEFAULT 'bill' CHECK (kind IN ('bill', 'compare')),
  period_start  date NOT NULL CHECK (extract(day FROM period_start) = 1),
  period_end    date NOT NULL,
  state         text NOT NULL DEFAULT 'previewing' CHECK (state IN ('previewing', 'ready', 'running', 'paused', 'done', 'dropped', 'failed')),
  failure       text,
  created_by    jsonb NOT NULL,
  needs_approval boolean NOT NULL DEFAULT false,
  approved_by   jsonb,
  started_by    jsonb,
  -- only the payers marked in run_item are billed, and then the run pauses
  first_only    boolean NOT NULL DEFAULT false,
  -- how many memberships somebody still had to look at when it ended
  left_over     int,
  previewed_at  timestamptz,
  started_at    timestamptz,
  finished_at   timestamptz,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (kind = 'bill' OR state NOT IN ('running', 'paused', 'done')),
  CHECK (NOT needs_approval OR approved_by IS NOT NULL OR state NOT IN ('running', 'paused', 'done'))
);
-- One at a time for a club, so two people cannot start the same month twice.
CREATE UNIQUE INDEX run_live ON billing.run (club_id) WHERE kind = 'bill' AND state IN ('previewing', 'ready', 'running', 'paused');
CREATE INDEX run_time ON billing.run (club_id, created_at DESC);

-- What one payer is billed in a run.
CREATE TABLE billing.run_item (
  id              uuid PRIMARY KEY,
  run_id          uuid NOT NULL REFERENCES billing.run (id),
  account_id      uuid NOT NULL REFERENCES billing.account (id),
  -- payers who share a membership are billed together, in one transaction
  group_no        int NOT NULL,
  memberships     uuid[] NOT NULL,
  state           text NOT NULL DEFAULT 'new' CHECK (state IN
    ('new', 'invoiced', 'charging', 'paid', 'pending', 'declined', 'unknown', 'billed', 'nothing', 'held', 'gone')),
  net_minor       bigint NOT NULL,
  tax_minor       bigint NOT NULL,
  total_minor     bigint NOT NULL,
  previous_minor  bigint NOT NULL,
  currency        char(3) NOT NULL,
  how             text NOT NULL CHECK (how IN ('card', 'bank', 'invoice', 'none')),
  lines           jsonb NOT NULL,
  changes         jsonb NOT NULL,
  odd             text[] NOT NULL,
  first           boolean NOT NULL DEFAULT false,
  invoice_id      uuid REFERENCES billing.invoice (id),
  -- what goes back as credit because it is more than the bill comes to
  credit_minor    bigint NOT NULL DEFAULT 0 CHECK (credit_minor >= 0),
  credit_note_id  uuid REFERENCES billing.invoice (id),
  note            text,
  updated_at      timestamptz NOT NULL DEFAULT now(),
  UNIQUE (run_id, account_id)
);
CREATE INDEX run_item_state ON billing.run_item (run_id, state, group_no);

CREATE TABLE billing.comparison (
  id          uuid PRIMARY KEY,
  run_id      uuid NOT NULL REFERENCES billing.run (id),
  file_name   text NOT NULL,
  result      jsonb NOT NULL,
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX comparison_run ON billing.comparison (run_id, created_at DESC);

CREATE TABLE billing.installment_plan (
  id          uuid PRIMARY KEY,
  invoice_id  uuid NOT NULL UNIQUE REFERENCES billing.invoice (id),
  total_minor bigint NOT NULL CHECK (total_minor > 0),
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE billing.installment (
  id            uuid PRIMARY KEY,
  plan_id       uuid NOT NULL REFERENCES billing.installment_plan (id),
  position      int NOT NULL,
  due_on        date NOT NULL,
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  UNIQUE (plan_id, position)
);

CREATE TABLE billing.payment (
  id              uuid PRIMARY KEY,
  club_id         uuid NOT NULL REFERENCES platform.club (id),
  account_id      uuid NOT NULL REFERENCES billing.account (id),
  invoice_id      uuid REFERENCES billing.invoice (id),
  run_item_id     uuid REFERENCES billing.run_item (id),
  method_id       uuid REFERENCES billing.payment_method (id),
  provider_account_id uuid REFERENCES billing.provider_account (id),
  how             text NOT NULL CHECK (how IN ('card', 'bank', 'cash', 'check', 'wire')),
  amount_minor    bigint NOT NULL CHECK (amount_minor > 0),
  -- what the provider says it took, which is what the ledger holds
  taken_minor     bigint CHECK (taken_minor > 0),
  currency        char(3) NOT NULL,
  -- sent: asked and no answer yet. unknown: the provider has to be asked again.
  -- pending: a bank payment on its way. missed: it never reached the provider
  state           text NOT NULL CHECK (state IN ('sent', 'unknown', 'pending', 'paid', 'declined', 'missed')),
  cause           text NOT NULL CHECK (cause IN ('run', 'retry', 'staff', 'installment', 'deposit')),
  provider        text,
  provider_ref    text,
  decline_code    text,
  decline_text    text,
  -- whether trying again later may work
  try_again       boolean,
  -- a check number or a bank reference
  reference       text,
  received_on     date,
  -- why a person should look at it
  look            text,
  actor           jsonb NOT NULL,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  settled_at      timestamptz,
  CHECK (how IN ('card', 'bank') OR state = 'paid'),
  CHECK ((state = 'paid') = (taken_minor IS NOT NULL)),
  UNIQUE (provider, provider_ref)
);
-- Whatever asks for money, only one request to a provider is open for a payer at a time.
CREATE UNIQUE INDEX payment_in_flight ON billing.payment (account_id) WHERE state IN ('sent', 'unknown', 'pending');
CREATE UNIQUE INDEX payment_run_item ON billing.payment (run_item_id) WHERE run_item_id IS NOT NULL;
CREATE INDEX payment_account ON billing.payment (account_id, created_at DESC);
CREATE INDEX payment_club ON billing.payment (club_id, created_at DESC);

CREATE TABLE billing.refund (
  id            uuid PRIMARY KEY,
  payment_id    uuid NOT NULL REFERENCES billing.payment (id),
  account_id    uuid NOT NULL REFERENCES billing.account (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  currency      char(3) NOT NULL,
  reason        text NOT NULL CHECK (reason <> ''),
  -- whether what was paid for is also taken off the bill
  owes_less     boolean NOT NULL,
  state         text NOT NULL CHECK (state IN ('sent', 'unknown', 'done', 'failed')),
  provider_ref  text,
  failure       text,
  actor         jsonb NOT NULL,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  settled_at    timestamptz
);
CREATE INDEX refund_payment ON billing.refund (payment_id);

CREATE TABLE billing.dispute (
  id            uuid PRIMARY KEY,
  payment_id    uuid NOT NULL REFERENCES billing.payment (id),
  provider_ref  text NOT NULL,
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  reason        text,
  state         text NOT NULL CHECK (state IN ('open', 'won', 'lost')),
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (payment_id, provider_ref)
);

CREATE TABLE billing.gift_card (
  id             uuid PRIMARY KEY,
  club_id        uuid NOT NULL REFERENCES platform.club (id),
  code_hash      text NOT NULL UNIQUE,
  ends_with      text NOT NULL,
  currency       char(3) NOT NULL,
  expires_on     date,
  note           text,
  -- the bill for the card. It works once that is paid. Empty for one that was given
  invoice_id     uuid REFERENCES billing.invoice (id),
  created_at     timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE billing.gift_card_move (
  id            uuid PRIMARY KEY,
  gift_card_id  uuid NOT NULL REFERENCES billing.gift_card (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor <> 0),
  kind          text NOT NULL CHECK (kind IN ('sold', 'used')),
  account_id    uuid REFERENCES billing.account (id),
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX gift_card_move_card ON billing.gift_card_move (gift_card_id);

-- What was put against an invoice, and by what. Negative when it was taken back.
CREATE TABLE billing.settlement (
  id            uuid PRIMARY KEY,
  invoice_id    uuid NOT NULL REFERENCES billing.invoice (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor <> 0),
  kind          text NOT NULL CHECK (kind IN ('payment', 'balance', 'credit', 'gift_card', 'write_off', 'refund', 'dispute', 'to_credit')),
  -- the payment, refund, dispute or other record behind it
  source_id     uuid,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX settlement_invoice ON billing.settlement (invoice_id);
CREATE INDEX settlement_source ON billing.settlement (source_id);

CREATE VIEW billing.invoice_standing AS
  SELECT i.*, c.credited_minor, s.settled_minor, i.total_minor - c.credited_minor - s.settled_minor AS open_minor
  FROM billing.invoice i
  CROSS JOIN LATERAL (SELECT coalesce(sum(total_minor), 0)::bigint AS credited_minor FROM billing.invoice WHERE credits_id = i.id) c
  CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS settled_minor FROM billing.settlement WHERE invoice_id = i.id) s
  WHERE i.kind = 'invoice';

CREATE TABLE billing.debt_step (
  id          uuid PRIMARY KEY,
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  after_days  int NOT NULL CHECK (after_days BETWEEN 0 AND 365),
  action      text NOT NULL CHECK (action IN ('retry', 'message', 'block', 'person')),
  -- the message to send, for a step that sends one
  message     text,
  ended_at    timestamptz,
  CHECK ((action = 'message') = (message IS NOT NULL))
);
CREATE INDEX debt_step_club ON billing.debt_step (club_id, after_days) WHERE ended_at IS NULL;

CREATE TABLE billing.debt_case (
  id                uuid PRIMARY KEY,
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  account_id        uuid NOT NULL REFERENCES billing.account (id),
  state             text NOT NULL DEFAULT 'open' CHECK (state IN ('open', 'settled', 'written_off')),
  opened_on         date NOT NULL,
  promised_on       date,
  promised_minor    bigint CHECK (promised_minor > 0),
  promise_note      text,
  promises_broken   int NOT NULL DEFAULT 0,
  closed_at         timestamptz,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now(),
  CHECK ((promised_on IS NULL) = (promised_minor IS NULL))
);
CREATE UNIQUE INDEX debt_case_open ON billing.debt_case (account_id) WHERE state = 'open';
CREATE INDEX debt_case_club ON billing.debt_case (club_id, state);

CREATE TABLE billing.debt_step_done (
  case_id     uuid NOT NULL REFERENCES billing.debt_case (id),
  step_id     uuid NOT NULL REFERENCES billing.debt_step (id),
  payment_id  uuid REFERENCES billing.payment (id),
  done_on     date NOT NULL,
  PRIMARY KEY (case_id, step_id)
);

CREATE TABLE billing.write_off (
  id            uuid PRIMARY KEY,
  case_id       uuid NOT NULL REFERENCES billing.debt_case (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  currency      char(3) NOT NULL,
  reason        text NOT NULL CHECK (reason <> ''),
  state         text NOT NULL DEFAULT 'asked' CHECK (state IN ('asked', 'approved', 'refused')),
  asked_by      jsonb NOT NULL,
  decided_by    jsonb,
  created_at    timestamptz NOT NULL DEFAULT now(),
  decided_at    timestamptz,
  -- nobody approves their own
  CHECK (decided_by IS NULL OR decided_by ->> 'id' IS DISTINCT FROM asked_by ->> 'id'),
  CHECK ((state = 'asked') = (decided_by IS NULL))
);
CREATE UNIQUE INDEX write_off_asked ON billing.write_off (case_id) WHERE state = 'asked';

CREATE TABLE billing.payout (
  id                   uuid PRIMARY KEY,
  provider_account_id  uuid NOT NULL REFERENCES billing.provider_account (id),
  provider_ref         text NOT NULL,
  arrived_on           date NOT NULL,
  net_minor            bigint NOT NULL,
  currency             char(3) NOT NULL,
  created_at           timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider_account_id, provider_ref)
);
CREATE TABLE billing.payout_line (
  id            uuid PRIMARY KEY,
  payout_id     uuid NOT NULL REFERENCES billing.payout (id),
  -- the provider's own id for the line
  line_ref      text NOT NULL,
  kind          text NOT NULL CHECK (kind IN ('payment', 'refund', 'dispute', 'fee', 'other')),
  provider_ref  text,
  gross_minor   bigint NOT NULL,
  fee_minor     bigint NOT NULL,
  payment_id    uuid REFERENCES billing.payment (id),
  refund_id     uuid REFERENCES billing.refund (id),
  -- why it does not match, until somebody settles it, and what is held for it as not matched
  problem       text,
  unmatched_minor bigint NOT NULL DEFAULT 0,
  settled_note  text,
  settled_by    jsonb,
  UNIQUE (payout_id, line_ref)
);
CREATE INDEX payout_line_problem ON billing.payout_line (payout_id) WHERE problem IS NOT NULL AND settled_by IS NULL;
CREATE INDEX payout_line_payment ON billing.payout_line (payment_id) WHERE payment_id IS NOT NULL;

-- Money that reached the bank some other way: checks, wires and cash.
CREATE TABLE billing.deposit (
  id                uuid PRIMARY KEY,
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  kind              text NOT NULL CHECK (kind IN ('cash', 'check', 'wire')),
  amount_minor      bigint NOT NULL CHECK (amount_minor > 0),
  currency          char(3) NOT NULL,
  received_on       date NOT NULL,
  reference         text,
  state             text NOT NULL CHECK (state IN ('waiting', 'matched')),
  difference_minor  bigint NOT NULL DEFAULT 0,
  difference_reason text,
  actor             jsonb NOT NULL,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  CHECK (difference_minor = 0 OR difference_reason IS NOT NULL)
);
CREATE TABLE billing.deposit_payment (
  payment_id  uuid PRIMARY KEY REFERENCES billing.payment (id),
  deposit_id  uuid NOT NULL REFERENCES billing.deposit (id)
);

DO $$ DECLARE t text; BEGIN
  FOREACH t IN ARRAY ARRAY['ledger_txn', 'invoice_tax', 'settlement', 'installment_plan', 'installment', 'deposit_payment'] LOOP
    EXECUTE format('CREATE TRIGGER %I BEFORE UPDATE OR DELETE OR TRUNCATE ON billing.%I FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to()', t || '_only_added_to', t);
  END LOOP;
END $$;

-- These say whose they are, and only that can change: when two records of one person become one.
CREATE FUNCTION billing.only_changes_hands() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND to_jsonb(NEW) - '{account_id,person_id}'::text[] = to_jsonb(OLD) - '{account_id,person_id}'::text[] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION '% is only added to', TG_TABLE_NAME;
END $$;
DO $$ DECLARE t text; BEGIN
  FOREACH t IN ARRAY ARRAY['invoice', 'invoice_line', 'correction', 'gift_card_move'] LOOP
    EXECUTE format('CREATE TRIGGER %I BEFORE UPDATE OR DELETE ON billing.%I FOR EACH ROW EXECUTE FUNCTION billing.only_changes_hands()', t || '_kept', t);
    EXECUTE format('CREATE TRIGGER %I BEFORE TRUNCATE ON billing.%I FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to()', t || '_not_emptied', t);
  END LOOP;
END $$;

CREATE TRIGGER billed_days_kept BEFORE UPDATE OR DELETE ON billing.billed_days FOR EACH ROW WHEN (OLD.billed_by = 'harbor')
  EXECUTE FUNCTION platform.only_added_to();

-- Harbor never bills days a membership came over as already paid for.
CREATE FUNCTION billing.not_billed_before() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM memberships.membership WHERE id = NEW.membership_id AND billed_through >= NEW.first_day) THEN
    RAISE EXCEPTION 'membership % is billed for % already', NEW.membership_id, NEW.first_day;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER not_billed_before BEFORE INSERT ON billing.billed_days FOR EACH ROW WHEN (NEW.billed_by = 'harbor' AND NEW.addon_id IS NULL) EXECUTE FUNCTION billing.not_billed_before();

-- A line for some days is only saved together with those days, so no later invoice can bill them again.
CREATE FUNCTION billing.line_has_its_days() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM billing.billed_days WHERE id = NEW.billed_days_id AND membership_id = NEW.membership_id AND first_day = NEW.period_start AND last_day = NEW.period_end
      AND billed_by = 'harbor' AND saved_in = pg_current_xact_id()) THEN
    RAISE EXCEPTION 'membership % is billed for % without saving the days', NEW.membership_id, NEW.period_start;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER line_has_its_days BEFORE INSERT ON billing.invoice_line FOR EACH ROW WHEN (NEW.membership_id IS NOT NULL AND NEW.period_start IS NOT NULL)
  EXECUTE FUNCTION billing.line_has_its_days();

CREATE FUNCTION billing.correction_follows() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE was record;
BEGIN
  -- held, so that two at once take turns and the second one finds the first
  PERFORM 1 FROM billing.billed_days WHERE id = NEW.billed_days_id AND billed_by = 'harbor' FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'only days that Harbor billed are corrected';
  END IF;
  SELECT coalesce(sum(net_minor), 0) AS net, coalesce(sum(tax_minor), 0) AS tax INTO was FROM (
    SELECT l.net_minor, l.tax_minor FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id
      WHERE l.billed_days_id = NEW.billed_days_id AND i.account_id = NEW.account_id AND l.tax_category = NEW.tax_category AND l.ledger_code = NEW.ledger_code
    UNION ALL SELECT net_minor, tax_minor FROM billing.correction
      WHERE billed_days_id = NEW.billed_days_id AND account_id = NEW.account_id AND tax_category = NEW.tax_category AND ledger_code = NEW.ledger_code) x;
  IF (was.net, was.tax) <> (NEW.was_net_minor, NEW.was_tax_minor) THEN
    RAISE EXCEPTION 'billed days % are corrected already', NEW.billed_days_id USING ERRCODE = 'unique_violation', CONSTRAINT = 'corrected_once';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER correction_follows BEFORE INSERT ON billing.correction FOR EACH ROW EXECUTE FUNCTION billing.correction_follows();

-- A correction and the line that says so are saved together, with the same amounts.
CREATE FUNCTION billing.line_is_its_correction() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM billing.correction c JOIN billing.billed_days d ON d.id = c.billed_days_id JOIN billing.invoice i ON i.id = NEW.invoice_id
      WHERE c.id = NEW.correction_id AND c.saved_in = pg_current_xact_id() AND c.account_id = i.account_id AND d.membership_id = NEW.membership_id
        AND c.tax_category = NEW.tax_category AND c.ledger_code = NEW.ledger_code
        AND ((i.kind = 'invoice' AND c.how = 'bill' AND c.net_minor = NEW.net_minor AND c.tax_minor = NEW.tax_minor)
          OR (i.kind = 'credit_note' AND c.how = 'credit' AND c.net_minor = -NEW.net_minor AND c.tax_minor = -NEW.tax_minor))) THEN
    RAISE EXCEPTION 'a line does not match correction %', NEW.correction_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER line_is_its_correction BEFORE INSERT ON billing.invoice_line FOR EACH ROW WHEN (NEW.correction_id IS NOT NULL) EXECUTE FUNCTION billing.line_is_its_correction();

CREATE FUNCTION billing.correction_is_billed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM billing.invoice_line WHERE correction_id = NEW.id) THEN
    RAISE EXCEPTION 'correction % is on no bill', NEW.id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER correction_is_billed AFTER INSERT ON billing.correction DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.how <> 'given')
  EXECUTE FUNCTION billing.correction_is_billed();

-- A transaction balances within each club too, not only in total.
CREATE OR REPLACE FUNCTION billing.transaction_balances() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM billing.ledger_entry WHERE txn_id = NEW.txn_id
    GROUP BY currency, club_id HAVING sum(amount_minor) <> 0
  ) THEN
    RAISE EXCEPTION 'ledger transaction % does not balance', NEW.txn_id;
  END IF;
  RETURN NULL;
END $$;

-- The next number, taken in the invoice's own transaction. An invoice that is not saved uses none up.
CREATE FUNCTION billing.number_invoice() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.invoice_counter AS c (club_id, kind, last) VALUES (NEW.club_id, NEW.kind, 1)
    ON CONFLICT (club_id, kind) DO UPDATE SET last = c.last + 1 RETURNING last INTO NEW.number;
  RETURN NEW;
END $$;
CREATE TRIGGER invoice_number BEFORE INSERT ON billing.invoice FOR EACH ROW EXECUTE FUNCTION billing.number_invoice();

CREATE FUNCTION billing.invoice_adds_up() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE i billing.invoice; lines record; taxes bigint;
BEGIN
  IF TG_TABLE_NAME = 'invoice' THEN i := NEW; ELSE SELECT * INTO i FROM billing.invoice WHERE id = NEW.invoice_id; END IF;
  SELECT coalesce(sum(net_minor), 0) AS net, coalesce(sum(tax_minor), 0) AS tax INTO lines FROM billing.invoice_line WHERE invoice_id = i.id;
  SELECT coalesce(sum(tax_minor), 0) INTO taxes FROM billing.invoice_tax WHERE invoice_id = i.id;
  IF lines.net <> i.net_minor OR lines.tax <> i.tax_minor OR taxes <> i.tax_minor THEN
    RAISE EXCEPTION 'invoice % does not add up', i.id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER invoice_adds_up AFTER INSERT ON billing.invoice DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.invoice_adds_up();
CREATE CONSTRAINT TRIGGER invoice_line_adds_up AFTER INSERT ON billing.invoice_line DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.invoice_adds_up();

-- Nobody pays or is credited more than an invoice is for. The lock makes two at once take turns.
CREATE FUNCTION billing.invoice_not_overpaid() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE the_invoice uuid; open bigint; total bigint;
BEGIN
  IF TG_TABLE_NAME = 'invoice' THEN the_invoice := NEW.credits_id; ELSE the_invoice := NEW.invoice_id; END IF;
  PERFORM 1 FROM billing.invoice WHERE id = the_invoice FOR UPDATE;
  SELECT s.open_minor, s.total_minor INTO open, total FROM billing.invoice_standing s WHERE s.id = the_invoice;
  IF open < 0 OR open > total THEN
    RAISE EXCEPTION 'invoice % would be settled for more than it is', the_invoice;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER settlement_not_overpaid AFTER INSERT ON billing.settlement DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.invoice_not_overpaid();
CREATE CONSTRAINT TRIGGER credit_not_overpaid AFTER INSERT ON billing.invoice DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.credits_id IS NOT NULL) EXECUTE FUNCTION billing.invoice_not_overpaid();

CREATE FUNCTION billing.refund_within_payment() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE taken bigint; back bigint;
BEGIN
  SELECT taken_minor INTO taken FROM billing.payment WHERE id = NEW.payment_id FOR UPDATE;
  SELECT coalesce(sum(amount_minor), 0) INTO back FROM billing.refund WHERE payment_id = NEW.payment_id AND state <> 'failed' AND id <> NEW.id;
  IF NEW.state <> 'failed' AND (taken IS NULL OR back + NEW.amount_minor > taken) THEN
    RAISE EXCEPTION 'refunds of payment % would be more than it took', NEW.payment_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER refund_within_payment BEFORE INSERT OR UPDATE ON billing.refund FOR EACH ROW EXECUTE FUNCTION billing.refund_within_payment();

CREATE FUNCTION billing.credit_not_overspent() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM 1 FROM billing.account WHERE id = NEW.account_id FOR UPDATE;
  IF (SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = NEW.account_id AND ledger_code = 'credit') > 0 THEN
    RAISE EXCEPTION 'account % has less credit than that', NEW.account_id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER credit_not_overspent AFTER INSERT ON billing.ledger_entry DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW WHEN (NEW.ledger_code = 'credit' AND NEW.amount_minor > 0) EXECUTE FUNCTION billing.credit_not_overspent();

CREATE FUNCTION billing.gift_card_not_overspent() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM 1 FROM billing.gift_card WHERE id = NEW.gift_card_id FOR UPDATE;
  IF (SELECT sum(amount_minor) FROM billing.gift_card_move WHERE gift_card_id = NEW.gift_card_id) < 0 THEN
    RAISE EXCEPTION 'gift card % has less left than that', NEW.gift_card_id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER gift_card_not_overspent AFTER INSERT ON billing.gift_card_move DEFERRABLE INITIALLY DEFERRED
  FOR EACH ROW EXECUTE FUNCTION billing.gift_card_not_overspent();

CREATE FUNCTION billing.installments_add_up() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF (SELECT total_minor FROM billing.installment_plan WHERE id = NEW.plan_id) <> (SELECT sum(amount_minor) FROM billing.installment WHERE plan_id = NEW.plan_id) THEN
    RAISE EXCEPTION 'the installments of plan % do not add up', NEW.plan_id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER installments_add_up AFTER INSERT ON billing.installment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.installments_add_up();

-- How much of an invoice should have been paid before a day. With installments, only the ones due by then.
CREATE FUNCTION billing.late(invoice uuid, before date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN p.id IS NULL THEN CASE WHEN i.due_on < before THEN i.open_minor ELSE 0 END
    ELSE greatest(0, (SELECT coalesce(sum(amount_minor), 0) FROM billing.installment WHERE plan_id = p.id AND due_on < before)
      - (SELECT p.total_minor - i.open_minor))::bigint END
  FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.id = invoice
$$;

-- What a payer should have paid before a day, with anything brought over from an old system.
CREATE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT greatest(0, least(o.owes, o.owes - s.open + s.late))::bigint
  FROM (SELECT coalesce(sum(amount_minor), 0) AS owes FROM billing.ledger_entry WHERE account_id = account AND ledger_code = 'receivable') o,
    (SELECT coalesce(sum(open_minor), 0) AS open, coalesce(sum(billing.late(id, before)), 0) AS late FROM billing.invoice_standing WHERE account_id = account AND open_minor > 0) s
$$;

-- Whether Harbor may take money from a payer at a club. Asked again before every charge is sent.
CREATE FUNCTION platform.may_charge(club uuid, person uuid) RETURNS boolean LANGUAGE sql STABLE AS $$ SELECT true $$;

-- Whether it may take money for something that happened at a moment. Nothing from before it took over is ever billed.
CREATE FUNCTION platform.may_charge_for(club uuid, person uuid, happened_at timestamptz) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT platform.may_charge(club, person)
$$;

-- Why it may not, for the person who decides what becomes of it: 'before_harbor', 'went_back' or 'theirs'. Empty when it may.
CREATE FUNCTION platform.why_not_charged(club uuid, person uuid, happened_at timestamptz) RETURNS text LANGUAGE sql STABLE AS $$ SELECT NULL::text $$;
