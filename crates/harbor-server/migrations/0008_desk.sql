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
  -- how many letters and digits a card of this club has. Empty when nobody said
  card_lengths        int[] NOT NULL DEFAULT '{}' CHECK (4 <= ALL (card_lengths) AND 100 >= ALL (card_lengths) AND cardinality(card_lengths) <= 8),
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
-- A code that was cut short is the beginning or the end of a card.
CREATE INDEX entry_credential_begins ON access.entry_credential (lower(value) text_pattern_ops) WHERE ended_at IS NULL;
CREATE INDEX entry_credential_ends ON access.entry_credential (reverse(lower(value)) text_pattern_ops) WHERE ended_at IS NULL;
CREATE INDEX person_external_ref_begins ON people.person_external_ref (lower(value) text_pattern_ops);
CREATE INDEX person_external_ref_ends ON people.person_external_ref (reverse(lower(value)) text_pattern_ops);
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
CREATE INDEX entry_club ON access.entry (club_id, happened_at DESC, id DESC);
-- A desk looks through the people of its own club first.
CREATE INDEX person_home ON people.person (home_club_id);
CREATE INDEX entry_person ON access.entry (person_id, happened_at DESC) WHERE person_id IS NOT NULL;
CREATE INDEX entry_guest ON access.entry (guest_pass_id) WHERE guest_pass_id IS NOT NULL;

-- Who at the desk is seeing to somebody who was not let in, so two desks do not both take the same person.
CREATE TABLE access.entry_taken (
  entry_id  uuid PRIMARY KEY REFERENCES access.entry (id),
  -- the window of the desk, or else the session or the key
  holder    uuid NOT NULL,
  name      text NOT NULL,
  until     timestamptz NOT NULL
);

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
  id            uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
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
CREATE INDEX drawer_club ON desk.drawer (club_id, closed_at DESC, id DESC);
CREATE INDEX drawer_differs ON desk.drawer (closed_at DESC, id DESC) WHERE counted_minor <> expected_minor;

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
  sold_on       date NOT NULL,
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind = 'return') = (returns_id IS NOT NULL)),
  CHECK (kind <> 'return' OR reason IS NOT NULL)
);
CREATE INDEX sale_club ON desk.sale (club_id, created_at DESC, id DESC);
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

-- What somebody took along and has to give back, such as a towel or the lock of a locker.
CREATE TABLE desk.loan (
  id           uuid PRIMARY KEY,
  club_id      uuid NOT NULL REFERENCES platform.club (id),
  person_id    uuid NOT NULL REFERENCES people.person (id),
  item         text NOT NULL CHECK (item = btrim(item) AND item <> ''),
  lent_at      timestamptz NOT NULL DEFAULT now(),
  lent_by      jsonb NOT NULL,
  returned_at  timestamptz,
  returned_by  jsonb,
  CHECK ((returned_at IS NULL) = (returned_by IS NULL))
);
CREATE INDEX loan_open ON desk.loan (person_id) WHERE returned_at IS NULL;

CREATE TABLE desk.sale_payment (
  id            uuid PRIMARY KEY,
  sale_id       uuid NOT NULL REFERENCES desk.sale (id),
  method        text NOT NULL REFERENCES desk.pay_method (code),
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0),
  account_id    uuid REFERENCES billing.account (id),
  drawer_id     uuid REFERENCES desk.drawer (id),
  reference     text,
  -- on a return, the very check or wire that came in, when it had not gone to the bank
  hands_back    uuid UNIQUE REFERENCES desk.sale_payment (id),
  CHECK (hands_back IS NULL OR method IN ('check', 'wire')),
  CHECK ((method = 'cash') = (drawer_id IS NOT NULL)),
  CHECK (method <> 'on_account' OR account_id IS NOT NULL)
);
CREATE INDEX sale_payment_sale ON desk.sale_payment (sale_id);
CREATE INDEX sale_payment_drawer ON desk.sale_payment (drawer_id) WHERE drawer_id IS NOT NULL;

-- The payment that money toward a balance became.
CREATE TABLE desk.balance_payment (
  sale_payment_id uuid PRIMARY KEY REFERENCES desk.sale_payment (id),
  payment_id      uuid NOT NULL UNIQUE REFERENCES billing.payment (id)
);

-- Cash given back for a payment, out of the drawer that was open then.
CREATE TABLE desk.drawer_refund (
  refund_id     uuid PRIMARY KEY REFERENCES billing.refund (id),
  drawer_id     uuid NOT NULL REFERENCES desk.drawer (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor > 0)
);
CREATE INDEX drawer_refund_drawer ON desk.drawer_refund (drawer_id);

