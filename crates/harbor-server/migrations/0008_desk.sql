-- The front desk: coming in, machines, stock and sales, documents, messages and webhooks.
CREATE SCHEMA access;
CREATE SCHEMA desk;
CREATE SCHEMA documents;
CREATE SCHEMA messages;

-- The key that signs entry codes and allow lists. Machines hold only the public half.
CREATE TABLE access.signing_key (
  id          uuid PRIMARY KEY,
  secret      bytea NOT NULL,
  public_key  bytea NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  retired_at  timestamptz
);
CREATE UNIQUE INDEX signing_key_live ON access.signing_key ((true)) WHERE retired_at IS NULL;

-- What a club chose about coming in. A club without a row has these defaults.
CREATE TABLE access.club_rule (
  club_id             uuid PRIMARY KEY REFERENCES platform.club (id),
  -- owing more than this stops someone. Empty never does
  owes_limit_minor    bigint CHECK (owes_limit_minor >= 0),
  code_seconds        int NOT NULL DEFAULT 30 CHECK (code_seconds BETWEEN 10 AND 300),
  allow_list_hours    int NOT NULL DEFAULT 24 CHECK (allow_list_hours BETWEEN 1 AND 168),
  guest_passes_month  int NOT NULL DEFAULT 2 CHECK (guest_passes_month >= 0),
  version             int NOT NULL DEFAULT 1,
  updated_at          timestamptz NOT NULL DEFAULT now()
);

-- Where and when a plan opens the door. A plan without a row opens its own club at any time.
CREATE TABLE access.plan_access (
  id          uuid PRIMARY KEY,
  plan_id     uuid NOT NULL REFERENCES catalog.plan (id),
  every_club  boolean NOT NULL DEFAULT false,
  -- 1 is Monday and 7 is Sunday
  days        int[] NOT NULL DEFAULT '{1,2,3,4,5,6,7}' CHECK (days <@ ARRAY[1, 2, 3, 4, 5, 6, 7] AND cardinality(days) > 0),
  -- minutes after midnight at the club. 1440 is the end of the day
  opens       int NOT NULL DEFAULT 0 CHECK (opens >= 0),
  closes      int NOT NULL DEFAULT 1440 CHECK (closes <= 1440),
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (closes > opens)
);
CREATE INDEX plan_access_plan ON access.plan_access (plan_id);

-- Which keys from an old system are printed on a card or a band.
CREATE TABLE access.card_system (system text PRIMARY KEY);
INSERT INTO access.card_system VALUES ('card'), ('barcode');

CREATE TABLE access.entry_credential (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  kind        text NOT NULL CHECK (kind IN ('card', 'band', 'barcode')),
  value       text NOT NULL CHECK (value = btrim(value) AND value <> ''),
  ended_at    timestamptz,
  ended_why   text,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CHECK ((ended_at IS NULL) = (ended_why IS NULL))
);
CREATE UNIQUE INDEX entry_credential_live ON access.entry_credential (lower(value)) WHERE ended_at IS NULL;
CREATE INDEX entry_credential_value ON access.entry_credential (lower(value));
CREATE INDEX entry_credential_person ON access.entry_credential (person_id);

