-- Every change to a membership as a dated record, and the household side of a person.
CREATE EXTENSION IF NOT EXISTS btree_gist;


ALTER TABLE memberships.membership
  -- called off or taken back on this day, as if it had never been sold
  ADD COLUMN void_from date,
  -- the next club day on which something changes by itself. Null means it was not worked out yet
  ADD COLUMN next_on date;
CREATE INDEX membership_next ON memberships.membership (next_on) WHERE state <> 'ended';

-- How a membership stood before its first change here. With the changes, it gives any day.
CREATE TABLE memberships.membership_start (
  membership_id uuid PRIMARY KEY REFERENCES memberships.membership (id),
  how           text NOT NULL CHECK (how IN ('joined', 'brought_in')),
  life          jsonb NOT NULL,
  reason        text,
  made_by       jsonb NOT NULL,
  made_at       timestamptz NOT NULL DEFAULT now(),
  CHECK (how <> 'joined' OR reason <> '')
);

CREATE TABLE memberships.membership_change (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  -- the order they were made in
  number        int NOT NULL,
  kind          text NOT NULL,
  effective_on  date NOT NULL,
  details       jsonb NOT NULL,
  reason        text NOT NULL CHECK (reason <> ''),
  -- the terms were set aside for this one, for the reason given
  waived        boolean NOT NULL DEFAULT false,
  -- passed_over: its day came after the membership had ended or left the plan it was for
  state         text NOT NULL CHECK (state IN ('scheduled', 'done', 'undone', 'passed_over')),
  increase_id   uuid,
  made_by       jsonb NOT NULL,
  made_at       timestamptz NOT NULL DEFAULT now(),
  settled_at    timestamptz,
  undone_by     jsonb,
  undone_at     timestamptz,
  UNIQUE (membership_id, number),
  CHECK ((state = 'undone') = (undone_at IS NOT NULL)),
  CHECK ((undone_at IS NULL) = (undone_by IS NULL))
);
CREATE INDEX membership_change_ahead ON memberships.membership_change (effective_on, id) WHERE state = 'scheduled';

-- What a change says is written once. Only what became of it is filled in, and only once.
CREATE FUNCTION memberships.change_is_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'UPDATE' THEN
    RAISE EXCEPTION 'a membership change is never removed';
  END IF;
  IF (NEW.id, NEW.membership_id, NEW.number, NEW.kind, NEW.effective_on, NEW.details, NEW.reason, NEW.waived, NEW.made_by, NEW.made_at)
     IS DISTINCT FROM (OLD.id, OLD.membership_id, OLD.number, OLD.kind, OLD.effective_on, OLD.details, OLD.reason, OLD.waived, OLD.made_by, OLD.made_at)
     OR OLD.state IN ('undone', 'passed_over') THEN
    RAISE EXCEPTION 'a membership change is never rewritten';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER membership_change_is_history BEFORE UPDATE OR DELETE ON memberships.membership_change
  FOR EACH ROW EXECUTE FUNCTION memberships.change_is_history();
CREATE TRIGGER membership_start_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON memberships.membership_start
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

CREATE TABLE memberships.price_reason (
  code          text PRIMARY KEY,
  name          text NOT NULL,
  -- offered to staff when they set a price by hand
  by_hand       boolean NOT NULL,
  -- a membership at no cost, which someone has to approve
  is_free       boolean NOT NULL DEFAULT false,
  position      int NOT NULL
);
INSERT INTO memberships.price_reason VALUES
  ('list_price', 'List price', false, false, 1),
  ('staff_override', 'Price for this member', true, false, 2),
  ('promotion', 'Campaign', true, false, 3),
  ('person_category', 'Kind of member, such as student or senior', true, false, 4),
  ('scheduled_increase', 'Price increase', false, false, 5),
  ('transfer', 'Moved from another club', false, false, 6),
  ('imported', 'As it was moved in', false, false, 7),
  ('set_before', 'Set before it was moved in', false, false, 10),
  ('complimentary', 'Complimentary', true, true, 8),
  ('employee', 'Employee', true, true, 9);