-- Money from the desk that went to the bank: all the cash of a drawer, or one check or wire. Once each.
CREATE TABLE desk.deposit_part (
  id               uuid PRIMARY KEY,
  deposit_id       uuid NOT NULL REFERENCES billing.deposit (id),
  drawer_id        uuid UNIQUE REFERENCES desk.drawer (id),
  sale_payment_id  uuid UNIQUE REFERENCES desk.sale_payment (id),
  CHECK (num_nonnulls(drawer_id, sale_payment_id) = 1)
);
CREATE INDEX deposit_part_deposit ON desk.deposit_part (deposit_id);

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
  ('desk_sales', 'Desk sales', 'income'),
  ('drawer_difference', 'Drawer over and short', 'expense')
ON CONFLICT (code) DO NOTHING;

CREATE TABLE documents.template_kind (code text PRIMARY KEY, name text NOT NULL, signed boolean NOT NULL);
INSERT INTO documents.template_kind VALUES
  ('waiver', 'Waiver', true), ('contract', 'Contract', true), ('form', 'Form', true), ('letter', 'Letter', false);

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

-- What a club chose about signing. A club without a row has these defaults.
CREATE TABLE documents.club_rule (
  club_id        uuid PRIMARY KEY REFERENCES platform.club (id),
  -- staff may copy a link and pass it on themselves
  links_by_hand  boolean NOT NULL DEFAULT true,
  -- a link alone shows nothing: a code sent to the signer has to be typed in as well
  asks_code      boolean NOT NULL DEFAULT false,
  -- nobody signs for a child before staff wrote down how they know that they may
  needs_proof    boolean NOT NULL DEFAULT false,
  -- what is read before the first signature. Empty is the text that comes with Harbor
  electronic     text CHECK (electronic <> ''),
  -- until this day a paper that is missing only reminds, for a club that has just moved in
  lets_in_until  date,
  version        int NOT NULL DEFAULT 1,
  updated_at     timestamptz NOT NULL DEFAULT now()
);

-- One link for one signer. It can cover several documents, such as one for each child.
CREATE TABLE documents.sign_link (
  id                uuid PRIMARY KEY,
  token_hash        text NOT NULL UNIQUE,
  signer_person_id  uuid NOT NULL REFERENCES people.person (id),
  made_by           jsonb NOT NULL,
  -- email: Harbor sent it and showed it to nobody. by_hand: whoever made it passed it on.
  -- desk: opened on a screen at the desk, with the staff member there
  handed            text NOT NULL CHECK (handed IN ('email', 'by_hand', 'desk')),
  sent_to           text,
  -- copy: it only shows what was signed with the link before it
  purpose           text NOT NULL DEFAULT 'sign' CHECK (purpose IN ('sign', 'copy')),
  after_link        uuid REFERENCES documents.sign_link (id),
  asks_code         boolean NOT NULL DEFAULT false,
  code_hash         text,
  code_until        timestamptz,
  code_tries        int NOT NULL DEFAULT 0,
  code_sent_to      text,
  -- the browser that typed the code in, and no other
  pass_hash         text,
  -- when they agreed to sign without paper, and to which words
  electronic_at     timestamptz,
  electronic        text,
  expires_at        timestamptz NOT NULL,
  opened_at         timestamptz,
  finished_at       timestamptz,
  -- the right it leaned on ended or changed
  ended_at          timestamptz,
  created_at        timestamptz NOT NULL DEFAULT now(),
  CHECK ((handed = 'email') = (sent_to IS NOT NULL)),
  CHECK (purpose = 'sign' OR after_link IS NOT NULL)
);
CREATE INDEX sign_link_signer ON documents.sign_link (signer_person_id, created_at DESC);

-- A signed or filed document. The row and its file never change.
CREATE TABLE documents.document (
  id                  uuid PRIMARY KEY,
  person_id           uuid NOT NULL REFERENCES people.person (id),
  club_id             uuid REFERENCES platform.club (id),
  -- empty for a paper signed in the system before: nobody here knows which words it had
  template_version_id uuid REFERENCES documents.template_version (id),
  template_id         uuid NOT NULL REFERENCES documents.template (id),
  kind                text NOT NULL REFERENCES documents.template_kind (code),
  title               text NOT NULL,
  -- exactly what was read, with every name filled in
  body                text NOT NULL,
  -- empty for a paper signed in the system before
  text_sha256         text,
  object_key          text UNIQUE,
  file_sha256         text,
  size_bytes          bigint,
  signer_person_id    uuid REFERENCES people.person (id),
  signed_name         text,
  -- the signature as it was drawn, when it was drawn: lines of points
  drawn               jsonb,
  signed_as           text CHECK (signed_as IN ('self', 'guardian', 'payer')),
  -- before: in the system the club used before, and only written down here
  signed_through      text CHECK (signed_through IN ('email', 'by_hand', 'desk', 'before')),
  -- the code they typed in went here
  proven_by           text,
  electronic_at       timestamptz,
  electronic          text,
  signed_from         jsonb,
  witnessed_by        jsonb,
  sign_link_id        uuid REFERENCES documents.sign_link (id),
  good_until          date,
  -- the event a letter came from
  event_id            uuid,
  -- a paper from before: the name of the system it was signed in, and who wrote it down here
  signed_in           text CHECK (signed_in <> ''),
  recorded_by         jsonb,
  created_at          timestamptz NOT NULL DEFAULT now(),
  CHECK ((signed_name IS NULL) = (signed_as IS NULL) AND (signed_name IS NULL) = (signed_through IS NULL)),
  CHECK (signed_through IS NOT DISTINCT FROM 'before' OR ((signed_name IS NULL) = (signer_person_id IS NULL) AND template_version_id IS NOT NULL
    AND text_sha256 IS NOT NULL
    AND object_key IS NOT NULL AND file_sha256 IS NOT NULL AND size_bytes IS NOT NULL)),
  -- a paper from before says where it was signed and who brought it in, and has nothing that only a signature made here has
  CHECK ((signed_through IS NOT DISTINCT FROM 'before') = (signed_in IS NOT NULL) AND (signed_in IS NULL) = (recorded_by IS NULL)),
  CHECK (signed_in IS NULL OR (body = '' AND num_nonnulls(template_version_id, text_sha256, object_key, file_sha256, size_bytes, signer_person_id, drawn, proven_by, electronic_at, electronic,
    signed_from, witnessed_by, sign_link_id) = 0)),
  -- nobody signs here without having agreed to sign without paper
  CHECK (signed_through NOT IN ('email', 'by_hand', 'desk') OR electronic_at IS NOT NULL),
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
  -- one paper answers every link that asks the same signer for it
  document_id         uuid REFERENCES documents.document (id) ON DELETE SET NULL,
  PRIMARY KEY (link_id, person_id, template_version_id)
);
CREATE INDEX link_item_document ON documents.link_item (document_id);

