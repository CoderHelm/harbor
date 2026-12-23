-- A membership somebody buys by themselves on the club's own site, until its first payment has arrived.
-- Nothing else in Harbor knows of it before that: it is no membership, and nobody owes anything for it.
CREATE TABLE members.waiting_membership (
  -- the id the membership has once it begins
  id            uuid PRIMARY KEY,
  account_id    uuid NOT NULL REFERENCES billing.account (id),
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  plan_id       uuid NOT NULL REFERENCES catalog.plan (id),
  -- the children it covers beside the one who pays
  children      uuid[] NOT NULL DEFAULT '{}',
  starts_on     date NOT NULL,
  -- what they were shown: the price of a period, and what is paid now with tax and less their credit
  price_minor   bigint NOT NULL CHECK (price_minor >= 0),
  due_minor     bigint NOT NULL CHECK (due_minor > 0),
  currency      char(3) NOT NULL,
  -- all they were shown and agreed to: the plan's terms, and how the first bill was worked out
  agreed        jsonb NOT NULL,
  -- begun: the first payment arrived and there is a membership. ended: it was taken back
  state         text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'begun', 'ended')),
  -- the only payment asked for it. Null until somebody opens the page to pay
  payment_id    uuid UNIQUE REFERENCES billing.payment (id),
  why_ended     text,
  -- what the bank said when it refused a payment that was on its way
  refused       text,
  made_by       jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  -- until when the page to pay can be opened
  expires_at    timestamptz NOT NULL DEFAULT now() + interval '1 day',
  settled_at    timestamptz,
  CHECK ((state = 'waiting') = (settled_at IS NULL)),
  CHECK (state <> 'begun' OR payment_id IS NOT NULL)
);
-- One payer never has two of them to pay for.
CREATE UNIQUE INDEX waiting_membership_once ON members.waiting_membership (account_id) WHERE state = 'waiting';

-- The part of a payer's credit that such a purchase counts on. Nothing else uses it while the page to pay is open.
INSERT INTO billing.ledger_account VALUES ('set_aside', 'Credit set aside for a purchase', 'liability') ON CONFLICT DO NOTHING;

-- What Harbor remembers of a link to pay that was made on the club's own site.
CREATE TABLE members.way_back (
  link_id     uuid PRIMARY KEY REFERENCES billing.method_link (id),
  -- the page the payer came from. It was checked against the app's addresses when the link was made
  url         text NOT NULL CHECK (url <> ''),
  -- what is bought with it, when it is not for what they owe
  waiting_id  uuid REFERENCES members.waiting_membership (id),
  created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX way_back_waiting ON members.way_back (waiting_id) WHERE waiting_id IS NOT NULL;

-- when the bank last said no to what was tried on the page. The page stays open for another try
ALTER TABLE billing.method_link ADD COLUMN refused_at timestamptz;
-- the card or account, as the payer knows it: Visa ending 4242. Null when the provider did not say
ALTER TABLE billing.payment ADD COLUMN paid_with text;

-- A card can be kept with the first payment of a membership. What was agreed to for that is proof in the same way, and names the
-- payment in place of a page for storing.
ALTER TABLE billing.agreement
  ALTER COLUMN setup_id DROP NOT NULL,
  ADD COLUMN payment_id uuid UNIQUE REFERENCES billing.payment (id),
  ADD CONSTRAINT agreed_for_one_thing CHECK ((setup_id IS NULL) <> (payment_id IS NULL));