-- A desk or a door people come in by.
CREATE TABLE access.point (
  id          uuid PRIMARY KEY,
  club_id     uuid NOT NULL REFERENCES platform.club (id),
  name        text NOT NULL CHECK (name <> ''),
  kind        text NOT NULL CHECK (kind IN ('desk', 'door')),
  closed_at   timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX point_name ON access.point (club_id, lower(name)) WHERE closed_at IS NULL;

CREATE TABLE access.machine_kind (code text PRIMARY KEY, name text NOT NULL);
INSERT INTO access.machine_kind VALUES
  ('desk', 'Desk computer'), ('door', 'Door controller'), ('gate', 'Gate or turnstile');

CREATE TABLE access.machine (
  id                uuid PRIMARY KEY,
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  point_id          uuid NOT NULL REFERENCES access.point (id),
  name              text NOT NULL CHECK (name <> ''),
  kind              text NOT NULL REFERENCES access.machine_kind (code),
  -- a code that pairs it once
  pair_hash         text UNIQUE,
  pair_expires_at   timestamptz,
  paired_at         timestamptz,
  key_hash          text UNIQUE,
  program_version   text,
  platform          text,
  devices           jsonb NOT NULL DEFAULT '[]',
  last_seen_at      timestamptz,
  -- the last entry taken from it, so what is sent twice is kept once
  last_sequence     bigint NOT NULL DEFAULT 0,
  switched_off_at   timestamptz,
  switched_off_why  text,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now(),
  -- a machine that is off holds no key
  CHECK (switched_off_at IS NULL OR (key_hash IS NULL AND pair_hash IS NULL AND switched_off_why IS NOT NULL))
);
CREATE INDEX machine_club ON access.machine (club_id);

CREATE TABLE access.guest_pass (
  id              uuid PRIMARY KEY,
  club_id         uuid NOT NULL REFERENCES platform.club (id),
  host_person_id  uuid REFERENCES people.person (id),
  name            text NOT NULL CHECK (name <> ''),
  contact         text,
  valid_on        date NOT NULL,
  -- over what the plan gives, and why
  extra_reason    text,
  used_at         timestamptz,
  cancelled_at    timestamptz,
  made_by         jsonb NOT NULL,
  created_at      timestamptz NOT NULL DEFAULT now(),
  CHECK (used_at IS NULL OR cancelled_at IS NULL)
);
CREATE INDEX guest_pass_club ON access.guest_pass (club_id, valid_on);
CREATE INDEX guest_pass_host ON access.guest_pass (host_person_id, valid_on);

CREATE TABLE access.entry (
  id            uuid PRIMARY KEY,
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  point_id      uuid REFERENCES access.point (id),
  machine_id    uuid REFERENCES access.machine (id),
  sequence      bigint,
  person_id     uuid REFERENCES people.person (id),
  guest_pass_id uuid REFERENCES access.guest_pass (id),
  let_in        boolean NOT NULL,
  how           text NOT NULL CHECK (how IN ('code', 'card', 'no_card', 'guest')),
  -- what may_enter said, and in words
  reason        text NOT NULL,
  words         text NOT NULL,
  -- let in though Harbor said no: needs a reason
  overruled     boolean NOT NULL DEFAULT false,
  note          text,
  offline       boolean NOT NULL DEFAULT false,
  actor         jsonb NOT NULL,
  happened_at   timestamptz NOT NULL,
  recorded_at   timestamptz NOT NULL DEFAULT now(),
  CHECK (NOT overruled OR (let_in AND note IS NOT NULL AND btrim(note) <> '')),
  CHECK ((machine_id IS NULL) = (sequence IS NULL)),
  UNIQUE (machine_id, sequence)
);
CREATE INDEX entry_club ON access.entry (club_id, happened_at DESC);
CREATE INDEX entry_person ON access.entry (person_id, happened_at DESC) WHERE person_id IS NOT NULL;
CREATE INDEX entry_guest ON access.entry (guest_pass_id) WHERE guest_pass_id IS NOT NULL;

-- An entry written by mistake. The entry stays, and is no longer counted.
CREATE TABLE access.entry_undone (
  entry_id    uuid PRIMARY KEY REFERENCES access.entry (id),
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE people.person_photo (
  person_id     uuid PRIMARY KEY REFERENCES people.person (id),
  object_key    text NOT NULL,
  content_type  text NOT NULL CHECK (content_type IN ('image/jpeg', 'image/png', 'image/webp')),
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE people.person_note ADD COLUMN author_id uuid;
ALTER TABLE people.person_note ADD COLUMN club_id uuid REFERENCES platform.club (id);
-- everyone who may read people, or only staff of the note's club
ALTER TABLE people.person_note ADD COLUMN visible_to text NOT NULL DEFAULT 'everyone' CHECK (visible_to IN ('everyone', 'club'));
ALTER TABLE people.person_note ADD CONSTRAINT person_note_club CHECK (visible_to = 'everyone' OR club_id IS NOT NULL);
-- shown at the desk when the person comes in, until someone has dealt with it
ALTER TABLE people.person_note ADD COLUMN at_desk boolean NOT NULL DEFAULT false;
CREATE INDEX person_note_at_desk ON people.person_note (person_id) WHERE at_desk;

CREATE TABLE desk.item (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  category    text,
  -- a towel is counted, a racket restring is not
  counted     boolean NOT NULL DEFAULT true,
  retired_at  timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE desk.item_barcode (
  barcode     text PRIMARY KEY CHECK (barcode = btrim(barcode) AND barcode <> ''),
  item_id     uuid NOT NULL REFERENCES desk.item (id)
);
CREATE INDEX item_barcode_item ON desk.item_barcode (item_id);

-- An item at a club: its price there, and how many are on hand.
CREATE TABLE desk.item_club (
  item_id       uuid NOT NULL REFERENCES desk.item (id),
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  price_minor   bigint NOT NULL CHECK (price_minor >= 0),
  currency      char(3) NOT NULL,
  -- hundredths of a percent, added to the price
  tax_rate      int NOT NULL DEFAULT 0 CHECK (tax_rate BETWEEN 0 AND 10000),
  -- always the sum of the movements: a trigger keeps it
  on_hand       int NOT NULL DEFAULT 0,
  low_at        int CHECK (low_at >= 0),
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (item_id, club_id)
);

CREATE TABLE desk.pay_method (
  code      text PRIMARY KEY,
  name      text NOT NULL,
  position  int NOT NULL,
  asks      text
);
INSERT INTO desk.pay_method VALUES
  ('card_terminal', 'Card', 1, NULL), ('cash', 'Cash', 2, NULL), ('on_account', 'On account', 3, NULL),
  ('credit', 'Account credit', 4, NULL), ('gift_card', 'Gift card', 5, 'Gift card number'),
  ('check', 'Check', 6, 'Check number'), ('wire', 'Wire', 7, 'Reference from the bank');

CREATE TABLE desk.club_pay_method (
  club_id   uuid NOT NULL REFERENCES platform.club (id),
  method    text NOT NULL REFERENCES desk.pay_method (code),
  PRIMARY KEY (club_id, method)
);

CREATE TABLE desk.drawer (
  id                uuid PRIMARY KEY,
  club_id           uuid NOT NULL REFERENCES platform.club (id),
  point_id          uuid NOT NULL REFERENCES access.point (id),
  currency          char(3) NOT NULL,
  float_minor       bigint NOT NULL CHECK (float_minor >= 0),
  opened_by         jsonb NOT NULL,
  opened_at         timestamptz NOT NULL DEFAULT now(),
  expected_minor    bigint,
  counted_minor     bigint CHECK (counted_minor >= 0),
  note              text,
  closed_by         jsonb,
  closed_at         timestamptz,
  version           int NOT NULL DEFAULT 1,
  CHECK ((closed_at IS NULL) = (counted_minor IS NULL) AND (closed_at IS NULL) = (expected_minor IS NULL)),
  CHECK (counted_minor = expected_minor OR note IS NOT NULL)
);
CREATE UNIQUE INDEX drawer_open ON desk.drawer (point_id) WHERE closed_at IS NULL;

CREATE TABLE desk.sale (
  id            uuid PRIMARY KEY,
  number        bigint GENERATED ALWAYS AS IDENTITY,
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  point_id      uuid REFERENCES access.point (id),
  -- a return gives money back for lines of an earlier sale. A payment settles what an account owes
  kind          text NOT NULL CHECK (kind IN ('sale', 'return', 'payment')),
  returns_id    uuid REFERENCES desk.sale (id),
  person_id     uuid REFERENCES people.person (id),
  currency      char(3) NOT NULL,
  net_minor     bigint NOT NULL CHECK (net_minor >= 0),
  tax_minor     bigint NOT NULL CHECK (tax_minor >= 0),
  total_minor   bigint NOT NULL CHECK (total_minor = net_minor + tax_minor),
  reason        text,
  ledger_txn    uuid NOT NULL,
  sold_on       date NOT NULL,
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind = 'return') = (returns_id IS NOT NULL)),
  CHECK (kind <> 'return' OR reason IS NOT NULL)
);
CREATE INDEX sale_club ON desk.sale (club_id, created_at DESC);
CREATE INDEX sale_person ON desk.sale (person_id, created_at DESC) WHERE person_id IS NOT NULL;
CREATE INDEX sale_returns ON desk.sale (returns_id) WHERE returns_id IS NOT NULL;

CREATE TABLE desk.sale_line (
  id              uuid PRIMARY KEY,
  sale_id         uuid NOT NULL REFERENCES desk.sale (id),
  item_id         uuid NOT NULL REFERENCES desk.item (id),
  name            text NOT NULL,
  quantity        int NOT NULL CHECK (quantity > 0),
  unit_minor      bigint NOT NULL CHECK (unit_minor >= 0),
  off_minor       bigint NOT NULL DEFAULT 0 CHECK (off_minor BETWEEN 0 AND unit_minor * quantity),
  off_reason      text,
  tax_minor       bigint NOT NULL CHECK (tax_minor >= 0),
  returns_line_id uuid REFERENCES desk.sale_line (id),
  CHECK (off_minor = 0 OR off_reason IS NOT NULL)
);
CREATE INDEX sale_line_sale ON desk.sale_line (sale_id);
CREATE INDEX sale_line_returns ON desk.sale_line (returns_line_id) WHERE returns_line_id IS NOT NULL;

CREATE TABLE desk.sale_payment (
  id            uuid PRIMARY KEY,
  sale_id       uuid NOT NULL REFERENCES desk.sale (id),
  method        text NOT NULL REFERENCES desk.pay_method (code),
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  account_id    uuid REFERENCES billing.account (id),
  drawer_id     uuid REFERENCES desk.drawer (id),
  reference     text,
  CHECK ((method = 'cash') = (drawer_id IS NOT NULL)),
  CHECK (method <> 'on_account' OR account_id IS NOT NULL)
);
CREATE INDEX sale_payment_sale ON desk.sale_payment (sale_id);
CREATE INDEX sale_payment_drawer ON desk.sale_payment (drawer_id) WHERE drawer_id IS NOT NULL;

CREATE TABLE desk.stock_movement (
  id          uuid PRIMARY KEY,
  item_id     uuid NOT NULL,
  club_id     uuid NOT NULL,
  kind        text NOT NULL CHECK (kind IN ('delivery', 'sale', 'return', 'recount', 'adjustment', 'transfer', 'write_off')),
  -- what it added, or took away when negative. A recount that agreed is zero
  quantity    int NOT NULL CHECK (quantity <> 0 OR kind = 'recount'),
  reason      text,
  sale_id     uuid REFERENCES desk.sale (id),
  -- the two sides of a transfer share it
  transfer_id uuid,
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (item_id, club_id) REFERENCES desk.item_club (item_id, club_id),
  CHECK (kind NOT IN ('adjustment', 'write_off') OR reason IS NOT NULL),
  CHECK (kind <> 'write_off' OR quantity < 0),
  CHECK ((kind = 'transfer') = (transfer_id IS NOT NULL)),
  CHECK ((kind IN ('sale', 'return')) = (sale_id IS NOT NULL))
);
CREATE INDEX stock_movement_item ON desk.stock_movement (item_id, club_id, id DESC);

CREATE FUNCTION desk.count_movement() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE desk.item_club SET on_hand = on_hand + NEW.quantity WHERE item_id = NEW.item_id AND club_id = NEW.club_id;
  RETURN NULL;
END $$;
CREATE TRIGGER stock_movement_counts AFTER INSERT ON desk.stock_movement FOR EACH ROW EXECUTE FUNCTION desk.count_movement();

-- No more of a line comes back than was sold, however many returns are made at once.
CREATE FUNCTION desk.return_within_sale() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE sold int; back int;
BEGIN
  PERFORM pg_advisory_xact_lock(hashtextextended(NEW.returns_line_id::text, 8));
  SELECT quantity INTO sold FROM desk.sale_line WHERE id = NEW.returns_line_id;
  SELECT coalesce(sum(quantity), 0) INTO back FROM desk.sale_line WHERE returns_line_id = NEW.returns_line_id;
  IF back + NEW.quantity > sold THEN
    RAISE EXCEPTION 'more returned than sold' USING ERRCODE = 'check_violation', CONSTRAINT = 'sale_line_returned';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER sale_line_returned BEFORE INSERT ON desk.sale_line
  FOR EACH ROW WHEN (NEW.returns_line_id IS NOT NULL) EXECUTE FUNCTION desk.return_within_sale();

-- What was paid is what it cost.
CREATE FUNCTION desk.sale_is_paid() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF (SELECT total_minor FROM desk.sale WHERE id = NEW.id) <> (SELECT coalesce(sum(amount_minor), 0) FROM desk.sale_payment WHERE sale_id = NEW.id) THEN
    RAISE EXCEPTION 'sale % is not paid in full', NEW.id;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER sale_paid AFTER INSERT ON desk.sale DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION desk.sale_is_paid();

INSERT INTO billing.ledger_account VALUES
  ('desk_cash', 'Cash in drawers', 'asset'),
  ('desk_checks', 'Checks taken at the desk', 'asset'),
  ('desk_wires', 'Wires to match', 'asset'),
  ('desk_sales', 'Desk sales', 'income'),
  ('sales_tax', 'Sales tax to pay over', 'liability'),
  ('drawer_difference', 'Drawer over and short', 'expense')
ON CONFLICT (code) DO NOTHING;

CREATE TABLE documents.template_kind (code text PRIMARY KEY, name text NOT NULL, signed boolean NOT NULL);
INSERT INTO documents.template_kind VALUES
  ('waiver', 'Waiver', true), ('contract', 'Contract', true), ('form', 'Form', true), ('letter', 'Letter', false), ('message', 'Message', false);

CREATE TABLE documents.template (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  kind        text NOT NULL REFERENCES documents.template_kind (code),
  retired_at  timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE documents.template_version (
  id            uuid PRIMARY KEY,
  template_id   uuid NOT NULL REFERENCES documents.template (id),
  number        int NOT NULL,
  title         text NOT NULL,
  body          text NOT NULL,
  -- typed questions a form asks
  questions     jsonb NOT NULL DEFAULT '[]',
  published_at  timestamptz,
  published_by  jsonb,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE (template_id, number)
);
CREATE UNIQUE INDEX template_version_draft ON documents.template_version (template_id) WHERE published_at IS NULL;

CREATE FUNCTION documents.published_is_fixed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF OLD.published_at IS NOT NULL THEN
    RAISE EXCEPTION 'a published version is fixed';
  END IF;
  RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
END $$;
CREATE TRIGGER template_version_fixed BEFORE UPDATE OR DELETE ON documents.template_version FOR EACH ROW EXECUTE FUNCTION documents.published_is_fixed();

-- Who must have signed what.
CREATE TABLE documents.requirement (
  id            uuid PRIMARY KEY,
  template_id   uuid NOT NULL REFERENCES documents.template (id),
  club_id       uuid REFERENCES platform.club (id),
  -- each that is set must match
  plan_id       uuid REFERENCES catalog.plan (id),
  activity      text,
  age_from      int CHECK (age_from >= 0),
  age_to        int CHECK (age_to >= 0),
  signer        text NOT NULL DEFAULT 'self' CHECK (signer IN ('self', 'payer')),
  -- empty is good for ever
  renew_months  int CHECK (renew_months > 0),
  -- a newer published text must be signed again
  each_version  boolean NOT NULL DEFAULT false,
  stops_entry   boolean NOT NULL DEFAULT false,
  ended_at      timestamptz,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (age_to >= age_from)
);

-- One link for one signer. It can cover several documents, such as one for each child.
CREATE TABLE documents.sign_link (
  id                uuid PRIMARY KEY,
  token_hash        text NOT NULL UNIQUE,
  signer_person_id  uuid NOT NULL REFERENCES people.person (id),
  made_by           jsonb NOT NULL,
  -- signed on a screen at the desk, with the staff member there
  at_desk           boolean NOT NULL DEFAULT false,
  expires_at        timestamptz NOT NULL,
  opened_at         timestamptz,
  finished_at       timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX sign_link_signer ON documents.sign_link (signer_person_id, created_at DESC);

-- A signed or filed document. The row and its file never change.
CREATE TABLE documents.document (
  id                  uuid PRIMARY KEY,
  person_id           uuid NOT NULL REFERENCES people.person (id),
  club_id             uuid REFERENCES platform.club (id),
  template_version_id uuid NOT NULL REFERENCES documents.template_version (id),
  kind                text NOT NULL REFERENCES documents.template_kind (code),
  title               text NOT NULL,
  -- exactly what was read, with every name filled in
  body                text NOT NULL,
  text_sha256         text NOT NULL,
  object_key          text NOT NULL UNIQUE,
  file_sha256         text NOT NULL,
  size_bytes          bigint NOT NULL,
  signer_person_id    uuid REFERENCES people.person (id),
  signed_name         text,
  -- the signature as it was drawn, when it was drawn: lines of points
  drawn               jsonb,
  signed_as           text CHECK (signed_as IN ('self', 'guardian', 'payer')),
  signed_through      text CHECK (signed_through IN ('link', 'desk')),
  signed_from         jsonb,
  witnessed_by        jsonb,
  sign_link_id        uuid REFERENCES documents.sign_link (id),
  good_until          date,
  -- the event a letter came from
  event_id            uuid,
  created_at          timestamptz NOT NULL DEFAULT now(),
  CHECK ((signed_name IS NULL) = (signer_person_id IS NULL) AND (signed_name IS NULL) = (signed_as IS NULL) AND (signed_name IS NULL) = (signed_through IS NULL)),
  CHECK (signed_through <> 'desk' OR witnessed_by IS NOT NULL)
);
CREATE INDEX document_person ON documents.document (person_id, created_at DESC);
CREATE UNIQUE INDEX document_event ON documents.document (event_id, template_version_id, person_id) WHERE event_id IS NOT NULL;

CREATE TABLE documents.link_item (
  link_id             uuid NOT NULL REFERENCES documents.sign_link (id),
  person_id           uuid NOT NULL REFERENCES people.person (id),
  template_version_id uuid NOT NULL REFERENCES documents.template_version (id),
  signed_as           text NOT NULL CHECK (signed_as IN ('self', 'guardian', 'payer')),
  club_id             uuid REFERENCES platform.club (id),
  renew_months        int,
  document_id         uuid UNIQUE REFERENCES documents.document (id),
  PRIMARY KEY (link_id, person_id, template_version_id)
);

CREATE TABLE documents.answer (
  document_id   uuid NOT NULL REFERENCES documents.document (id),
  question      text NOT NULL,
  label         text NOT NULL,
  type          text NOT NULL,
  value         jsonb NOT NULL,
  -- read only with a permission of its own
  health        boolean NOT NULL,
  PRIMARY KEY (document_id, question)
);

CREATE TABLE documents.letter_rule (
  id          uuid PRIMARY KEY,
  event_type  text NOT NULL,
  template_id uuid NOT NULL REFERENCES documents.template (id),
  ended_at    timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX letter_rule_live ON documents.letter_rule (event_type, template_id) WHERE ended_at IS NULL;

CREATE TABLE documents.attachment (
  id            uuid PRIMARY KEY,
  person_id     uuid NOT NULL REFERENCES people.person (id),
  club_id       uuid REFERENCES platform.club (id),
  name          text NOT NULL CHECK (name <> ''),
  content_type  text NOT NULL,
  size_bytes    bigint NOT NULL,
  object_key    text NOT NULL,
  file_sha256   text NOT NULL,
  added_by      jsonb NOT NULL,
  removed_at    timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX attachment_person ON documents.attachment (person_id) WHERE removed_at IS NULL;

-- A way out of Harbor for messages.
CREATE TABLE messages.adapter (
  id          uuid PRIMARY KEY,
  name        text NOT NULL,
  kind        text NOT NULL CHECK (kind IN ('outbox', 'ses', 'webhook')),
  channel     text NOT NULL CHECK (channel IN ('email', 'sms')),
  -- the sender for email, or the address and secret of a webhook
  settings    jsonb NOT NULL DEFAULT '{}',
  switched_on boolean NOT NULL DEFAULT true,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now()
);
INSERT INTO messages.adapter (id, name, kind, channel) VALUES ('0193c1f0-7a10-7000-8000-00000000da01', 'Outbox on this machine', 'outbox', 'email');

CREATE TABLE messages.club_rule (
  club_id       uuid PRIMARY KEY REFERENCES platform.club (id),
  quiet_from    time NOT NULL DEFAULT '21:00',
  quiet_until   time NOT NULL DEFAULT '08:00',
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now()
);

-- Which event sends what, and how.
CREATE TABLE messages.trigger (
  id            uuid PRIMARY KEY,
  event_type    text NOT NULL,
  template_id   uuid NOT NULL REFERENCES documents.template (id),
  adapter_id    uuid NOT NULL REFERENCES messages.adapter (id),
  -- service: about what they hold, sent unless they said no. news: sent only to those who said yes
  purpose       text NOT NULL DEFAULT 'service' CHECK (purpose IN ('service', 'news')),
  any_hour      boolean NOT NULL DEFAULT false,
  ended_at      timestamptz,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now()
);

-- Every yes and no, never changed. The newest one stands.
CREATE TABLE messages.consent (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  channel     text NOT NULL CHECK (channel IN ('email', 'sms')),
  purpose     text NOT NULL CHECK (purpose IN ('service', 'news')),
  agreed      boolean NOT NULL,
  how         text NOT NULL,
  actor       jsonb NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX consent_person ON messages.consent (person_id, channel, purpose, id DESC);

CREATE TABLE messages.message (
  id            uuid PRIMARY KEY,
  person_id     uuid REFERENCES people.person (id),
  -- who it is about, when a guardian is the one written to
  about_id      uuid REFERENCES people.person (id),
  trigger_id    uuid REFERENCES messages.trigger (id),
  event_id      uuid,
  adapter_id    uuid NOT NULL REFERENCES messages.adapter (id),
  channel       text NOT NULL,
  address       text,
  subject       text NOT NULL,
  body          text NOT NULL,
  test          boolean NOT NULL DEFAULT false,
  -- waiting, sending, sent. unsure: it was handed on and nobody can say whether it left, so it is not sent again
  state         text NOT NULL CHECK (state IN ('waiting', 'sending', 'sent', 'failed', 'not_sent', 'unsure')),
  why           text,
  due_at        timestamptz NOT NULL,
  tries         int NOT NULL DEFAULT 0,
  sending_since timestamptz,
  sent_at       timestamptz,
  reference     text,
  created_at    timestamptz NOT NULL DEFAULT now()
);
-- one event, one trigger, one reader: one message
CREATE UNIQUE INDEX message_once ON messages.message (event_id, trigger_id, person_id, about_id) NULLS NOT DISTINCT WHERE event_id IS NOT NULL;
CREATE INDEX message_due ON messages.message (due_at) WHERE state IN ('waiting', 'sending');
CREATE INDEX message_person ON messages.message (person_id, id DESC);

CREATE TABLE platform.webhook_endpoint (
  id                uuid PRIMARY KEY,
  name              text NOT NULL CHECK (name <> ''),
  url               text NOT NULL,
  -- the events it is sent. Empty is every event
  events            text[] NOT NULL DEFAULT '{}',
  secret            text NOT NULL,
  -- still signs too until then, so a reader can change over
  old_secret        text,
  old_secret_until  timestamptz,
  switched_off_at   timestamptz,
  version           int NOT NULL DEFAULT 1,
  created_at        timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE platform.webhook_delivery (
  id            uuid PRIMARY KEY,
  endpoint_id   uuid NOT NULL REFERENCES platform.webhook_endpoint (id),
  event_id      uuid NOT NULL,
  event_type    text NOT NULL,
  body          text NOT NULL,
  -- a person sent it again
  resend_of     uuid REFERENCES platform.webhook_delivery (id),
  state         text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'sending', 'delivered', 'failed')),
  tries         int NOT NULL DEFAULT 0,
  due_at        timestamptz NOT NULL DEFAULT now(),
  sending_since timestamptz,
  finished_at   timestamptz,
  created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX webhook_delivery_once ON platform.webhook_delivery (endpoint_id, event_id) WHERE resend_of IS NULL;
CREATE INDEX webhook_delivery_due ON platform.webhook_delivery (due_at) WHERE state IN ('waiting', 'sending');
CREATE INDEX webhook_delivery_log ON platform.webhook_delivery (endpoint_id, id DESC);

CREATE TABLE platform.webhook_try (
  delivery_id   uuid NOT NULL REFERENCES platform.webhook_delivery (id),
  number        int NOT NULL,
  status        int,
  problem       text,
  took_ms       int NOT NULL,
  tried_at      timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (delivery_id, number)
);

-- When the event was looked at for messages, letters and webhooks. Older events send nothing.
ALTER TABLE platform.outbox_event ADD COLUMN routed_at timestamptz;
UPDATE platform.outbox_event SET routed_at = now();
CREATE INDEX outbox_unrouted ON platform.outbox_event (id) WHERE routed_at IS NULL;

DO $$
DECLARE t text;
BEGIN
  FOREACH t IN ARRAY ARRAY['access.entry', 'access.entry_undone', 'desk.sale', 'desk.sale_line', 'desk.sale_payment', 'desk.stock_movement',
    'documents.document', 'documents.answer', 'messages.consent', 'platform.webhook_try'] LOOP
    EXECUTE format('CREATE TRIGGER only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON %s FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to()', t);
  END LOOP;
END $$;

-- Whose account a person may charge to: their own, someone who holds the right to pay for them, or who pays for a plan that covers them.
CREATE FUNCTION desk.payers(person uuid) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT array_agg(DISTINCT id) FROM (
    SELECT person AS id
    UNION SELECT from_person_id FROM people.relationship WHERE to_person_id = person AND 'pay_for' = ANY(rights)
      AND (starts_on IS NULL OR starts_on <= current_date) AND (ends_on IS NULL OR ends_on >= current_date)
    UNION SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
      WHERE mp.person_id = person AND m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= current_date)) x
$$;