-- A signature that was taken back or doubted. The paper stays, and no longer counts from then on.
CREATE TABLE documents.withdrawal (
  document_id   uuid PRIMARY KEY REFERENCES documents.document (id) ON DELETE CASCADE,
  -- who said so. Empty when staff found it wrong
  said_by       uuid REFERENCES people.person (id),
  why           text NOT NULL CHECK (why <> ''),
  written_by    jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now()
);

-- How staff know that somebody may sign for a child.
CREATE TABLE documents.right_proof (
  relationship_id uuid PRIMARY KEY REFERENCES people.relationship (id) ON DELETE CASCADE,
  how             text NOT NULL CHECK (how <> ''),
  noted_by        jsonb NOT NULL,
  noted_at        timestamptz NOT NULL DEFAULT now()
);

-- How long papers are kept, counted from the last of these: the day of the paper, the end of its validity, the end
-- of the last membership, and the 18th birthday.
CREATE TABLE documents.keep_rule (
  -- a kind of text, attachment, or health for the answers about it
  kind          text PRIMARY KEY,
  years         int NOT NULL CHECK (years BETWEEN 1 AND 100),
  -- deleted by itself when the time is up. Otherwise only when somebody asked for it
  by_itself     boolean NOT NULL DEFAULT false,
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now()
);
INSERT INTO documents.keep_rule (kind, years) VALUES ('waiver', 7), ('contract', 7), ('form', 7), ('letter', 3), ('attachment', 3), ('health', 3);

-- While one is open nothing about the person is deleted.
CREATE TABLE documents.hold (
  id            uuid PRIMARY KEY,
  person_id     uuid NOT NULL REFERENCES people.person (id),
  why           text NOT NULL CHECK (why <> ''),
  placed_by     jsonb NOT NULL,
  placed_at     timestamptz NOT NULL DEFAULT now(),
  ended_by      jsonb,
  ended_at      timestamptz
);
CREATE INDEX hold_open ON documents.hold (person_id) WHERE ended_at IS NULL;

-- Somebody asked for their papers to be deleted. Nothing goes before a second member of staff agreed. What must be
-- kept goes when its time is up.
CREATE TABLE documents.forget_request (
  person_id     uuid PRIMARY KEY REFERENCES people.person (id),
  why           text NOT NULL CHECK (why <> ''),
  asked_by      jsonb NOT NULL,
  asked_at      timestamptz NOT NULL DEFAULT now(),
  approved_by   jsonb,
  approved_at   timestamptz,
  -- stands in every line of the audit log about what goes because of it
  part_of       uuid NOT NULL DEFAULT gen_random_uuid(),
  CHECK ((approved_by IS NULL) = (approved_at IS NULL))
);

-- Whether everything about a person has to stay: somebody put a hold on it, or a bank is still asking about a payment
-- of theirs, or of whoever pays for them, and a signed paper may be the proof.
CREATE FUNCTION documents.held(who uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM documents.hold WHERE person_id = who AND ended_at IS NULL)
    OR EXISTS (SELECT 1 FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id JOIN billing.account a ON a.id = p.account_id WHERE d.state = 'open'
      AND (a.person_id = who OR EXISTS (SELECT 1 FROM memberships.membership m JOIN memberships.membership_person mp ON mp.membership_id = m.id WHERE m.account_id = a.id AND mp.person_id = who)
        OR EXISTS (SELECT 1 FROM documents.document s WHERE s.person_id = who AND s.signer_person_id = a.person_id)));
