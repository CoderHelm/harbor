-- The first schema: people, plans, memberships, balances, and moving data in and out.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE SCHEMA platform;
CREATE SCHEMA people;
CREATE SCHEMA catalog;
CREATE SCHEMA memberships;
CREATE SCHEMA billing;

-- ---------------------------------------------------------------- platform

CREATE TABLE platform.club (
  id          uuid PRIMARY KEY,
  name        text NOT NULL,
  time_zone   text NOT NULL,
  currency    char(3) NOT NULL,
  country     char(2) NOT NULL,
  state       text NOT NULL DEFAULT 'open' CHECK (state IN ('planned', 'open', 'closed')),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform.staff_user (
  id              uuid PRIMARY KEY,
  email           text NOT NULL,
  name            text NOT NULL,
  role            text NOT NULL DEFAULT 'admin' CHECK (role IN ('admin')),
  last_sign_in_at timestamptz,
  disabled_at     timestamptz,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX staff_user_email ON platform.staff_user (lower(email));

-- A link that signs one person in, once.
CREATE TABLE platform.sign_in_link (
  token_hash    text PRIMARY KEY,
  staff_user_id uuid NOT NULL REFERENCES platform.staff_user (id),
  expires_at    timestamptz NOT NULL,
  used_at       timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform.staff_session (
  token_hash    text PRIMARY KEY,
  staff_user_id uuid NOT NULL REFERENCES platform.staff_user (id),
  expires_at    timestamptz NOT NULL,
  ended_at      timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform.api_key (
  id           uuid PRIMARY KEY,
  name         text NOT NULL,
  key_prefix   text NOT NULL,
  key_hash     text NOT NULL UNIQUE,
  permissions  text[] NOT NULL,
  expires_at   timestamptz,
  revoked_at   timestamptz,
  created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform.audit_log (
  id            uuid PRIMARY KEY,
  occurred_at   timestamptz NOT NULL DEFAULT now(),
  actor         jsonb NOT NULL,
  action        text NOT NULL,
  subject_type  text NOT NULL,
  subject_id    uuid NOT NULL,
  person_id     uuid,
  before        jsonb,
  after         jsonb
);
CREATE INDEX audit_log_time ON platform.audit_log (occurred_at DESC, id DESC);
CREATE INDEX audit_log_person ON platform.audit_log (person_id, occurred_at DESC) WHERE person_id IS NOT NULL;

-- An event, saved in the same transaction as its change.
CREATE TABLE platform.outbox_event (
  id            uuid PRIMARY KEY,
  occurred_at   timestamptz NOT NULL DEFAULT now(),
  type          text NOT NULL,
  version       int NOT NULL DEFAULT 1,
  subject_type  text NOT NULL,
  subject_id    uuid NOT NULL,
  sequence      int NOT NULL,
  actor         jsonb NOT NULL,
  data          jsonb NOT NULL,
  published_at  timestamptz
);
CREATE INDEX outbox_unpublished ON platform.outbox_event (id) WHERE published_at IS NULL;

-- A change request already answered.
CREATE TABLE platform.request_key (
  caller        text NOT NULL,
  key           text NOT NULL,
  request_hash  text NOT NULL,
  status_code   int,
  etag          int,
  response      jsonb,
  expires_at    timestamptz NOT NULL,
  PRIMARY KEY (caller, key)
);
CREATE INDEX request_key_expiry ON platform.request_key (expires_at);

CREATE TABLE platform.import_batch (
  id            uuid PRIMARY KEY,
  source        text,
  name          text NOT NULL,
  state         text NOT NULL CHECK (state IN ('receiving', 'checking', 'ready', 'loading', 'done', 'failed')),
  overwrite     boolean NOT NULL DEFAULT false,
  -- what the check found and the preview expects, by file
  preview       jsonb,
  -- what was written so far, by file. Changed in the same transaction as the rows
  counts        jsonb NOT NULL DEFAULT '{}',
  rows_total    int NOT NULL DEFAULT 0,
  rows_done     int NOT NULL DEFAULT 0,
  reconcile     jsonb,
  failure       text,
  started_by    jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  finished_at   timestamptz,
  files_removed_at timestamptz
);
CREATE INDEX import_batch_time ON platform.import_batch (created_at DESC);

CREATE TABLE platform.import_file (
  batch_id    uuid NOT NULL REFERENCES platform.import_batch (id),
  name        text NOT NULL,
  object_key  text NOT NULL,
  size_bytes  bigint NOT NULL,
  PRIMARY KEY (batch_id, name)
);

-- What a row in the old system became here.
CREATE TABLE platform.import_record (
  source          text NOT NULL,
  file            text NOT NULL,
  source_key      text NOT NULL,
  fingerprint     text NOT NULL,
  target_id       uuid NOT NULL,
  -- the target's version after the load. A higher one now means it was changed in Harbor
  target_version  int NOT NULL,
  batch_id        uuid NOT NULL REFERENCES platform.import_batch (id),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (source, file, source_key)
);
CREATE INDEX import_record_target ON platform.import_record (target_id);

CREATE TABLE platform.import_problem (
  id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  batch_id    uuid NOT NULL REFERENCES platform.import_batch (id),
  severity    text NOT NULL CHECK (severity IN ('refused', 'warning')),
  file        text NOT NULL,
  line        bigint,
  source_key  text,
  column_name text,
  message     text NOT NULL
);
CREATE INDEX import_problem_batch ON platform.import_problem (batch_id, id);

CREATE TABLE platform.export (
  id           uuid PRIMARY KEY,
  state        text NOT NULL CHECK (state IN ('writing', 'done', 'failed')),
  object_key   text,
  size_bytes   bigint,
  rows_total   bigint,
  started_by   jsonb NOT NULL,
  created_at   timestamptz NOT NULL DEFAULT now(),
  finished_at  timestamptz,
  file_removed_at timestamptz
);

-- ------------------------------------------------------------------ people

CREATE TABLE people.person (
  id              uuid PRIMARY KEY,
  first_name      text NOT NULL CHECK (first_name <> ''),
  last_name       text NOT NULL CHECK (last_name <> ''),
  preferred_name  text,
  birth_date      date,
  category        text,
  home_club_id    uuid REFERENCES platform.club (id),
  status          text NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'closed')),
  joined_on       date,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX person_sort ON people.person (lower(last_name), lower(first_name), id);
CREATE INDEX person_search ON people.person USING gin
  (lower(first_name || ' ' || last_name || ' ' || coalesce(preferred_name, '')) gin_trgm_ops);

CREATE TABLE people.person_contact (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  kind        text NOT NULL CHECK (kind IN ('email', 'phone', 'address')),
  value       text,
  label       text,
  line1       text,
  line2       text,
  city        text,
  region      text,
  postal_code text,
  country     char(2),
  is_primary  boolean NOT NULL DEFAULT false,
  ended_at    timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind = 'address') = (value IS NULL))
);
CREATE UNIQUE INDEX person_contact_primary ON people.person_contact (person_id, kind) WHERE is_primary AND ended_at IS NULL;
CREATE INDEX person_contact_person ON people.person_contact (person_id);
CREATE INDEX person_contact_search ON people.person_contact USING gin (value gin_trgm_ops) WHERE value IS NOT NULL;

CREATE TABLE people.person_external_ref (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  system      text NOT NULL,
  value       text NOT NULL,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (system, value)
);
CREATE INDEX person_external_ref_person ON people.person_external_ref (person_id);
CREATE INDEX person_external_ref_value ON people.person_external_ref (lower(value));

CREATE TABLE people.household (
  id                uuid PRIMARY KEY,
  name              text NOT NULL,
  primary_person_id uuid NOT NULL REFERENCES people.person (id),
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE people.household_member (
  id            uuid PRIMARY KEY,
  household_id  uuid NOT NULL REFERENCES people.household (id),
  person_id     uuid NOT NULL REFERENCES people.person (id),
  role          text NOT NULL DEFAULT 'other' CHECK (role IN ('primary', 'partner', 'child', 'other')),
  joined_on     date,
  left_on       date,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (left_on >= joined_on)
);
CREATE UNIQUE INDEX household_member_live ON people.household_member (household_id, person_id) WHERE left_on IS NULL;
CREATE INDEX household_member_person ON people.household_member (person_id);

CREATE TABLE people.relationship_kind (
  code            text PRIMARY KEY,
  name            text NOT NULL,
  inverse_name    text NOT NULL,
  default_rights  text[] NOT NULL
);
INSERT INTO people.relationship_kind VALUES
  ('guardian', 'Guardian of', 'Child of', '{book_for,pay_for,pick_up,sign_for,view}'),
  ('partner', 'Partner of', 'Partner of', '{view}'),
  ('caregiver', 'Caregiver of', 'Cared for by', '{book_for,pick_up,view}'),
  ('booking_delegate', 'Books for', 'Booked for by', '{book_for}'),
  ('payer', 'Pays for', 'Paid for by', '{pay_for}');

CREATE TABLE people.relationship (
  id              uuid PRIMARY KEY,
  from_person_id  uuid NOT NULL REFERENCES people.person (id),
  to_person_id    uuid NOT NULL REFERENCES people.person (id),
  kind            text NOT NULL REFERENCES people.relationship_kind (code),
  rights          text[] NOT NULL CHECK (rights <@ ARRAY['book_for', 'pay_for', 'view', 'sign_for', 'pick_up']),
  starts_on       date,
  ends_on         date,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  CHECK (from_person_id <> to_person_id),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX relationship_from ON people.relationship (from_person_id);
CREATE INDEX relationship_to ON people.relationship (to_person_id);

CREATE TABLE people.person_note (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  body        text NOT NULL CHECK (body <> ''),
  author      text,
  written_at  timestamptz NOT NULL DEFAULT now(),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX person_note_person ON people.person_note (person_id, written_at DESC);

-- ----------------------------------------------------------------- catalog

CREATE TABLE catalog.plan (
  id                uuid PRIMARY KEY,
  name              text NOT NULL,
  description       text,
  billing_cadence   text NOT NULL CHECK (billing_cadence IN ('once', 'monthly', 'yearly')),
  commitment_months int CHECK (commitment_months >= 0),
  notice_days       int CHECK (notice_days >= 0),
  people_covered    int NOT NULL DEFAULT 1 CHECK (people_covered > 0),
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL DEFAULT now()
);

-- ----------------------------------------------------------------- billing

-- Who pays, at which club.
CREATE TABLE billing.account (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  currency    char(3) NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (person_id, club_id, currency)
);

CREATE TABLE billing.payment_method (
  id          uuid PRIMARY KEY,
  account_id  uuid NOT NULL REFERENCES billing.account (id),
  provider    text NOT NULL,
  token_ref   text NOT NULL,
  payer_ref   text,
  kind        text NOT NULL CHECK (kind IN ('card', 'bank')),
  label       text,
  expires_on  date,
  is_default  boolean NOT NULL DEFAULT false,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider, token_ref)
);
CREATE UNIQUE INDEX payment_method_default ON billing.payment_method (account_id) WHERE is_default;

CREATE TABLE billing.ledger_account (
  code  text PRIMARY KEY,
  name  text NOT NULL,
  kind  text NOT NULL CHECK (kind IN ('asset', 'liability', 'income', 'expense', 'equity'))
);
INSERT INTO billing.ledger_account VALUES
  ('receivable', 'Owed by members', 'asset'),
  ('opening', 'Opening balances', 'equity');

-- What a payer owed when they were brought in.
CREATE TABLE billing.opening_balance (
  id            uuid PRIMARY KEY,
  account_id    uuid NOT NULL UNIQUE REFERENCES billing.account (id),
  amount_minor  bigint NOT NULL,
  as_of         date NOT NULL,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE billing.ledger_entry (
  id            uuid PRIMARY KEY,
  txn_id        uuid NOT NULL,
  entry_date    date NOT NULL,
  ledger_code   text NOT NULL REFERENCES billing.ledger_account (code),
  account_id    uuid REFERENCES billing.account (id),
  amount_minor  bigint NOT NULL,
  currency      char(3) NOT NULL,
  memo          text,
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX ledger_entry_txn ON billing.ledger_entry (txn_id);
CREATE INDEX ledger_entry_account ON billing.ledger_entry (account_id, entry_date) WHERE account_id IS NOT NULL;

-- ------------------------------------------------------------- memberships

CREATE TABLE memberships.membership (
  id                  uuid PRIMARY KEY,
  account_id          uuid NOT NULL REFERENCES billing.account (id),
  plan_id             uuid NOT NULL REFERENCES catalog.plan (id),
  club_id             uuid NOT NULL REFERENCES platform.club (id),
  state               text NOT NULL CHECK (state IN ('pending', 'active', 'frozen', 'ended')),
  starts_on           date NOT NULL,
  ends_on             date,
  commitment_ends_on  date,
  billed_through      date,
  version             int NOT NULL DEFAULT 1,
  created_at          timestamptz NOT NULL DEFAULT now(),
  updated_at          timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on),
  CHECK (state <> 'ended' OR ends_on IS NOT NULL)
);
CREATE INDEX membership_account ON memberships.membership (account_id);
CREATE INDEX membership_club ON memberships.membership (club_id, state);
CREATE INDEX membership_plan ON memberships.membership (plan_id, state);

CREATE TABLE memberships.membership_price_line (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  amount_minor  bigint NOT NULL,
  currency      char(3) NOT NULL,
  reason        text NOT NULL CHECK (reason IN ('imported', 'list_price', 'promotion', 'staff_override', 'complimentary')),
  note          text,
  starts_on     date NOT NULL,
  ends_on       date,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on),
  CHECK (reason NOT IN ('staff_override', 'complimentary') OR note IS NOT NULL)
);
CREATE INDEX membership_price_line_membership ON memberships.membership_price_line (membership_id);
CREATE UNIQUE INDEX membership_price_line_imported ON memberships.membership_price_line (membership_id) WHERE reason = 'imported';

CREATE TABLE memberships.membership_person (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  person_id     uuid NOT NULL REFERENCES people.person (id),
  role          text NOT NULL DEFAULT 'holder' CHECK (role IN ('holder', 'covered')),
  starts_on     date NOT NULL,
  ends_on       date,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE UNIQUE INDEX membership_person_live ON memberships.membership_person (membership_id, person_id) WHERE ends_on IS NULL;
CREATE INDEX membership_person_person ON memberships.membership_person (person_id);

CREATE TABLE memberships.membership_freeze (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  starts_on     date NOT NULL,
  ends_on       date,
  reason        text,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX membership_freeze_membership ON memberships.membership_freeze (membership_id);

-- ------------------------------------------- what the database itself refuses

CREATE FUNCTION platform.only_added_to() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION '%.% is only added to', TG_TABLE_SCHEMA, TG_TABLE_NAME;
END $$;

CREATE TRIGGER ledger_entry_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON billing.ledger_entry
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
CREATE TRIGGER audit_log_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON platform.audit_log
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

CREATE FUNCTION billing.transaction_balances() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (
    SELECT 1 FROM billing.ledger_entry WHERE txn_id = NEW.txn_id
    GROUP BY currency HAVING sum(amount_minor) <> 0
  ) THEN
    RAISE EXCEPTION 'ledger transaction % does not balance', NEW.txn_id;
  END IF;
  RETURN NULL;
END $$;

CREATE CONSTRAINT TRIGGER ledger_entry_balances AFTER INSERT ON billing.ledger_entry
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION billing.transaction_balances();