ALTER TABLE memberships.membership_price_line
  DROP CONSTRAINT membership_price_line_reason_check,
  ADD FOREIGN KEY (reason) REFERENCES memberships.price_reason (code),
  -- a price for a while is kept as the difference from the price under it
  ADD COLUMN for_a_while boolean NOT NULL DEFAULT false,
  ADD COLUMN approved_by uuid REFERENCES platform.staff_user (id),
  ADD CONSTRAINT membership_price_line_free CHECK (reason NOT IN ('complimentary', 'employee') OR (note IS NOT NULL AND approved_by IS NOT NULL)),
  ADD CONSTRAINT membership_price_line_one EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&) WHERE (NOT for_a_while),
  ADD CONSTRAINT membership_price_line_one_while EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&) WHERE (for_a_while);

-- Prices with dates that were set before a membership was moved in, as whole amounts for one period. One
-- without a last day is the usual price from then on, and one with a last day is for a while. They count
-- until the first change made in Harbor, which starts from them.
CREATE TABLE memberships.brought_price (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  starts_on     date NOT NULL,
  ends_on       date,
  amount_minor  bigint NOT NULL CHECK (amount_minor >= 0),
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on),
  -- looked at after a whole statement, so dates can move past each other
  CONSTRAINT brought_price_once EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&) WHERE (ends_on IS NOT NULL) DEFERRABLE,
  CONSTRAINT brought_price_from_once EXCLUDE USING gist (membership_id WITH =, starts_on WITH =) WHERE (ends_on IS NULL) DEFERRABLE
);
CREATE INDEX brought_price_membership ON memberships.brought_price (membership_id);

-- The record an import wrote once for the price of a plan at a club. A line without a draft and without a
-- published version is one that somebody threw away, and it is not written again.
CREATE TABLE catalog.price_from_import (
  plan_id  uuid NOT NULL REFERENCES catalog.plan (id),
  club_id  uuid NOT NULL REFERENCES platform.club (id),
  item_id  uuid NOT NULL UNIQUE REFERENCES catalog.item (id),
  PRIMARY KEY (plan_id, club_id)
);

ALTER TABLE memberships.membership_person
  ADD CONSTRAINT membership_person_once EXCLUDE USING gist (membership_id WITH =, person_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&);

CREATE TABLE memberships.freeze_kind (
  code              text PRIMARY KEY,
  name              text NOT NULL,
  -- whether the fee in the terms is charged
  has_fee           boolean NOT NULL,
  -- whether its days count toward the most the terms allow in twelve months
  counts            boolean NOT NULL,
  -- how many days back it may begin
  backdate_days     int NOT NULL DEFAULT 0 CHECK (backdate_days >= 0),
  -- whether its days are added to the end of the commitment
  extends           boolean NOT NULL DEFAULT true,
  position          int NOT NULL
);
INSERT INTO memberships.freeze_kind VALUES
  ('ordinary', 'Ordinary', true, true, 0, true, 1),
  ('medical', 'Medical', false, false, 30, true, 2);

ALTER TABLE memberships.membership_freeze
  ADD COLUMN code text REFERENCES memberships.freeze_kind (code),
  ADD COLUMN fee_minor bigint NOT NULL DEFAULT 0 CHECK (fee_minor >= 0),
  -- the membership was moved in as frozen and without dates, so it counts from the day after the last one billed
  ADD COLUMN undated boolean NOT NULL DEFAULT false,
  ADD CONSTRAINT membership_freeze_once EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&);

-- Frozen now, and nothing says when that ends, so nobody pays for the plan until somebody looks.
CREATE VIEW memberships.endless_freeze AS
  SELECT m.id AS membership_id, m.club_id, m.account_id,
    -- who holds it, or who pays when nobody is on it
    coalesce(h.person_id, (SELECT person_id FROM billing.account WHERE id = m.account_id)) AS person_id,
    -- null when it was moved in as frozen and nothing said since when
    CASE WHEN NOT f.undated THEN f.starts_on END AS since,
    coalesce(f.fee_minor, 0) AS fee_minor,
    -- it came from another system, and was not made in Harbor
    f.code IS NULL AS moved_in
  FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) t
  LEFT JOIN memberships.membership_freeze f ON f.membership_id = m.id AND f.starts_on <= t.today AND (f.ends_on IS NULL OR f.ends_on >= t.today)
  LEFT JOIN LATERAL (SELECT person_id FROM memberships.membership_person WHERE membership_id = m.id ORDER BY (role = 'holder') DESC, starts_on DESC, id LIMIT 1) h ON true
  WHERE m.state = 'frozen' AND f.ends_on IS NULL;