$$;

-- The day something was made, by the clock of its club. Without a club it is the latest day at any of them, so
-- that nothing is ever deleted a day early.
-- What it calls may come with a later step, so it is looked up when it runs.
SET LOCAL check_function_bodies = off;
CREATE FUNCTION documents.day_of(made timestamptz, club uuid) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT coalesce(max(platform.local(made, c.zone_moments, c.zone_offsets)::date), (made AT TIME ZONE 'UTC')::date) FROM platform.club c WHERE club IS NULL OR c.id = club
$$;
SET LOCAL check_function_bodies = on;

-- The first day a paper may be deleted. Empty while a membership goes on or something holds it.
CREATE FUNCTION documents.kept_until(who uuid, what text, day date) RETURNS date LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN documents.held(who)
      OR EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE mp.person_id = who AND m.state <> 'ended' AND coalesce(mp.ends_on, m.ends_on) IS NULL)
    THEN NULL ELSE (greatest(day, (SELECT birth_date + interval '18 years' FROM people.person WHERE id = who),
      (SELECT max(coalesce(mp.ends_on, m.ends_on)) FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE mp.person_id = who))
      + make_interval(years => (SELECT years FROM documents.keep_rule WHERE kind = what)))::date END;
$$;

-- What a link stood on can end at the desk, by an import or when two records become one. The tables themselves
-- end the link, in the same transaction. A right that runs out by its own date is looked at with each request.
CREATE FUNCTION documents.right_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF NEW.from_person_id = OLD.from_person_id AND NEW.to_person_id = OLD.to_person_id AND 'sign_for' = ANY (NEW.rights)
      AND (NEW.starts_on IS NULL OR NEW.starts_on <= platform.today(NULL)) AND (NEW.ends_on IS NULL OR NEW.ends_on >= platform.today(NULL)) THEN
      RETURN NULL;
    END IF;
  END IF;
  UPDATE documents.sign_link l SET ended_at = now() WHERE l.signer_person_id = OLD.from_person_id AND l.ended_at IS NULL
    AND EXISTS (SELECT 1 FROM documents.link_item i WHERE i.link_id = l.id AND i.person_id = OLD.to_person_id AND i.signed_as = 'guardian');
  RETURN NULL;
END $$;
CREATE TRIGGER right_ends_links AFTER UPDATE OR DELETE ON people.relationship
  FOR EACH ROW WHEN ('sign_for' = ANY (OLD.rights)) EXECUTE FUNCTION documents.right_ends();

-- A mailbox that is no longer theirs opens nothing any more.
CREATE FUNCTION documents.email_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE documents.sign_link l SET ended_at = now() WHERE l.signer_person_id = OLD.person_id AND l.ended_at IS NULL AND lower(l.sent_to) = lower(OLD.value)
    AND NOT EXISTS (SELECT 1 FROM people.person_contact c WHERE c.person_id = l.signer_person_id AND c.kind = 'email' AND c.ended_at IS NULL AND lower(c.value) = lower(l.sent_to));
  RETURN NULL;
END $$;
CREATE TRIGGER email_ends_links AFTER UPDATE OR DELETE ON people.person_contact
  FOR EACH ROW WHEN (OLD.kind = 'email' AND OLD.ended_at IS NULL) EXECUTE FUNCTION documents.email_ends();

CREATE FUNCTION documents.person_closes() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  UPDATE documents.sign_link SET ended_at = now() WHERE signer_person_id = NEW.id AND ended_at IS NULL;
  RETURN NULL;
END $$;
CREATE TRIGGER person_closes_links AFTER UPDATE OF status ON people.person
  FOR EACH ROW WHEN (NEW.status <> 'active' AND OLD.status = 'active') EXECUTE FUNCTION documents.person_closes();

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

-- The database itself refuses to delete a paper before its time.
CREATE FUNCTION documents.only_after_its_time() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE d documents.document; free date;
BEGIN
  IF TG_TABLE_NAME = 'document' THEN
    d := OLD;
    free := documents.kept_until(d.person_id, d.kind, greatest(documents.day_of(d.created_at, d.club_id), d.good_until));
  ELSE
    SELECT * INTO d FROM documents.document WHERE id = OLD.document_id;
    free := documents.kept_until(d.person_id, CASE WHEN OLD.health THEN 'health' ELSE d.kind END, greatest(documents.day_of(d.created_at, d.club_id), d.good_until));
  END IF;
  -- The day has to have come at every club.
  IF free IS NULL OR free > platform.today(NULL) THEN
    RAISE EXCEPTION 'this paper is kept until %', coalesce(free::text, 'somebody ends what holds it');
  END IF;
  RETURN OLD;
END $$;
CREATE TRIGGER only_after_its_time BEFORE DELETE ON documents.document FOR EACH ROW EXECUTE FUNCTION documents.only_after_its_time();
CREATE TRIGGER only_after_its_time BEFORE DELETE ON documents.answer FOR EACH ROW EXECUTE FUNCTION documents.only_after_its_time();
CREATE TRIGGER never_changed BEFORE UPDATE OR TRUNCATE ON documents.answer FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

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
  -- an identity paper or something about health: read with a permission of its own, and each look is written down
  private       boolean NOT NULL DEFAULT false,
  removed_at    timestamptz,
  removed_by    jsonb,
  removed_why   text,
  -- the file itself is gone
  cleared_at    timestamptz,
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
  -- the owner who lets it carry links that sign or pay for whoever holds them
  links_by    jsonb,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  CONSTRAINT links_stay_inside CHECK (kind <> 'webhook' OR links_by IS NULL)
);
INSERT INTO messages.adapter (id, name, kind, channel, links_by) VALUES
  ('0193c1f0-7a10-7000-8000-00000000da01', 'Outbox on this machine', 'outbox', 'email', '{"kind": "system", "name": "Harbor"}');

-- What every message needs to know: where Harbor is, and the pages members are sent to.
CREATE TABLE messages.setup (
  one         boolean PRIMARY KEY DEFAULT true CHECK (one),
  address     text,
  links       jsonb NOT NULL DEFAULT '{}',
  language    text NOT NULL DEFAULT 'en',
  version     int NOT NULL DEFAULT 1,
  updated_at  timestamptz NOT NULL DEFAULT now()
);
INSERT INTO messages.setup DEFAULT VALUES;

CREATE TABLE messages.club_rule (
  club_id       uuid PRIMARY KEY REFERENCES platform.club (id),
  -- empty sends nothing to anybody. Nothing that happened before it sets a message off
  sends_from    timestamptz,
  quiet_from    time NOT NULL DEFAULT '21:00',
  quiet_until   time NOT NULL DEFAULT '08:00',
  -- what can wait beyond this many goes into one message the next morning
  most_a_day    int NOT NULL DEFAULT 4 CHECK (most_a_day BETWEEN 1 AND 50),
  -- days ahead that a new price is written about
  price_days    int NOT NULL DEFAULT 30 CHECK (price_days BETWEEN 1 AND 365),
  -- whether to write about prices that were planned before the club sent this message. Empty until a person says
  old_prices    boolean,
  -- up to when the answer counts. What came later is asked about again
  old_prices_at timestamptz,
  language      text,
  -- as it stands under every message
  postal        text,
  phone         text,
  version       int NOT NULL DEFAULT 1,
  updated_at    timestamptz NOT NULL DEFAULT now()
);

-- What was chosen for a kind of message. Without a row it is as Harbor ships it.
CREATE TABLE messages.kind_rule (
  kind        text PRIMARY KEY,
  switched_on boolean NOT NULL,
  email       boolean NOT NULL,
  sms         boolean NOT NULL,
  any_hour    boolean NOT NULL,
  -- how far ahead a reminder goes
  ahead       int CHECK (ahead > 0),
  -- when it was last switched on by hand. What was planned before then sets nothing off by itself
  on_since    timestamptz,
  version     int NOT NULL DEFAULT 1,
  updated_at  timestamptz NOT NULL DEFAULT now()
);

-- A kind of message a club made for an event of its own choice.
CREATE TABLE messages.own_kind (
  kind        text PRIMARY KEY CHECK (kind LIKE 'own_%'),
  name        text NOT NULL CHECK (name <> ''),
  event_type  text NOT NULL,
  news        boolean NOT NULL,
  ended_at    timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);

-- The texts a club wrote. Where there is none, the one that ships with Harbor is used.
CREATE TABLE messages.text_version (
  id            uuid PRIMARY KEY,
  kind          text NOT NULL,
  -- empty is the text of every club that has none of its own
  club_id       uuid REFERENCES platform.club (id),
  language      text NOT NULL CHECK (language ~ '^[a-z]{2}(-[A-Z]{2})?$'),
  number        int NOT NULL,
  -- subject, preview, blocks and the text message. Empty goes back to the text one step more general
  text          jsonb,
  published_at  timestamptz,
  published_by  jsonb,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  UNIQUE NULLS NOT DISTINCT (kind, club_id, language, number)
);
CREATE UNIQUE INDEX text_version_draft ON messages.text_version (kind, club_id, language) NULLS NOT DISTINCT WHERE published_at IS NULL;
CREATE TRIGGER text_version_fixed BEFORE UPDATE OR DELETE ON messages.text_version FOR EACH ROW EXECUTE FUNCTION documents.published_is_fixed();