CREATE TABLE memberships.membership_addon (
  id            uuid PRIMARY KEY,
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  name          text NOT NULL CHECK (name <> ''),
  amount_minor  bigint NOT NULL CHECK (amount_minor >= 0),
  currency      char(3) NOT NULL,
  cadence       text NOT NULL CHECK (cadence IN ('once', 'monthly', 'yearly')),
  while_frozen  boolean NOT NULL,
  starts_on     date NOT NULL,
  ends_on       date,
  created_at    timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX membership_addon_membership ON memberships.membership_addon (membership_id);

-- What the terms allow. The most exact row wins: plan and club, then plan, then club, then the row for all.
CREATE TABLE memberships.policy (
  id                uuid PRIMARY KEY,
  plan_id           uuid REFERENCES catalog.plan (id),
  club_id           uuid REFERENCES platform.club (id),
  cool_off_days     int NOT NULL DEFAULT 14 CHECK (cool_off_days >= 0),
  -- the part of what is left of the commitment that is paid to leave early
  buy_out_percent   int NOT NULL DEFAULT 100 CHECK (buy_out_percent BETWEEN 0 AND 100),
  freeze_fee_minor  bigint NOT NULL DEFAULT 0 CHECK (freeze_fee_minor >= 0),
  -- in any twelve months. Null is no limit
  freeze_most_days  int CHECK (freeze_most_days > 0),
  UNIQUE NULLS NOT DISTINCT (plan_id, club_id)
);
INSERT INTO memberships.policy (id) VALUES ('00000000-0000-7000-8000-000000000001');

CREATE TABLE memberships.price_increase (
  id            uuid PRIMARY KEY,
  plan_id       uuid NOT NULL REFERENCES catalog.plan (id),
  club_id       uuid REFERENCES platform.club (id),
  effective_on  date NOT NULL,
  how           text NOT NULL CHECK (how IN ('to', 'by', 'percent')),
  -- the new price, what is added, or hundredths of a percent
  amount        bigint NOT NULL CHECK (amount > 0),
  own_prices    boolean NOT NULL,
  reason        text NOT NULL CHECK (reason <> ''),
  state         text NOT NULL DEFAULT 'draft' CHECK (state IN ('draft', 'scheduling', 'done', 'dropped')),
  made_by       jsonb NOT NULL,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  committed_at  timestamptz,
  finished_at   timestamptz
);
ALTER TABLE memberships.membership_change ADD FOREIGN KEY (increase_id) REFERENCES memberships.price_increase (id);
-- One increase never reaches a membership twice, however often its job is started.
CREATE UNIQUE INDEX membership_change_increase ON memberships.membership_change (increase_id, membership_id) WHERE increase_id IS NOT NULL;

CREATE TABLE memberships.price_increase_item (
  increase_id   uuid NOT NULL REFERENCES memberships.price_increase (id),
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  effective_on  date NOT NULL,
  from_minor    bigint NOT NULL,
  to_minor      bigint NOT NULL,
  currency      char(3) NOT NULL,
  -- left_out: not touched, for the reason in why. refused: it could not be made when its turn came
  state         text NOT NULL CHECK (state IN ('waiting', 'left_out', 'done', 'refused')),
  why           text,
  by_hand       boolean NOT NULL DEFAULT false,
  PRIMARY KEY (increase_id, membership_id)
);


ALTER TABLE people.person ADD COLUMN merged_into uuid REFERENCES people.person (id) CHECK (merged_into <> id);
CREATE INDEX person_merged ON people.person (merged_into) WHERE merged_into IS NOT NULL;

-- Two records of one person made one. Never edited, so nothing that was there is lost.
CREATE TABLE people.person_merge (
  id        uuid PRIMARY KEY,
  kept_id   uuid NOT NULL REFERENCES people.person (id),
  gone_id   uuid NOT NULL UNIQUE REFERENCES people.person (id),
  -- both records as they were, what was chosen, and how many rows moved from each table
  before    jsonb NOT NULL,
  choices   jsonb NOT NULL,
  moved     jsonb NOT NULL,
  reason    text NOT NULL CHECK (reason <> ''),
  made_by   jsonb NOT NULL,
  made_at   timestamptz NOT NULL DEFAULT now(),
  CHECK (kept_id <> gone_id)
);
CREATE TRIGGER person_merge_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON people.person_merge
  FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

CREATE TABLE people.block (
  id          uuid PRIMARY KEY,
  person_id   uuid NOT NULL REFERENCES people.person (id),
  -- null is every club
  club_id     uuid REFERENCES platform.club (id),
  scope       text[] NOT NULL CHECK (scope <> '{}' AND scope <@ ARRAY['enter', 'book', 'buy', 'sign_in']),
  reason      text NOT NULL CHECK (reason <> ''),
  starts_on   date NOT NULL,
  ends_on     date,
  made_by     jsonb NOT NULL,
  lifted_by   jsonb,
  lifted_at   timestamptz,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on),
  CHECK ((lifted_by IS NULL) = (lifted_at IS NULL))
);
CREATE INDEX block_person ON people.block (person_id);