CREATE TABLE messages.person_language (
  person_id   uuid PRIMARY KEY REFERENCES people.person (id),
  -- empty is the language of the club
  language    text CHECK (language ~ '^[a-z]{2}(-[A-Z]{2})?$'),
  updated_at  timestamptz NOT NULL DEFAULT now()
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
  staff_id      uuid REFERENCES platform.staff_user (id),
  club_id       uuid REFERENCES platform.club (id),
  kind          text NOT NULL,
  event_id      uuid,
  adapter_id    uuid REFERENCES messages.adapter (id),
  channel       text NOT NULL,
  address       text,
  subject       text NOT NULL,
  preview       text NOT NULL DEFAULT '',
  body          text NOT NULL,
  html          text,
  news          boolean NOT NULL DEFAULT false,
  -- the code that stops news with one click, until the message has gone
  stop_code     text,
  -- a reminder about a time holds only while that is still the time
  holds         jsonb,
  test          boolean NOT NULL DEFAULT false,
  -- it holds a link that signs or pays, so it goes only by a way approved for that
  has_link      boolean NOT NULL DEFAULT false,
  -- tells the owners about a way out, and goes by the way it was written for even when that is off now
  notice        boolean NOT NULL DEFAULT false,
  -- waiting, sending, sent. unsure: it was handed on and nobody can say whether it left, so it is not sent again.
  -- kept: over the day's limit, for the next morning. gathered: it went in that one message
  state         text NOT NULL CHECK (state IN ('waiting', 'sending', 'sent', 'failed', 'not_sent', 'unsure', 'kept', 'gathered', 'came_back', 'would_send')),
  why           text,
  gathered_in   uuid REFERENCES messages.message (id),
  due_at        timestamptz NOT NULL,
  tries         int NOT NULL DEFAULT 0,
  sending_since timestamptz,
  sent_at       timestamptz,
  reference     text,
  created_at    timestamptz NOT NULL DEFAULT now()
);
-- one event, one kind, one reader: one message
CREATE UNIQUE INDEX message_once ON messages.message (event_id, kind, channel, person_id, about_id, staff_id) NULLS NOT DISTINCT WHERE event_id IS NOT NULL;
CREATE INDEX message_due ON messages.message (due_at) WHERE state IN ('waiting', 'sending', 'kept');
CREATE INDEX message_person ON messages.message (person_id, id DESC);
CREATE INDEX message_kind ON messages.message (kind, created_at DESC);
CREATE INDEX message_reference ON messages.message (reference) WHERE reference IS NOT NULL;

-- A reminder is made once for one thing and one time, whoever looks and however often.
CREATE TABLE messages.reminded (
  kind        text NOT NULL,
  subject_id  uuid NOT NULL,
  due         text NOT NULL,
  created_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, subject_id, due)
);

-- An address nothing is sent to any more, until somebody lifts it.
CREATE TABLE messages.address_stop (
  id          uuid PRIMARY KEY,
  channel     text NOT NULL CHECK (channel IN ('email', 'sms')),
  address     text NOT NULL,
  why         text NOT NULL CHECK (why IN ('came_back', 'complained', 'asked')),
  -- what the other side said
  said        text,
  lifted_at   timestamptz,
  lifted_by   jsonb,
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX address_stop_live ON messages.address_stop (channel, lower(address)) WHERE lifted_at IS NULL;

-- Behind the link that stops news. It works without signing in, for as long as the message exists.
CREATE TABLE messages.stop_link (
  code_hash   text PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  channel     text NOT NULL,
  club_id     uuid REFERENCES platform.club (id),
  used_at     timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);

-- What the records of a sender's domain said when they were last read.
CREATE TABLE messages.sender_check (
  adapter_id  uuid PRIMARY KEY REFERENCES messages.adapter (id),
  asked_at    timestamptz NOT NULL DEFAULT now(),
  read_at     timestamptz,
  found       jsonb
);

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
  FOREACH t IN ARRAY ARRAY['access.entry_undone', 'desk.sale_line', 'desk.balance_payment', 'desk.drawer_refund', 'desk.deposit_part', 'desk.stock_movement', 'platform.webhook_try'] LOOP
    EXECUTE format('CREATE TRIGGER only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON %s FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to()', t);
  END LOOP;
END $$;

-- Whom a desk knows: the people of its own clubs, whoever was there in the last day, and those whose plan opens every club.
-- What it calls may come with a later step, so it is looked up when it runs.
SET LOCAL check_function_bodies = off;
CREATE FUNCTION access.at_desk(who uuid, known uuid[], desks uuid[]) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT people.at_clubs(who, known)
    OR EXISTS (SELECT 1 FROM access.entry WHERE person_id = who AND (desks IS NULL OR club_id = ANY(desks)) AND happened_at > now() - interval '1 day')
    OR (cardinality(desks) IS DISTINCT FROM 0 AND EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id
         JOIN access.plan_access a ON a.plan_id = m.plan_id AND a.every_club WHERE mp.person_id = who AND m.state = 'active' AND (mp.ends_on IS NULL
           OR mp.ends_on >= platform.today(m.club_id))))
$$;
SET LOCAL check_function_bodies = on;

-- Which staff may do something at a club, by a role of their own or through a group. Without a club it is those who may at every one.
CREATE FUNCTION platform.staff_who_may(needed text, club uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT u.id FROM platform.staff_user u WHERE u.disabled_at IS NULL AND EXISTS (
    SELECT 1 FROM (
      SELECT g.role_id, g.clubs FROM platform.role_grant g WHERE g.staff_user_id = u.id
      UNION ALL
      SELECT g.role_id, g.clubs FROM platform.staff_identity i JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL
        JOIN platform.group_rule g ON g.provider_id = p.id AND g.group_value = ANY(i.groups) WHERE i.staff_user_id = u.id
    ) held JOIN platform.role r ON r.id = held.role_id
    WHERE (r.everything OR needed = ANY(r.permissions)) AND (held.clubs IS NULL OR club = ANY(held.clubs)))
$$;

-- Two records of one person can become one. What is only added to then follows, and nothing else in it changes.
CREATE FUNCTION platform.only_the_person_moves() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF to_jsonb(NEW) - TG_ARGV IS DISTINCT FROM to_jsonb(OLD) - TG_ARGV THEN
    RAISE EXCEPTION '%.% is only added to', TG_TABLE_SCHEMA, TG_TABLE_NAME;
  END IF;
  RETURN NEW;
END $$;

-- Looked at when all is saved: the record it left was made one with the record it went to.
CREATE FUNCTION platform.moved_with_a_merge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE c text; was text; is_now text; merged text;
BEGIN
  FOREACH c IN ARRAY TG_ARGV LOOP
    was := to_jsonb(OLD) ->> c;
    is_now := to_jsonb(NEW) ->> c;
    CONTINUE WHEN was IS NOT DISTINCT FROM is_now;
    EXECUTE format('SELECT to_jsonb(t) ->> ''merged_into'' FROM %s t WHERE t.id = $1', CASE c WHEN 'account_id' THEN 'billing.account' ELSE 'people.person' END) INTO merged USING was::uuid;
    IF merged IS DISTINCT FROM is_now OR is_now IS NULL THEN
      RAISE EXCEPTION '%.% moves only when two records become one', TG_TABLE_SCHEMA, TG_TABLE_NAME;
    END IF;
  END LOOP;
  RETURN NULL;
END $$;

DO $$
DECLARE t record;
BEGIN
  FOR t IN SELECT * FROM (VALUES ('access.entry', '''person_id'''), ('desk.sale', '''person_id'''), ('desk.sale_payment', '''account_id'''),
    ('documents.document', '''person_id'', ''signer_person_id'''), ('messages.consent', '''person_id''')) x (name, columns) LOOP
    EXECUTE format('CREATE TRIGGER only_added_to BEFORE ' || CASE t.name WHEN 'documents.document' THEN '' ELSE 'DELETE OR ' END || 'TRUNCATE ON %s FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to()', t.name);
    EXECUTE format('CREATE TRIGGER only_the_person_moves BEFORE UPDATE ON %s FOR EACH ROW EXECUTE FUNCTION platform.only_the_person_moves(%s)', t.name, t.columns);
    EXECUTE format('CREATE CONSTRAINT TRIGGER moved_with_a_merge AFTER UPDATE ON %s DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.moved_with_a_merge(%s)', t.name, t.columns);
  END LOOP;
END $$;

-- Where both records have the same thing and it can be there once, the kept record's stays and the other stays behind.
CREATE FUNCTION platform.keep_the_one_there() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE there boolean; mine text; new_one text;
BEGIN
  SELECT string_agg(format('t.%I', c), ', '), string_agg(format('($1).%I', c), ', ') INTO mine, new_one FROM unnest(TG_ARGV) c;
  EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.%I t WHERE ROW(%s) IS NOT DISTINCT FROM ROW(%s))', TG_TABLE_SCHEMA, TG_TABLE_NAME, mine, new_one) INTO there USING NEW;
  RETURN CASE WHEN there THEN NULL ELSE NEW END;