CREATE TABLE people.company (
  id            uuid PRIMARY KEY,
  name          text NOT NULL CHECK (name <> ''),
  contact_name  text,
  contact_email text,
  version       int NOT NULL DEFAULT 1,
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX company_name ON people.company (lower(name));

CREATE TABLE people.company_agreement (
  id              uuid PRIMARY KEY,
  company_id      uuid NOT NULL REFERENCES people.company (id),
  name            text NOT NULL CHECK (name <> ''),
  -- in the company's own words, for the person at the desk
  who_qualifies   text NOT NULL CHECK (who_qualifies <> ''),
  -- null is any plan
  plan_id         uuid REFERENCES catalog.plan (id),
  -- hundredths of a percent
  basis_points    int NOT NULL CHECK (basis_points BETWEEN 1 AND 10000),
  -- how many memberships of family it also helps to pay, for each employee
  family_allowed  int NOT NULL DEFAULT 0 CHECK (family_allowed >= 0),
  starts_on       date NOT NULL,
  ends_on         date,
  version         int NOT NULL DEFAULT 1,
  created_at      timestamptz NOT NULL DEFAULT now(),
  updated_at      timestamptz NOT NULL DEFAULT now(),
  CHECK (ends_on >= starts_on)
);
CREATE INDEX company_agreement_company ON people.company_agreement (company_id);

-- The part of a membership a company pays, worked out from its changes.
CREATE TABLE memberships.membership_share (
  membership_id uuid NOT NULL REFERENCES memberships.membership (id),
  agreement_id  uuid NOT NULL REFERENCES people.company_agreement (id),
  company_id    uuid NOT NULL REFERENCES people.company (id),
  basis_points  int NOT NULL CHECK (basis_points BETWEEN 1 AND 10000),
  starts_on     date NOT NULL,
  ends_on       date,
  PRIMARY KEY (membership_id, starts_on),
  CHECK (ends_on >= starts_on),
  EXCLUDE USING gist (membership_id WITH =, daterange(starts_on, ends_on, '[]') WITH &&)
);
CREATE INDEX membership_share_company ON memberships.membership_share (company_id);

-- Someone on a company's list, who may not be a member yet.
CREATE TABLE people.company_employee (
  id          uuid PRIMARY KEY,
  company_id  uuid NOT NULL REFERENCES people.company (id),
  person_id   uuid REFERENCES people.person (id),
  name        text NOT NULL CHECK (name <> ''),
  email       text,
  number      text,
  added_on    date NOT NULL DEFAULT current_date,
  left_on     date,
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  CHECK (left_on >= added_on)
);
CREATE UNIQUE INDEX company_employee_email ON people.company_employee (company_id, lower(email)) WHERE left_on IS NULL AND email IS NOT NULL;
CREATE UNIQUE INDEX company_employee_person ON people.company_employee (company_id, person_id) WHERE left_on IS NULL AND person_id IS NOT NULL;
CREATE INDEX company_employee_of ON people.company_employee (person_id) WHERE person_id IS NOT NULL;


-- Where an account went when its owner's two records became one and both had one at the same club.
ALTER TABLE billing.account ADD COLUMN merged_into uuid REFERENCES billing.account (id) CHECK (merged_into <> id);