END $$;
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON people.person_photo
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('person_id');
-- One letter that was written to both for one event.
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON documents.document
  FOR EACH ROW WHEN (NEW.event_id IS NOT NULL AND NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('event_id', 'template_version_id', 'person_id');
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON documents.link_item
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('link_id', 'person_id', 'template_version_id');
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id, about_id ON messages.message
  FOR EACH ROW WHEN (NEW.event_id IS NOT NULL AND (NEW.person_id, NEW.about_id) IS DISTINCT FROM (OLD.person_id, OLD.about_id))
  EXECUTE FUNCTION platform.keep_the_one_there('event_id', 'kind', 'channel', 'person_id', 'about_id', 'staff_id');
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON documents.forget_request
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('person_id');
CREATE TRIGGER keep_the_one_there BEFORE UPDATE OF person_id ON messages.person_language
  FOR EACH ROW WHEN (NEW.person_id <> OLD.person_id) EXECUTE FUNCTION platform.keep_the_one_there('person_id');

-- Whoever said no on either record has said no, whichever of the two was asked last.
CREATE FUNCTION messages.a_no_stays() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO messages.consent (id, person_id, channel, purpose, agreed, how, actor)
  SELECT encode(set_bit(set_bit(overlay(uuid_send(gen_random_uuid()) PLACING substring(int8send(floor(extract(epoch FROM clock_timestamp()) * 1000)::bigint) FROM 3) FROM 1 FOR 6), 52, 1), 53, 1), 'hex')::uuid,
    s.person_id, s.channel, s.purpose, false, 'Said no on another record of the same person', '{"kind": "system", "name": "Harbor"}'
  FROM (
    SELECT x.person_id, x.channel, x.purpose, bool_and(x.agreed) AS both_yes FROM (
      SELECT DISTINCT ON (c.person_id, c.channel, c.purpose, n.id IS NULL) c.person_id, c.channel, c.purpose, c.agreed
      FROM messages.consent c LEFT JOIN came n ON n.id = c.id WHERE c.person_id IN (SELECT person_id FROM came)
      ORDER BY c.person_id, c.channel, c.purpose, n.id IS NULL, c.id DESC) x
    GROUP BY 1, 2, 3) s
  WHERE NOT s.both_yes AND (SELECT agreed FROM messages.consent c WHERE c.person_id = s.person_id AND c.channel = s.channel AND c.purpose = s.purpose ORDER BY id DESC LIMIT 1);
  RETURN NULL;
END $$;
CREATE TRIGGER a_no_stays AFTER UPDATE ON messages.consent REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION messages.a_no_stays();

-- Whose account a person may charge to: their own, someone who holds the right to pay for them, or who pays for a plan that covers them.
-- It holds on the day it is at the club that sells.
CREATE FUNCTION desk.payers(person uuid, today date) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT array_agg(DISTINCT id) FROM (
    SELECT person AS id
    UNION SELECT from_person_id FROM people.relationship WHERE to_person_id = person AND 'pay_for' = ANY(rights)
      AND (starts_on IS NULL OR starts_on <= today) AND (ends_on IS NULL OR ends_on >= today)
    UNION SELECT a.person_id FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN billing.account a ON a.id = m.account_id
      WHERE mp.person_id = person AND m.state <> 'ended' AND (mp.ends_on IS NULL OR mp.ends_on >= today)) x
$$;

-- Seals over the audit log. Each one covers an hour or more of it and the seal before, so a row that is changed,
-- added late or taken away no longer fits, also when somebody does it in the database itself.
CREATE TABLE platform.audit_seal (
  number        int PRIMARY KEY CHECK (number > 0),
  since         timestamptz NOT NULL,
  until         timestamptz NOT NULL CHECK (until > since),
  rows_total    bigint NOT NULL,
  seal          text NOT NULL,
  sealed_at     timestamptz NOT NULL DEFAULT now(),
  -- its copy is where the storage refuses a change
  stored_at     timestamptz,
  checked_at    timestamptz NOT NULL DEFAULT now(),
  -- when it was first found not to fit
  broken_at     timestamptz
);

CREATE FUNCTION platform.audit_print(since timestamptz, until timestamptz, before text, OUT rows_total bigint, OUT seal text)
LANGUAGE sql STABLE SET timezone = 'UTC' SET datestyle = 'ISO' AS $$
  SELECT count(*), encode(sha256(convert_to(before || coalesce(string_agg(encode(sha256(convert_to(
      jsonb_build_array(id, occurred_at::text, actor, action, subject_type, subject_id, person_id, before_it, after_it)::text, 'UTF8')), 'hex'), '' ORDER BY id), ''), 'UTF8')), 'hex')
  FROM (SELECT id, occurred_at, actor, action, subject_type, subject_id, person_id, a.before AS before_it, a.after AS after_it FROM platform.audit_log a
    WHERE occurred_at >= audit_print.since AND occurred_at < audit_print.until) x;
$$;

-- An export of everything about one person.
CREATE TABLE platform.export_person (
  export_id  uuid PRIMARY KEY REFERENCES platform.export (id),
  person_id  uuid NOT NULL REFERENCES people.person (id)
);

-- A stop on booking is a block like any other. The view keeps the old name for the release before this one.
INSERT INTO people.block (id, person_id, scope, reason, starts_on, ends_on, made_by, created_at)
  SELECT id, person_id, '{book}', reason, starts_on, ends_on, '{"kind": "harbor", "name": "Harbor"}', created_at FROM bookings.booking_block;
DROP TABLE bookings.booking_block;
CREATE VIEW bookings.booking_block AS
  SELECT id, person_id, reason, starts_on, ends_on, created_at, scope, made_by FROM people.block WHERE 'book' = ANY(scope) AND lifted_at IS NULL;
-- That release writes here too, and does not know these two.
ALTER VIEW bookings.booking_block ALTER COLUMN scope SET DEFAULT '{book}', ALTER COLUMN made_by SET DEFAULT '{"kind": "harbor", "name": "Harbor"}';

-- Whoever has no birth date is looked at one by one, to see whether something says child.
CREATE INDEX person_undated ON people.person (id) WHERE birth_date IS NULL;
